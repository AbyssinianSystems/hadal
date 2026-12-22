// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tiled RGBA8 image with a mip pyramid.
//!
//! Pixels are sRGB-encoded with straight alpha. Each coarser level is a 2x2 average of the level
//! below, taken in linear light and weighted by alpha, then encoded back to sRGB. Averaging the
//! encoded bytes instead (what most viewers do) darkens fine detail: a black and white checker
//! would average to sRGB 128 instead of the correct 188.

use cpu_pool::{Cancel, Pool, Priority};
use std::ops::RangeInclusive;
use std::sync::{Arc, OnceLock};

/// Tile edge in pixels.
pub const TILE: u32 = 256;
pub const TILE_BYTES: usize = (TILE * TILE * 4) as usize;
/// Bytes of a tile with its one-pixel border ([`Pyramid::tile_with_gutter`]).
pub const GUTTER_BYTES: usize = ((TILE + 2) * (TILE + 2) * 4) as usize;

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
    /// Shared so a [`Pyramid::snapshot`] costs one reference count per tile. Writes copy a tile
    /// that a snapshot still holds (copy on write), so neither side waits for the other.
    tiles: Vec<OnceLock<Arc<[u8]>>>,
    /// Per tile, the [`Pyramid::generation`] of the last write that changed it (0 if never).
    edited: Vec<u64>,
}

pub struct Pyramid {
    pub width: u32,
    pub height: u32,
    pub levels: Vec<Level>,
    /// Counts writes (`write_rgba8`, `replace_tiles`). A tile built from a snapshot taken at generation `g` is still
    /// right if [`Pyramid::unchanged_since`] says so.
    pub generation: u64,
}

/// sRGB byte to linear light.
fn decode_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

/// Linear light, quantised to 16 bits, to the nearest sRGB byte. A fixed-size array, so indexing
/// with a `u16` needs no bounds check.
fn encode_lut() -> &'static [u8; 1 << 16] {
    static LUT: OnceLock<Box<[u8; 1 << 16]>> = OnceLock::new();
    LUT.get_or_init(|| {
        let v: Vec<u8> = (0..=u16::MAX).map(|i| (linear_to_srgb(i as f32 / u16::MAX as f32) * 255.0).round() as u8).collect();
        v.into_boxed_slice().try_into().expect("65536 entries")
    })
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
    encode_with(encode_lut(), linear)
}

#[inline(always)]
fn encode_with(lut: &[u8; 1 << 16], linear: f32) -> u8 {
    lut[round_u16(linear.clamp(0.0, 1.0) * u16::MAX as f32) as usize]
}

/// `v.round() as u16` for `v` in `0.0..=65535.0`, without the `roundf` call that `f32::round`
/// becomes on baseline x86-64 (no SSE4.1). Exact: the f32 widens to f64 exactly, adding 0.5 in
/// f64 is exact at this range, and truncation equals floor for non-negative values, so this is
/// round half away from zero, the same as `f32::round`.
#[inline(always)]
fn round_u16(v: f32) -> u16 {
    (v as f64 + 0.5) as u16
}

impl Pyramid {
    /// Empty levels for a `width` x `height` image, down to a single tile.
    fn shape(width: u32, height: u32) -> Pyramid {
        assert!(width > 0 && height > 0, "empty image");
        let mut levels = vec![];
        let (mut w, mut h) = (width, height);
        loop {
            let (tx, ty) = (w.div_ceil(TILE), h.div_ceil(TILE));
            levels.push(Level {
                width: w,
                height: h,
                tiles_x: tx,
                tiles_y: ty,
                tiles: (0..tx * ty).map(|_| OnceLock::new()).collect(),
                edited: vec![0; (tx * ty) as usize],
            });
            if tx == 1 && ty == 1 {
                break;
            }
            w = w.div_ceil(2);
            h = h.div_ceil(2);
        }
        Pyramid { width, height, levels, generation: 0 }
    }

    /// Level 0 from a tile generator, run in parallel on the process's [`Pool`], so `f` must not
    /// wait for anything outside it. `f(tx, ty)` returns `TILE_BYTES` of RGBA8; pixels outside
    /// the image must be transparent.
    pub fn from_tiles(width: u32, height: u32, f: impl Fn(u32, u32) -> Box<[u8]> + Sync) -> Pyramid {
        let p = Pyramid::shape(width, height);
        let l0 = &p.levels[0];
        let count = (l0.tiles_x * l0.tiles_y) as usize;
        Pool::shared().run(Priority::Normal, count, |i| {
            let tile = f(i as u32 % l0.tiles_x, i as u32 / l0.tiles_x);
            assert_eq!(tile.len(), TILE_BYTES, "tile size");
            let _ = l0.tiles[i].set(tile.into());
        });
        p
    }

