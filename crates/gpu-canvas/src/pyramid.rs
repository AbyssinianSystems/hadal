// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tiled RGBA8 image with a mip pyramid.
//!
//! Pixels are sRGB-encoded with straight alpha. Each coarser level is a 2x2 average of the level
//! below, taken in linear light and weighted by alpha, then encoded back to sRGB. Averaging the
//! encoded bytes instead (what most viewers do) darkens fine detail: a black and white checker
//! would average to sRGB 128 instead of the correct 188.

use std::sync::OnceLock;

/// Tile edge in pixels.
pub const TILE: u32 = 256;
pub const TILE_BYTES: usize = (TILE * TILE * 4) as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub level: u8,
    pub x: u32,
    pub y: u32,
}

pub struct Level {
    pub width: u32,
    pub height: u32,
    pub tiles_x: u32,
    pub tiles_y: u32,
    tiles: Vec<OnceLock<Box<[u8]>>>,
}

pub struct Pyramid {
    pub width: u32,
    pub height: u32,
    pub levels: Vec<Level>,
}

/// sRGB byte to linear light.
fn decode_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

/// Linear light, quantised to 16 bits, to the nearest sRGB byte.
fn encode_lut() -> &'static [u8] {
    static LUT: OnceLock<Box<[u8]>> = OnceLock::new();
    LUT.get_or_init(|| (0..=u16::MAX).map(|i| (linear_to_srgb(i as f32 / u16::MAX as f32) * 255.0).round() as u8).collect())
}

pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Premultiplies straight-alpha sRGB RGBA8 pixels in place: each colour becomes the sRGB
/// encoding of (linear colour x alpha). The GPU then filters premultiplied values, so a
/// transparent neighbour does not darken an edge.
pub fn premultiply_srgb(px: &mut [u8]) {
    let dec = decode_lut();
    for p in px.as_chunks_mut::<4>().0 {
        match p[3] {
            255 => {}
            0 => p[..3].fill(0),
            a => {
                let a = a as f32 / 255.0;
                for c in &mut p[..3] {
                    *c = encode(dec[*c as usize] * a);
                }
            }
        }
    }
}

fn encode(linear: f32) -> u8 {
    encode_lut()[(linear.clamp(0.0, 1.0) * u16::MAX as f32).round() as usize]
}

impl Pyramid {
    /// Empty levels for a `width` x `height` image, down to a single tile.
    fn shape(width: u32, height: u32) -> Pyramid {
        assert!(width > 0 && height > 0, "empty image");
        let mut levels = vec![];
        let (mut w, mut h) = (width, height);
        loop {
            let (tx, ty) = (w.div_ceil(TILE), h.div_ceil(TILE));
            levels.push(Level { width: w, height: h, tiles_x: tx, tiles_y: ty, tiles: (0..tx * ty).map(|_| OnceLock::new()).collect() });
            if tx == 1 && ty == 1 {
                break;
            }
            w = w.div_ceil(2);
            h = h.div_ceil(2);
        }
        Pyramid { width, height, levels }
    }

    /// Level 0 from a tile generator, run in parallel. `f(tx, ty)` returns `TILE_BYTES` of
    /// RGBA8; pixels outside the image must be transparent.
    pub fn from_tiles(width: u32, height: u32, f: impl Fn(u32, u32) -> Box<[u8]> + Sync) -> Pyramid {
        let p = Pyramid::shape(width, height);
        let l0 = &p.levels[0];
        let count = (l0.tiles_x * l0.tiles_y) as usize;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(count);
        std::thread::scope(|s| {
            for t in 0..threads {
                let f = &f;
                s.spawn(move || {
                    for i in (t..count).step_by(threads) {
                        let tile = f(i as u32 % l0.tiles_x, i as u32 / l0.tiles_x);
                        assert_eq!(tile.len(), TILE_BYTES, "tile size");
                        let _ = l0.tiles[i].set(tile);
                    }
                });
            }
        });
        p
    }

    /// Level 0 from a whole RGBA8 image, rows top to bottom, no padding.
    pub fn from_rgba8(width: u32, height: u32, rgba: &[u8]) -> Pyramid {
        assert_eq!(rgba.len(), width as usize * height as usize * 4, "buffer size");
        Pyramid::from_tiles(width, height, |tx, ty| {
            let mut out = vec![0u8; TILE_BYTES].into_boxed_slice();
            for y in 0..TILE {
                let gy = ty * TILE + y;
                if gy >= height {
                    break;
                }
                let x0 = tx * TILE;
                let n = TILE.min(width - x0) as usize;
                let src = (gy as usize * width as usize + x0 as usize) * 4;
                let dst = (y * TILE) as usize * 4;
                out[dst..dst + n * 4].copy_from_slice(&rgba[src..src + n * 4]);
            }
            out
        })
    }

    /// Builds every mip level now, in parallel per level. Call off the UI thread: for 100 MP
    /// this takes on the order of a second.
    pub fn build_all_levels(&self) {
        for level in 1..self.levels.len() {
            let l = &self.levels[level];
            let count = (l.tiles_x * l.tiles_y) as usize;
            let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(count);
            std::thread::scope(|s| {
                for t in 0..threads {
                    s.spawn(move || {
                        for i in (t..count).step_by(threads) {
                            self.tile(TileKey { level: level as u8, x: i as u32 % l.tiles_x, y: i as u32 / l.tiles_x });
                        }
                    });
                }
            });
        }
    }

    pub fn coarsest(&self) -> u8 {
        (self.levels.len() - 1) as u8
    }

    /// A tile's pixels, building coarser levels on first use.
    pub fn tile(&self, k: TileKey) -> &[u8] {
        let lvl = &self.levels[k.level as usize];
        let i = (k.y * lvl.tiles_x + k.x) as usize;
        lvl.tiles[i].get_or_init(|| {
            assert!(k.level > 0, "level 0 is filled at construction");
            self.downsample(k)
        })
    }

    /// One pixel of a level, clamped to the level's edges.
    pub fn pixel(&self, level: u8, x: i64, y: i64) -> [u8; 4] {
        let l = &self.levels[level as usize];
        let x = x.clamp(0, l.width as i64 - 1) as u32;
        let y = y.clamp(0, l.height as i64 - 1) as u32;
        let t = self.tile(TileKey { level, x: x / TILE, y: y / TILE });
        let i = (((y % TILE) * TILE + x % TILE) * 4) as usize;
        [t[i], t[i + 1], t[i + 2], t[i + 3]]
    }

    /// The tile plus a one-pixel border taken from its neighbours (or the nearest edge pixel at
    /// the image edge), `(TILE + 2)^2` pixels. The border lets the GPU filter across tile seams
    /// exactly as it would inside one texture.
    pub fn tile_with_gutter(&self, k: TileKey) -> Vec<u8> {
        let side = (TILE + 2) as usize;
        let mut out = vec![0u8; side * side * 4];
        let inner = self.tile(k);
        let (ox, oy) = (k.x as i64 * TILE as i64, k.y as i64 * TILE as i64);
        let l = &self.levels[k.level as usize];
        for gy in 0..side {
            for gx in 0..side {
                let (x, y) = (gx as i64 - 1, gy as i64 - 1);
                let inside_tile = (0..TILE as i64).contains(&x) && (0..TILE as i64).contains(&y);
                let inside_image = ox + x < l.width as i64 && oy + y < l.height as i64;
                let px = if inside_tile && inside_image {
                    let i = ((y as u32 * TILE + x as u32) * 4) as usize;
                    [inner[i], inner[i + 1], inner[i + 2], inner[i + 3]]
                } else {
                    self.pixel(k.level, ox + x, oy + y)
                };
                let o = (gy * side + gx) * 4;
                out[o..o + 4].copy_from_slice(&px);
            }
        }
        out
    }