    /// Level 0 from finished tiles, row by row, taken as they are (no copy). Each is `TILE_BYTES`
    /// of RGBA8. Bytes past the image edge are never read, so they may hold anything.
    pub fn from_shared_tiles(width: u32, height: u32, tiles: impl IntoIterator<Item = Arc<[u8]>>) -> Pyramid {
        let mut p = Pyramid::shape(width, height);
        let l0 = &mut p.levels[0];
        let mut n = 0;
        for tile in tiles {
            assert_eq!(tile.len(), TILE_BYTES, "tile size");
            l0.tiles[n] = OnceLock::from(tile);
            n += 1;
        }
        assert_eq!(n, l0.tiles.len(), "one tile per grid cell");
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
            Pool::shared().run(Priority::Normal, count, |i| {
                self.tile(TileKey { level: level as u8, x: i as u32 % l.tiles_x, y: i as u32 / l.tiles_x });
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
            self.downsample(k).into()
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
    ///
    /// Same bytes as the per-pixel version kept in the tests.
    pub fn tile_with_gutter(&self, k: TileKey) -> Vec<u8> {
        let mut out = vec![0u8; GUTTER_BYTES];
        self.write_tile_with_gutter(k, &mut out);
        out
    }

    /// [`Pyramid::tile_with_gutter`] into a buffer of [`GUTTER_BYTES`] that the caller reuses.
    /// Every byte is overwritten.
    ///
    /// Each row is one copy from the tile plus a pixel from the tile on either side. Past the
    /// image edge nothing is looked up: columns repeat the row's last pixel and rows repeat the
    /// row above, so an edge tile costs no more than one inside the image.
    pub fn write_tile_with_gutter(&self, k: TileKey, out: &mut [u8]) {
        const T: usize = TILE as usize;
        const ROW: usize = (T + 2) * 4;
        assert_eq!(out.len(), GUTTER_BYTES, "gutter buffer size");
        let l = &self.levels[k.level as usize];
        // In-image columns of this tile.
        let cols = (l.width - k.x * TILE).min(TILE) as usize;
        let (left, right) = (k.x > 0, k.x + 1 < l.tiles_x);
        let top = k.y * TILE;
        let mut last = None;
        for gy in 0..T + 2 {
            // The image row this one shows: the nearest one, past the top or bottom edge.
            let y = (top + gy as u32).saturating_sub(1).min(l.height - 1);
            let at = gy * ROW;
            if last.replace(y) == Some(y) {
                out.copy_within(at - ROW..at, at);
                continue;
            }
            let src = (y % TILE) as usize * T * 4;
            let row_of = |x: u32| &self.tile(TileKey { level: k.level, x, y: y / TILE })[src..src + T * 4];
            let (mid, row) = (row_of(k.x), &mut out[at..at + ROW]);
            row[4..4 + cols * 4].copy_from_slice(&mid[..cols * 4]);
            row[..4].copy_from_slice(if left { &row_of(k.x - 1)[(T - 1) * 4..] } else { &mid[..4] });
            if right {
                row[ROW - 4..].copy_from_slice(&row_of(k.x + 1)[..4]);
            } else {
                let edge: [u8; 4] = mid[(cols - 1) * 4..cols * 4].try_into().expect("four bytes");
                row[4 + cols * 4..].as_chunks_mut::<4>().0.fill(edge);
            }
        }
    }

    /// Every tile, at every level, whose uploaded pixels change when level-0 pixels in `rect`
    /// change. `rect` is `[x0, y0, x1, y1]` in level-0 pixels, end exclusive, clipped to the
    /// image.
    ///
    /// At each level the rect is scaled down (rounding outwards) and grown by one pixel, because
    /// each atlas slot carries a one-pixel gutter copied from its neighbours: an edit in the
    /// first or last column or row of a tile also changes the neighbouring tile's gutter. Pixels
    /// past the image edge repeat the edge pixel, but those sit in the same tile, so clipping to
    /// the level size is enough.
    pub fn dirty_tiles(&self, rect: [u32; 4]) -> Vec<TileKey> {
        let x1 = rect[2].min(self.width);
        let y1 = rect[3].min(self.height);
        if rect[0] >= x1 || rect[1] >= y1 {
            return vec![];
        }
        let mut out = vec![];
        for (level, l) in self.levels.iter().enumerate() {
            let s = 1u64 << level;
            let scale_down = |v: u32| (v as u64 / s) as u32;
            let scale_up = |v: u32| (v as u64).div_ceil(s) as u32;
            let gx0 = scale_down(rect[0]).saturating_sub(1);
            let gy0 = scale_down(rect[1]).saturating_sub(1);
            let gx1 = (scale_up(x1) + 1).min(l.width);
            let gy1 = (scale_up(y1) + 1).min(l.height);
            for y in gy0 / TILE..=(gy1 - 1) / TILE {
                for x in gx0 / TILE..=(gx1 - 1) / TILE {
                    out.push(TileKey { level: level as u8, x, y });
                }
            }
        }
        out
    }

    /// Overwrites level-0 pixels at `(x, y)` with a `w` x `h` block of RGBA8 (straight alpha,
    /// rows top to bottom, no padding), and drops the mip tiles above it so they rebuild on next
    /// use. Pair it with the renderer's `invalidate` so resident tiles re-upload.
    ///
    /// Takes `&mut self`: a pyramid shared behind an `Arc` needs exclusive access first.
    pub fn write_rgba8(&mut self, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) {
        assert_eq!(rgba.len(), w as usize * h as usize * 4, "buffer size");
        assert!(x + w <= self.width && y + h <= self.height, "rect inside the image");
        if w == 0 || h == 0 {
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        let l0 = &mut self.levels[0];
        for ty in y / TILE..=(y + h - 1) / TILE {
            for tx in x / TILE..=(x + w - 1) / TILE {
                let i = (ty * l0.tiles_x + tx) as usize;
                l0.edited[i] = generation;
                // Copies the tile first if a snapshot still shares it.
                let tile = Arc::make_mut(l0.tiles[i].get_mut().expect("level 0 is filled at construction"));
                // The part of the rect inside this tile, in image pixels.
                let (cx0, cx1) = (x.max(tx * TILE), (x + w).min((tx + 1) * TILE));
                let (cy0, cy1) = (y.max(ty * TILE), (y + h).min((ty + 1) * TILE));
                let n = (cx1 - cx0) as usize * 4;
                for gy in cy0..cy1 {
                    let src = ((gy - y) as usize * w as usize + (cx0 - x) as usize) * 4;
                    let dst = (((gy - ty * TILE) * TILE + (cx0 - tx * TILE)) * 4) as usize;
                    tile[dst..dst + n].copy_from_slice(&rgba[src..src + n]);
                }
            }
        }
        self.drop_mips(x / TILE..=(x + w - 1) / TILE, y / TILE..=(y + h - 1) / TILE);
    }

    /// Swaps in whole level-0 tiles, `((x, y), pixels)` with `TILE_BYTES` of RGBA8 each, as one
    /// write: the generation goes up by one (not at all without tiles), and the mip tiles above
    /// drop so they rebuild on next use. Nothing is copied, and a snapshot keeps the old tiles.
    /// Bytes past the image edge are never read. Pair it with the renderer's `invalidate_changed`.
    pub fn replace_tiles(&mut self, tiles: impl IntoIterator<Item = ((u32, u32), Arc<[u8]>)>) {
        let mut started = false;
        for ((x, y), tile) in tiles {
            assert_eq!(tile.len(), TILE_BYTES, "tile size");
            if !std::mem::replace(&mut started, true) {
                self.generation += 1;
            }
            let l0 = &mut self.levels[0];
            assert!(x < l0.tiles_x && y < l0.tiles_y, "tile inside the image");
            let i = (y * l0.tiles_x + x) as usize;
            l0.tiles[i] = OnceLock::from(tile);
            l0.edited[i] = self.generation;
            self.drop_mips(x..=x, y..=y);
        }
    }

    /// Drops the mip tiles above these level-0 tiles and marks them written in this generation.
    fn drop_mips(&mut self, xs: RangeInclusive<u32>, ys: RangeInclusive<u32>) {
        for (level, l) in self.levels.iter_mut().enumerate().skip(1) {
            for ty in ys.start() >> level..=ys.end() >> level {
                for tx in xs.start() >> level..=xs.end() >> level {
                    let i = (ty * l.tiles_x + tx) as usize;
                    l.tiles[i].take();
                    l.edited[i] = self.generation;
                }
            }
        }
    }

    /// A copy that shares every tile built so far, for building mips on another thread while
    /// this pyramid takes more edits. Costs one reference count per built tile.
    pub fn snapshot(&self) -> Pyramid {
        Pyramid {
            width: self.width,
            height: self.height,
            generation: self.generation,
            levels: self
                .levels
                .iter()
                .map(|l| Level {
                    width: l.width,
                    height: l.height,
                    tiles_x: l.tiles_x,
                    tiles_y: l.tiles_y,
                    tiles: l.tiles.iter().map(|t| t.get().map(|a| OnceLock::from(a.clone())).unwrap_or_default()).collect(),
                    edited: l.edited.clone(),
                })
                .collect(),
        }
    }

    /// True when [`Pyramid::tile_with_gutter`] for `k` needs no mip rebuild: the tile and its
    /// in-image neighbours at the same level are built.
    pub fn gutter_ready(&self, k: TileKey) -> bool {
        let l = &self.levels[k.level as usize];
        Self::neighbourhood(l, k).all(|i| l.tiles[i].get().is_some())
    }

    /// Builds every mip tile that [`Pyramid::tile_with_gutter`] needs for each of `keys`, so
    /// that [`Pyramid::gutter_ready`] holds for them afterwards. Works level by level from the
    /// finest, building only the missing tiles under `keys`, each level split across the
    /// process's [`Pool`]. For a fresh image and the root tile this is the whole pyramid.
    ///
    /// False if `cancel` stopped it early. Every tile built by then stays built, so a later call
    /// goes on from there, and another thread sharing this pyramid can [`Pyramid::adopt`] what
    /// is done so far at any time.
    pub fn build_gutters(&self, keys: &[TileKey], priority: Priority, cancel: &Cancel) -> bool {
        let Some(top) = keys.iter().map(|k| k.level as usize).max() else { return true };
        let mut need: Vec<std::collections::BTreeSet<usize>> = vec![Default::default(); top + 1];
        for &k in keys {
            let l = &self.levels[k.level as usize];
            need[k.level as usize].extend(Self::neighbourhood(l, k).filter(|&i| l.tiles[i].get().is_none()));
        }
        for level in (2..=top).rev() {
            let (l, below) = (&self.levels[level], &self.levels[level - 1]);
            let children: Vec<usize> = need[level]
                .iter()
                .flat_map(|&i| {
                    let (x, y) = (i as u32 % l.tiles_x, i as u32 / l.tiles_x);
                    (y * 2..(y * 2 + 2).min(below.tiles_y))
                        .flat_map(move |cy| (x * 2..(x * 2 + 2).min(below.tiles_x)).map(move |cx| (cy * below.tiles_x + cx) as usize))
                })
                .filter(|&i| below.tiles[i].get().is_none())
                .collect();
            need[level - 1].extend(children);
        }
        for (level, set) in need.iter().enumerate().skip(1) {
            let tiles_x = self.levels[level].tiles_x;
            let todo: Vec<usize> = set.iter().copied().collect();
            let all = Pool::shared().run_until(priority, todo.len(), cancel, |n| {
                let i = todo[n];
                self.tile(TileKey { level: level as u8, x: i as u32 % tiles_x, y: i as u32 / tiles_x });
            });
            if !all {
                return false;
            }
        }
        true
    }

    /// True when no write since generation `generation` changed the pixels that
    /// [`Pyramid::tile_with_gutter`] returns for `k`: the tile itself or the neighbours its
    /// one-pixel border comes from.
    pub fn unchanged_since(&self, k: TileKey, generation: u64) -> bool {
        let l = &self.levels[k.level as usize];
        Self::neighbourhood(l, k).all(|i| l.edited[i] <= generation)
    }

    /// Indices of `k` and its up to eight neighbours inside the level.
    fn neighbourhood(l: &Level, k: TileKey) -> impl Iterator<Item = usize> + '_ {
        let (x0, x1) = (k.x.saturating_sub(1), (k.x + 1).min(l.tiles_x - 1));
        let (y0, y1) = (k.y.saturating_sub(1), (k.y + 1).min(l.tiles_y - 1));
        (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| (y * l.tiles_x + x) as usize))
    }

    /// Takes the mip tiles `snap` built that this pyramid lacks and no later write changed, so
    /// they are not built twice. `snap` may still be building.
    pub fn adopt(&self, snap: &Pyramid) {
        assert_eq!((self.width, self.height), (snap.width, snap.height), "same image");
        for (l, s) in self.levels.iter().zip(&snap.levels).skip(1) {
            for (i, t) in s.tiles.iter().enumerate() {
                if l.tiles[i].get().is_none()
                    && l.edited[i] <= snap.generation
                    && let Some(t) = t.get()
                {
                    let _ = l.tiles[i].set(t.clone());
                }
            }
        }
    }

    /// Builds a mip tile from the up to four tiles below it.
    ///
    /// Image edges are worked out once per source tile, not per pixel: a source tile wholly
    /// inside the image takes the plain 2x2 loop, and only a tile on the right or bottom edge
    /// takes the loop that counts in-image pixels. A source tile whose pixels are all opaque
    /// skips the alpha weighting. Every path does the same float operations in the same order
    /// as `downsample_reference`, so the output is identical byte for byte.
    fn downsample(&self, k: TileKey) -> Box<[u8]> {
        let below = &self.levels[k.level as usize - 1];
        let dec = decode_lut();
        let enc = encode_lut();
        let mut out = vec![0u8; TILE_BYTES].into_boxed_slice();
        const ROW: usize = TILE as usize * 4;
        const HALF: usize = TILE as usize / 2;
        for qy in 0..2u32 {
            for qx in 0..2u32 {
                let (sx, sy) = (k.x * 2 + qx, k.y * 2 + qy);
                if sx >= below.tiles_x || sy >= below.tiles_y {
                    continue;
                }
                let src = self.tile(TileKey { level: k.level - 1, x: sx, y: sy });
                // In-image pixels of this source tile.
                let vw = (below.width - sx * TILE).min(TILE) as usize;
                let vh = (below.height - sy * TILE).min(TILE) as usize;
                let (ox, oy) = (qx as usize * HALF, qy as usize * HALF);
                if vw == TILE as usize && vh == TILE as usize {
                    let opaque = src.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
                    for y in 0..HALF {
                        let r0 = &src[2 * y * ROW..][..ROW];
                        let r1 = &src[(2 * y + 1) * ROW..][..ROW];
                        let o = &mut out[((oy + y) * TILE as usize + ox) * 4..][..HALF * 4];
                        let quads = r0.as_chunks::<8>().0.iter().zip(r1.as_chunks::<8>().0).zip(o.as_chunks_mut::<4>().0);
                        if opaque {
                            for ((a, b), d) in quads {
                                // Alpha is 1.0 for all four: x * 1.0 is exact, the sum is 4.0,
                                // and / 4.0 is exact, so this matches the weighted path.
                                for c in 0..3 {
                                    let s = 0.0 + dec[a[c] as usize] + dec[a[4 + c] as usize] + dec[b[c] as usize] + dec[b[4 + c] as usize];
                                    d[c] = encode_with(enc, s / 4.0);
                                }
                                d[3] = 255;
                            }
                        } else {
                            for ((a, b), d) in quads {
                                weighted(dec, enc, &[&a[..4], &a[4..], &b[..4], &b[4..]], d);
                            }
                        }
                    }
                } else {
                    // Right or bottom edge: only in-image pixels count, so odd-sized edges stay
                    // opaque.
                    for y in 0..vh.div_ceil(2) {
                        let rows = if 2 * y + 1 < vh { 2 } else { 1 };
                        for x in 0..vw.div_ceil(2) {
                            let cols = if 2 * x + 1 < vw { 2 } else { 1 };
                            let mut px: [&[u8]; 4] = [&[]; 4];
                            let mut n = 0;
                            // Same order as the reference: (0,0), (1,0), (0,1), (1,1).
                            for dy in 0..rows {
                                for dx in 0..cols {
                                    let si = ((2 * y + dy) * TILE as usize + 2 * x + dx) * 4;
                                    px[n] = &src[si..si + 4];
                                    n += 1;
                                }
                            }
                            let di = ((oy + y) * TILE as usize + ox + x) * 4;
                            weighted(dec, enc, &px[..n], (&mut out[di..di + 4]).try_into().unwrap());
                        }
                    }
                }
            }
        }
        out
    }

    /// The original per-pixel `downsample`, kept as the reference the fast one must match byte
    /// for byte.
    #[cfg(test)]
    fn downsample_reference(&self, k: TileKey) -> Box<[u8]> {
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
                                out[di + c] = encode_lut()[((rgb[c] / alpha).clamp(0.0, 1.0) * u16::MAX as f32).round() as usize];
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

/// One mip pixel from up to four straight-alpha sRGB pixels: the alpha-weighted mean in linear
/// light, and the mean alpha. Same operations, in the same order, as `downsample_reference`.
#[inline(always)]
fn weighted(dec: &[f32; 256], enc: &[u8; 1 << 16], px: &[&[u8]], d: &mut [u8; 4]) {
    let mut rgb = [0f32; 3];
    let mut alpha = 0f32;
    for p in px {
        let a = p[3] as f32 / 255.0;
        for c in 0..3 {
            rgb[c] += dec[p[c] as usize] * a;
        }
        alpha += a;
    }
    if alpha > 0.0 {
        for c in 0..3 {
            d[c] = encode_with(enc, rgb[c] / alpha);
        }
    }
    if !px.is_empty() {
        d[3] = round_u16(alpha / px.len() as f32 * 255.0) as u8;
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

    fn keys(p: &Pyramid, rect: [u32; 4], level: u8) -> Vec<(u32, u32)> {
        let mut v: Vec<(u32, u32)> = p.dirty_tiles(rect).into_iter().filter(|k| k.level == level).map(|k| (k.x, k.y)).collect();
        v.sort();
        v
    }

    #[test]
    fn dirty_rect_inside_one_tile_marks_only_that_tile() {
        let p = checker(1024, 1024); // 4x4 tiles, levels 0..=2
        assert_eq!(keys(&p, [300, 300, 340, 340], 0), [(1, 1)]);
        // One tile per coarser level too: level 1 is 2x2 tiles, level 2 is the root.
        assert_eq!(keys(&p, [300, 300, 340, 340], 1), [(0, 0)]);
        assert_eq!(keys(&p, [300, 300, 340, 340], 2), [(0, 0)]);
        assert_eq!(p.dirty_tiles([300, 300, 340, 340]).len(), 3);
    }

    #[test]
    fn dirty_rect_on_a_tile_edge_marks_the_gutter_neighbour() {
        let p = checker(1024, 1024);
        // Last column of tile 1 (x = 511) is the left gutter of tile 2.
        assert_eq!(keys(&p, [511, 300, 512, 301], 0), [(1, 1), (2, 1)]);
        // First column of tile 2 (x = 512) is the right gutter of tile 1.
        assert_eq!(keys(&p, [512, 300, 513, 301], 0), [(1, 1), (2, 1)]);
        // One pixel in, the neighbour is untouched.
        assert_eq!(keys(&p, [513, 300, 514, 301], 0), [(2, 1)]);
        assert_eq!(keys(&p, [510, 300, 511, 301], 0), [(1, 1)]);
        // A tile's corner pixel also reaches the three tiles diagonal and beside it.
        assert_eq!(keys(&p, [256, 256, 257, 257], 0), [(0, 0), (0, 1), (1, 0), (1, 1)]);
    }

    #[test]
    fn dirty_rect_gutter_reaches_mip_neighbours() {
        let p = checker(1024, 1024);
        // Level-0 x 510..514 is level-1 x 255..257: both sides of the level-1 tile seam at 256.
        assert_eq!(keys(&p, [510, 10, 514, 11], 1), [(0, 0), (1, 0)]);
        // Level-0 x 500..502 is level-1 x 250..251, grown to 249..252: one level-1 tile.
        assert_eq!(keys(&p, [500, 10, 502, 11], 1), [(0, 0)]);
    }

    #[test]
    fn dirty_rect_is_clipped_to_the_image() {
        let p = checker(600, 300); // 3x2 tiles at level 0
        assert_eq!(keys(&p, [590, 290, 9000, 9000], 0), [(2, 1)]);
        assert!(p.dirty_tiles([600, 0, 700, 10]).is_empty(), "wholly outside");
        assert!(p.dirty_tiles([10, 10, 10, 20]).is_empty(), "empty");
        // The whole image marks every tile at every level.
        let all: usize = p.levels.iter().map(|l| (l.tiles_x * l.tiles_y) as usize).sum();
        assert_eq!(p.dirty_tiles([0, 0, 600, 300]).len(), all);
    }

    #[test]
    fn write_updates_level_0_and_rebuilds_mips() {
        let mut p = checker(600, 300);
        assert_eq!(p.pixel(1, 150, 10), [188, 188, 188, 255]);
        // Paint a 40x20 white block across the seam between tiles 0 and 1.
        p.write_rgba8(240, 0, 40, 20, &[255; 40 * 20 * 4]);
        assert_eq!(p.pixel(0, 240, 0), [255, 255, 255, 255]);
        assert_eq!(p.pixel(0, 279, 19), [255, 255, 255, 255]);
        assert_eq!(p.pixel(0, 280, 0)[0], 255 * ((280 % 2 == 0) as u8), "outside the block is unchanged");
        // Level 1 under the block is all white now; elsewhere it is still the 188 average.
        assert_eq!(p.pixel(1, 125, 5), [255, 255, 255, 255]);
        assert_eq!(p.pixel(1, 200, 100), [188, 188, 188, 255]);
        assert_eq!(p.pixel(2, 62, 2), [255, 255, 255, 255], "level 2 rebuilt too");
    }

    /// Noise from a fixed seed. `alpha` picks each pixel's alpha from a random byte.
    fn noise(w: u32, h: u32, seed: u64, alpha: impl Fn(u8) -> u8) -> Pyramid {
        let mut st = seed;
        let mut next = || {
            st ^= st << 13;
            st ^= st >> 7;
            st ^= st << 17;
            st as u8
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        for p in px.as_chunks_mut::<4>().0 {
            *p = [next(), next(), next(), alpha(next())];
        }
        Pyramid::from_rgba8(w, h, &px)
    }

    /// Every mip tile from the fast `downsample` equals the reference, byte for byte.
    fn assert_matches_reference(p: &Pyramid) {
        for level in 1..p.levels.len() {
            let l = &p.levels[level];
            for y in 0..l.tiles_y {
                for x in 0..l.tiles_x {
                    let k = TileKey { level: level as u8, x, y };
                    let (fast, slow) = (p.downsample(k), p.downsample_reference(k));
                    if let Some(i) = fast.iter().zip(slow.iter()).position(|(a, b)| a != b) {
                        let px = i / 4;
                        panic!(
                            "{k:?} differs at pixel ({}, {}): fast {:?}, reference {:?}",
                            px % TILE as usize,
                            px / TILE as usize,
                            &fast[px * 4..px * 4 + 4],
                            &slow[px * 4..px * 4 + 4]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn downsample_matches_reference_opaque() {
        // Odd sizes put partial tiles on the right and bottom edges at every level.
        assert_matches_reference(&noise(1001, 613, 1, |_| 255));
        assert_matches_reference(&noise(512, 512, 2, |_| 255));
    }

    #[test]
    fn downsample_matches_reference_with_alpha() {
        // Any alpha, including 0 and 255.
        assert_matches_reference(&noise(1001, 613, 3, |a| a));
        // Mostly opaque with some transparent and partial pixels, so one non-opaque pixel
        // sends a whole tile down the weighted path.
        assert_matches_reference(&noise(777, 1030, 4, |a| match a {
            0..8 => 0,
            8..16 => a * 16,
            _ => 255,
        }));
        // Fully transparent.
        assert_matches_reference(&noise(600, 300, 5, |_| 0));
    }

    #[test]
    fn downsample_matches_reference_after_writes() {
        let mut p = noise(1001, 613, 6, |a| a);
        p.build_all_levels();
        // An opaque block across tile seams and an edge, then a transparent one.
        p.write_rgba8(200, 100, 801, 400, &[30, 200, 90, 255].repeat(801 * 400));
        p.write_rgba8(250, 250, 40, 40, &[0; 40 * 40 * 4]);
        assert_matches_reference(&p);
    }

    /// The per-pixel `tile_with_gutter` it replaced.
    fn gutter_reference(p: &Pyramid, k: TileKey) -> Vec<u8> {
        let side = (TILE + 2) as usize;
        let mut out = vec![0u8; side * side * 4];
        let (ox, oy) = (k.x as i64 * TILE as i64, k.y as i64 * TILE as i64);
        for gy in 0..side {
            for gx in 0..side {
                let px = p.pixel(k.level, ox + gx as i64 - 1, oy + gy as i64 - 1);
                let o = (gy * side + gx) * 4;
                out[o..o + 4].copy_from_slice(&px);
            }
        }
        out
    }

    #[test]
    fn gutter_matches_per_pixel_reference() {
        // Odd sizes: partial tiles on the right and bottom edges at every level, and a level
        // narrower than one tile. Then edges that fall on a tile seam, one pixel, and one row.
        let sizes = [(1001, 613), (300, 1030), (257, 257), (512, 256), (1, 1), (700, 1)];
        // One buffer for every tile, as the renderer does: no byte of the last tile may survive.
        let mut reused = vec![0xAB; GUTTER_BYTES];
        for (i, (w, h)) in sizes.into_iter().enumerate() {
            let p = noise(w, h, 7 + i as u64, |a| a);
            for (level, l) in p.levels.iter().enumerate() {
                for y in 0..l.tiles_y {
                    for x in 0..l.tiles_x {
                        let k = TileKey { level: level as u8, x, y };
                        p.write_tile_with_gutter(k, &mut reused);
                        assert!(reused == gutter_reference(&p, k), "{w}x{h} {k:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn build_gutters_builds_only_what_the_keys_need() {
        let p = noise(2560, 2560, 10, |_| 255); // 10x10 tiles; levels 0..=4
        let k2 = TileKey { level: 2, x: 0, y: 0 };
        let never = Pool::shared().cancel_token();
        assert!(!p.gutter_ready(k2));
        assert!(p.build_gutters(&[k2], Priority::High, &never));
        assert!(p.gutter_ready(k2));
        // k2 and its neighbours (2,0),(0,1)... at level 2 cover level-1 tiles 0..4 in x and y.
        let built = |level: usize| p.levels[level].tiles.iter().filter(|t| t.get().is_some()).count();
        assert_eq!(built(2), 4, "k2 and its three in-image neighbours");
        assert_eq!(built(1), 16, "the children of those four");
        assert_eq!(built(3), 0, "nothing above the keys");
        let root = TileKey { level: p.coarsest(), x: 0, y: 0 };
        assert!(p.build_gutters(&[root], Priority::Low, &never));
        assert!(p.gutter_ready(root));
        assert!(p.levels.iter().skip(1).all(|l| l.tiles.iter().all(|t| t.get().is_some())), "the root needs every mip");
    }

    #[test]
    fn a_cancelled_build_keeps_what_it_built() {
        let p = noise(2560, 2560, 10, |_| 255);
        let snap = p.snapshot();
        let k = |level| TileKey { level, x: 0, y: 0 };
        assert!(snap.build_gutters(&[k(1)], Priority::High, &Pool::shared().cancel_token()));
        let cancel = Pool::shared().cancel_token();
        cancel.cancel();
        assert!(!snap.build_gutters(&[k(4)], Priority::High, &cancel), "says it stopped");
        assert!(!snap.gutter_ready(k(4)));
        p.adopt(&snap);
        assert!(p.gutter_ready(k(1)) && !p.gutter_ready(k(2)));
    }

    #[test]
    fn snapshot_shares_tiles_and_writes_copy_on_write() {
        let mut p = checker(1024, 1024); // 4x4 tiles, levels 0..=2
        p.build_all_levels();
        let snap = p.snapshot();
        assert_eq!(snap.generation, 0);
        p.write_rgba8(300, 300, 10, 10, &[255, 0, 0, 255].repeat(100));
        assert_eq!(p.pixel(0, 300, 300), [255, 0, 0, 255]);
        assert_eq!(snap.pixel(0, 300, 300), [255, 255, 255, 255], "the snapshot keeps the old pixels");
        // The write dropped level-1 tile (0,0) and the root; the snapshot still has its copies.
        assert!(!p.gutter_ready(TileKey { level: 1, x: 0, y: 0 }));
        assert!(snap.gutter_ready(TileKey { level: 1, x: 0, y: 0 }));
    }

    /// Whole-tile swaps behave as a write of the same pixels: same mips, one generation however
    /// many tiles, and a snapshot keeps what it had.
    #[test]
    fn replace_tiles_matches_a_write_of_the_same_pixels() {
        let (w, h) = (700, 600);
        let mut a = noise(w, h, 1, |a| a);
        let new = noise(w, h, 2, |a| a);
        let tile = |p: &Pyramid, x, y| p.levels[0].tiles[(y * p.levels[0].tiles_x + x) as usize].get().unwrap().clone();
        a.build_all_levels();
        let before = a.snapshot();
        a.replace_tiles([]);
        assert_eq!(a.generation, 0, "no tiles, no edit");
        // Garbage past the image edge in the corner tile must not reach a mip or a gutter.
        let mut corner = tile(&new, 2, 2).to_vec();
        for (i, px) in corner.chunks_mut(4).enumerate() {
            if i as u32 % TILE >= w - 2 * TILE || i as u32 / TILE >= h - 2 * TILE {
                px.fill(0xEE);
            }
        }
        a.replace_tiles([((0, 0), tile(&new, 0, 0)), ((2, 2), corner.into())]);
        assert_eq!(a.generation, 1);
        assert_eq!(before.pixel(0, 5, 5), noise(w, h, 1, |a| a).pixel(0, 5, 5));
        let key = |level, x, y| TileKey { level, x, y };
        assert!(!a.unchanged_since(key(0, 0, 0), 0) && !a.unchanged_since(key(2, 0, 0), 0));
        assert!(a.levels[1].tiles[1].get().is_some(), "a mip above untouched tiles stays built");

        let mut want = noise(w, h, 1, |a| a);
        let block = |x0: u32, y0: u32, bw: u32, bh: u32| -> Vec<u8> {
            (0..bh).flat_map(|y| (0..bw).map(move |x| (x, y))).flat_map(|(x, y)| new.pixel(0, (x0 + x) as i64, (y0 + y) as i64)).collect()
        };
        want.write_rgba8(0, 0, TILE, TILE, &block(0, 0, TILE, TILE));
        want.write_rgba8(512, 512, w - 512, h - 512, &block(512, 512, w - 512, h - 512));
        for (level, l) in want.levels.iter().enumerate() {
            for (x, y) in (0..l.tiles_y).flat_map(|y| (0..l.tiles_x).map(move |x| (x, y))) {
                let k = key(level as u8, x, y);
                assert!(a.tile_with_gutter(k) == want.tile_with_gutter(k), "{k:?}");
            }
        }
    }

    #[test]
    fn shared_tiles_make_the_same_image() {
        let p = noise(300, 520, 3, |a| a);
        let q = Pyramid::from_shared_tiles(300, 520, p.levels[0].tiles.iter().map(|t| t.get().unwrap().clone()));
        for (x, y) in [(0, 0), (299, 519), (256, 255)] {
            assert_eq!(p.pixel(0, x, y), q.pixel(0, x, y));
        }
        assert_eq!(p.pixel(2, 10, 10), q.pixel(2, 10, 10));
    }

    #[test]
    fn unchanged_since_covers_the_tile_and_its_gutter_neighbours() {
        let mut p = checker(1024, 1024);
        let g = p.generation;
        p.write_rgba8(300, 300, 10, 10, &[0; 400]); // inside level-0 tile (1,1)
        let k = |level, x, y| TileKey { level, x, y };
        assert!(!p.unchanged_since(k(0, 1, 1), g), "the tile itself");
        assert!(!p.unchanged_since(k(0, 2, 2), g), "a diagonal neighbour: its gutter corner");
        assert!(p.unchanged_since(k(0, 3, 3), g), "two tiles away");
        assert!(!p.unchanged_since(k(1, 1, 1), g), "level-1 neighbour of the dropped tile (0,0)");
        assert!(p.unchanged_since(k(0, 1, 1), p.generation), "nothing since the write");
    }

    #[test]
    fn adopt_takes_only_mips_no_later_write_changed() {
        let mut p = checker(1024, 1024);
        let snap = p.snapshot();
        snap.build_all_levels();
        // Level-1 tile (0,0) changes after the snapshot; (1,1) does not.
        p.write_rgba8(10, 10, 4, 4, &[0; 64]);
        p.adopt(&snap);
        assert!(p.levels[1].tiles[3].get().is_some(), "level-1 (1,1) adopted");
        assert!(p.levels[1].tiles[0].get().is_none(), "level-1 (0,0) changed since: rebuilt from live pixels instead");
        assert!(p.levels[2].tiles[0].get().is_none(), "root changed since");
        assert_eq!(p.pixel(1, 5, 5)[0], 0, "rebuilt from the write");
    }

    #[test]
    fn round_u16_matches_f32_round_at_every_half() {
        // The only places two roundings can disagree are next to n + 0.5. Check a few ulps
        // either side of each one, plus the ends of the range.
        for n in 0..u16::MAX {
            let half = n as f32 + 0.5;
            let mut v = half;
            for _ in 0..4 {
                v = v.next_down();
            }
            for _ in 0..9 {
                assert_eq!(round_u16(v), v.round() as u16, "{v}");
                v = v.next_up();
            }
        }
        for v in [0.0, f32::MIN_POSITIVE, 0.49999997, 65534.996, 65535.0] {
            assert_eq!(round_u16(v), v.round() as u16, "{v}");
        }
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