    fn downsample(&self, k: TileKey) -> Box<[u8]> {
        let below = &self.levels[k.level as usize - 1];
        let dec = decode_lut();
        let mut out = vec![0u8; TILE_BYTES].into_boxed_slice();
        for qy in 0..2u32 {
            for qx in 0..2u32 {
                let (sx, sy) = (k.x * 2 + qx, k.y * 2 + qy);
                if sx >= below.tiles_x || sy >= below.tiles_y {
                    continue;
                }
                let src = self.tile(TileKey { level: k.level - 1, x: sx, y: sy });
                for y in 0..TILE / 2 {
                    for x in 0..TILE / 2 {
                        let mut rgb = [0f32; 3];
                        let mut alpha = 0f32;
                        let mut n = 0f32;
                        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                            // Only pixels inside the image count, so odd-sized edges stay opaque.
                            let (gx, gy) = (sx * TILE + x * 2 + dx, sy * TILE + y * 2 + dy);
                            if gx >= below.width || gy >= below.height {
                                continue;
                            }
                            n += 1.0;
                            let si = (((y * 2 + dy) * TILE + x * 2 + dx) * 4) as usize;
                            let a = src[si + 3] as f32 / 255.0;
                            for c in 0..3 {
                                rgb[c] += dec[src[si + c] as usize] * a;
                            }
                            alpha += a;
                        }
                        let di = (((qy * TILE / 2 + y) * TILE + qx * TILE / 2 + x) * 4) as usize;
                        if alpha > 0.0 {
                            for c in 0..3 {
                                out[di + c] = encode(rgb[c] / alpha);
                            }
                        }
                        if n > 0.0 {
                            out[di + 3] = (alpha / n * 255.0).round() as u8;
                        }
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(w: u32, h: u32) -> Pyramid {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        Pyramid::from_rgba8(w, h, &px)
    }

    #[test]
    fn mips_average_in_linear_light() {
        let p = checker(600, 300);
        assert_eq!(p.levels.len(), 3);
        // Half black, half white is 0.5 linear, which is sRGB 188, not 128.
        assert_eq!(p.pixel(1, 10, 10), [188, 188, 188, 255]);
        assert_eq!(p.pixel(2, 5, 5), [188, 188, 188, 255]);
    }

    #[test]
    fn transparent_pixels_do_not_darken_mips() {
        let (w, h) = (2, 2);
        // One opaque red pixel, three transparent black ones.
        let mut px = vec![0u8; 16];
        px[0..4].copy_from_slice(&[255, 0, 0, 255]);
        let p = Pyramid::from_rgba8(w, h, &px);
        assert_eq!(p.levels.len(), 1, "one tile, no mips");
        let p = Pyramid::from_rgba8(
            300,
            1,
            &[[255u8, 0, 0, 255], [0, 0, 0, 0]].iter().cycle().take(300).flatten().copied().collect::<Vec<_>>(),
        );
        assert_eq!(p.pixel(1, 3, 0), [255, 0, 0, 128], "colour kept; alpha averages the two in-image pixels only");
    }

    #[test]
    fn premultiply_happens_in_linear_light() {
        let mut px = [255, 255, 255, 128, 10, 20, 30, 255, 200, 100, 50, 0];
        premultiply_srgb(&mut px);
        // 128/255 of linear white is linear 0.502, sRGB 188 (not 128 as in gamma).
        assert_eq!(px, [188, 188, 188, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn gutter_copies_neighbours_and_clamps_at_edges() {
        let p = checker(600, 300);
        let g = p.tile_with_gutter(TileKey { level: 0, x: 0, y: 0 });
        let side = (TILE + 2) as usize;
        let at = |x: usize, y: usize| g[(y * side + x) * 4];
        // Right gutter column = image column 256 (neighbour tile).
        assert_eq!(at(side - 1, 1), p.pixel(0, 256, 0)[0]);
        // Top-left gutter clamps to pixel (0,0).
        assert_eq!(at(0, 0), p.pixel(0, 0, 0)[0]);
        // Last tile of a row: the image ends at x = 600, inside the tile at 600 - 512 = 88.
        let g = p.tile_with_gutter(TileKey { level: 0, x: 2, y: 0 });
        let at = |x: usize, y: usize| g[(y * side + x) * 4 + 3];
        assert_eq!(at(1 + 87, 1), 255, "last image column");
        assert_eq!(at(1 + 88, 1), 255, "first column past the edge repeats the edge pixel");
    }
}
