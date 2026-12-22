// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the port says a document looks like (`docs/design-raster-port.md`, "Compositing"), worked
//! out the slow and plain way: the whole canvas, one layer at a time, in `f64`. Nothing here is
//! meant to be fast or to be shared with an engine, so a mistake cannot hide in both.

use abyss_hadal_port_raster::{BlendMode, Content, Depth, DocSpec, Graph, Layer, LayerId, MAX_LEVEL, Mask, Op, Plane, TILE, level_size};
use std::collections::HashMap;

type Rgb = [f64; 3];

/// Red, green, blue and alpha, each colour already multiplied by alpha.
type Premul = [f64; 4];

/// A layer's own pixel: straight colour and alpha.
type Straight = (Rgb, f64);

/// The canvas, row by row.
#[derive(Clone)]
pub struct Image {
    size: (u32, u32),
    px: Vec<Premul>,
}

/// One plane's tiles by position, decoded to 0..=1 samples.
type Decoded = HashMap<(i32, i32), Vec<f64>>;

/// Every written tile.
#[derive(Clone, Default)]
pub struct Tiles(HashMap<(LayerId, Plane), Decoded>);

impl Tiles {
    /// Writes a tile given as the port carries it, or clears it.
    pub fn write(&mut self, depth: Depth, layer: LayerId, plane: Plane, at: (i32, i32), tile: Option<&[u8]>) {
        let tiles = self.0.entry((layer, plane)).or_default();
        match tile {
            None => drop(tiles.remove(&at)),
            Some(bytes) => {
                let mut samples = decode(depth, bytes);
                for (i, s) in samples.iter_mut().enumerate() {
                    if !s.is_finite() {
                        *s = 0.0;
                    }
                    if plane == Plane::Mask || i % 4 == 3 {
                        *s = s.clamp(0.0, 1.0);
                    }
                }
                tiles.insert(at, samples);
            }
        }
    }

    /// Drops the tiles of planes `graph` does not have.
    pub fn prune(&mut self, graph: &Graph) {
        self.0.retain(|&(layer, plane), _| graph.has_plane(layer, plane));
    }

    /// The samples at a canvas pixel. `None` where no tile was written.
    fn at<const N: usize>(&self, layer: LayerId, plane: Plane, offset: [i32; 2], x: u32, y: u32) -> Option<[f64; N]> {
        let (px, py) = (x as i32 - offset[0], y as i32 - offset[1]);
        let edge = TILE as i32;
        let tile = self.0.get(&(layer, plane))?.get(&(px.div_euclid(edge), py.div_euclid(edge)))?;
        let i = (py.rem_euclid(edge) * edge + px.rem_euclid(edge)) as usize * N;
        tile[i..].first_chunk().copied()
    }
}

/// Samples as the port stores them, 0..=1 for whole-number depths.
pub fn decode(depth: Depth, bytes: &[u8]) -> Vec<f64> {
    match depth {
        Depth::U8 => bytes.iter().map(|&b| f64::from(b) / 255.0).collect(),
        Depth::U16 => bytes.as_chunks().0.iter().map(|&b| f64::from(u16::from_ne_bytes(b)) / 65535.0).collect(),
        Depth::F32 => bytes.as_chunks().0.iter().map(|&b| f64::from(f32::from_ne_bytes(b))).collect(),
    }
}

pub fn encode(depth: Depth, samples: impl IntoIterator<Item = f64>) -> Vec<u8> {
    let whole = |v: f64, max: f64| (v.clamp(0.0, 1.0) * max).round();
    let samples = samples.into_iter();
    match depth {
        Depth::U8 => samples.map(|v| whole(v, 255.0) as u8).collect(),
        Depth::U16 => samples.flat_map(|v| (whole(v, 65535.0) as u16).to_ne_bytes()).collect(),
        Depth::F32 => samples.flat_map(|v| (v as f32).to_ne_bytes()).collect(),
    }
}

/// The whole document at full size.
pub fn composite(spec: &DocSpec, graph: &Graph, tiles: &Tiles) -> Image {
    let size = (spec.width, spec.height);
    Compositor { graph, tiles, depth: spec.depth, size }.siblings(None, Image::transparent(size))
}

impl Image {
    fn transparent(size: (u32, u32)) -> Image {
        Image { size, px: vec![[0.0; 4]; size.0 as usize * size.1 as usize] }
    }

    /// Tile (tx, ty) at `level`, premultiplied, transparent past the canvas edge. Each pixel is the
    /// mean of the canvas pixels under it.
    pub fn tile(&self, level: u8, (tx, ty): (u32, u32)) -> Vec<Premul> {
        assert!(level <= MAX_LEVEL);
        let (w, h) = level_size(self.size, level);
        let mut out = Vec::with_capacity((TILE * TILE) as usize);
        for y in ty * TILE..(ty + 1) * TILE {
            for x in tx * TILE..(tx + 1) * TILE {
                out.push(if x < w && y < h { self.mean(level, x, y) } else { [0.0; 4] });
            }
        }
        out
    }

    /// The canvas pixel at (x, y). `None` past the edge.
    pub fn pixel(&self, x: u32, y: u32) -> Option<Premul> {
        let (w, h) = self.size;
        (x < w && y < h).then(|| self.px[(y * w + x) as usize])
    }

    fn mean(&self, level: u8, x: u32, y: u32) -> Premul {
        let (w, h) = self.size;
        let (mut sum, mut n) = ([0.0; 4], 0.0);
        for cy in y << level..((y + 1) << level).min(h) {
            for cx in x << level..((x + 1) << level).min(w) {
                let p = self.px[(cy * w + cx) as usize];
                sum = std::array::from_fn(|c| sum[c] + p[c]);
                n += 1.0;
            }
        }
        sum.map(|s| s / n)
    }
}

pub fn premultiply((c, a): Straight) -> Premul {
    [c[0] * a, c[1] * a, c[2] * a, a]
}

pub fn unpremultiply([r, g, b, a]: Premul) -> Straight {
    if a > 0.0 { ([r / a, g / a, b / a], a) } else { ([0.0; 3], 0.0) }
}

fn mix(a: Premul, b: Premul, t: f64) -> Premul {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
}

struct Compositor<'a> {
    graph: &'a Graph,
    tiles: &'a Tiles,
    depth: Depth,
    size: (u32, u32),
}

impl Compositor<'_> {
    /// Composites the layers of one group onto `below`, bottom to top.
    fn siblings(&self, parent: Option<LayerId>, mut below: Image) -> Image {
        let mut layers = self.graph.children(parent).peekable();
        while let Some(layer) = layers.next() {
            let mut clipped = vec![];
            while let Some(l) = layers.next_if(|l| l.clip) {
                clipped.push(l);
            }
            // Hiding a layer hides what is clipped to it.
            if !layer.visible {
                continue;
            }
            match &layer.content {
                Content::Adjustment(op) => {
                    let adjusted = self.run(op, &below);
                    self.each(&mut below, |i, x, y, b| {
                        let (cb, ab) = unpremultiply(b);
                        let (ca, aa) = unpremultiply(adjusted.px[i]);
                        let c = self.over_backdrop(layer.blend, cb, ab, ca);
                        mix(b, premultiply((c, aa)), self.strength(layer, x, y))
                    });
                }
                Content::Group { isolated: false } => {
                    let inside = self.siblings(Some(layer.id), below.clone());
                    self.each(&mut below, |i, x, y, b| mix(b, inside.px[i], self.strength(layer, x, y)));
                }
                Content::Pixels { .. } | Content::Group { isolated: true } => {
                    let mut own = self.own_pixels(layer);
                    self.each(&mut own, |_, x, y, p| p.map(|v| v * self.mask(layer, x, y)));
                    for l in clipped.iter().filter(|l| l.visible) {
                        self.clip_onto(l, &mut own);
                    }
                    self.each(&mut below, |i, _, _, b| {
                        let (cb, ab) = unpremultiply(b);
                        let (cs, a) = unpremultiply(own.px[i]);
                        let a = a * f64::from(layer.opacity);
                        let c = self.over_backdrop(layer.blend, cb, ab, cs);
                        std::array::from_fn(|k| if k == 3 { a + ab * (1.0 - a) } else { a * c[k] + (1.0 - a) * b[k] })
                    });
                }
            }
        }
        below
    }

    /// A clipped layer changes the colour of `base` and never its alpha.
    fn clip_onto(&self, layer: &Layer, base: &mut Image) {
        let own = match &layer.content {
            Content::Adjustment(op) => self.run(op, base),
            _ => self.own_pixels(layer),
        };
        let adjusts = matches!(layer.content, Content::Adjustment(_));
        self.each(base, |i, x, y, b| {
            let (cb, ab) = unpremultiply(b);
            let (cs, alpha) = unpremultiply(own.px[i]);
            let a = if adjusts { 1.0 } else { alpha } * self.strength(layer, x, y);
            let mixed = self.blend(layer.blend, cb, cs);
            premultiply((std::array::from_fn(|k| cb[k] + (mixed[k] - cb[k]) * a), ab))
        });
    }

    /// The layer by itself, before its mask and opacity.
    fn own_pixels(&self, layer: &Layer) -> Image {
        let mut out = Image::transparent(self.size);
        match &layer.content {
            Content::Pixels { offset } => self.each(&mut out, |_, x, y, _| {
                let [r, g, b, a] = self.tiles.at(layer.id, Plane::Pixels, *offset, x, y).unwrap_or([0.0; 4]);
                premultiply(([r, g, b], a))
            }),
            Content::Group { .. } => out = self.siblings(Some(layer.id), out),
            Content::Adjustment(_) => unreachable!("an adjustment has no pixels of its own"),
        }
        out
    }

    fn mask(&self, layer: &Layer, x: u32, y: u32) -> f64 {
        match layer.mask {
            Some(Mask { offset, outside, enabled: true }) => {
                self.tiles.at(layer.id, Plane::Mask, offset, x, y).map_or(f64::from(outside), |[v]| v)
            }
            _ => 1.0,
        }
    }

    fn strength(&self, layer: &Layer, x: u32, y: u32) -> f64 {
        self.mask(layer, x, y) * f64::from(layer.opacity)
    }

    /// The source colour over a backdrop of alpha `ab`: blended only as far as there is a backdrop.
    fn over_backdrop(&self, mode: BlendMode, cb: Rgb, ab: f64, cs: Rgb) -> Rgb {
        let mixed = self.blend(mode, cb, cs);
        std::array::from_fn(|k| (1.0 - ab) * cs[k] + ab * mixed[k])
    }

    fn blend(&self, mode: BlendMode, cb: Rgb, cs: Rgb) -> Rgb {
        let clamp = |c: Rgb| c.map(|v| v.clamp(0.0, 1.0));
        if self.depth == Depth::F32 && mode.keeps_range() { blend(mode, cb, cs) } else { clamp(blend(mode, clamp(cb), clamp(cs))) }
    }

    fn run(&self, op: &Op, input: &Image) -> Image {
        let mut out = input.clone();
        let mut colours = |f: &dyn Fn(f64) -> f64| {
            self.each(&mut out, |_, _, _, p| {
                let (c, a) = unpremultiply(p);
                premultiply((c.map(f), a))
            })
        };
        match *op {
            Op::Invert => colours(&|c| 1.0 - c),
            Op::Levels { in_black, in_white, gamma, out_black, out_white } => {
                let [ib, iw, g, ob, ow] = [in_black, in_white, gamma, out_black, out_white].map(f64::from);
                colours(&|c| ob + ((c - ib) / (iw - ib)).clamp(0.0, 1.0).powf(1.0 / g) * (ow - ob));
            }
            Op::BoxBlur { radius } => {
                let (w, h) = (self.size.0 as usize, self.size.1 as usize);
                out.px = blur_rows(&out.px, w, radius as usize);
                let turned = blur_rows(&transpose(&out.px, w, h), h, radius as usize);
                out.px = transpose(&turned, h, w);
            }
        }
        out
    }

    /// Replaces each pixel with `f(index, x, y, pixel)`.
    fn each(&self, image: &mut Image, f: impl Fn(usize, u32, u32, Premul) -> Premul) {
        for (i, p) in image.px.iter_mut().enumerate() {
            let (x, y) = (i as u32 % self.size.0, i as u32 / self.size.0);
            *p = f(i, x, y, *p);
        }
    }
}

/// Averages each pixel with `radius` neighbours either side. Past an end, the end pixel repeats.
fn blur_rows(px: &[Premul], width: usize, radius: usize) -> Vec<Premul> {
    let blur = |row: &[Premul]| -> Vec<Premul> {
        let at = |i: isize| row[i.clamp(0, width as isize - 1) as usize];
        let r = radius as isize;
        let mut sum = (-r..=r).fold([0.0; 4], |s: Premul, i| std::array::from_fn(|c| s[c] + at(i)[c]));
        let mut out = Vec::with_capacity(width);
        for i in 0..width as isize {
            out.push(sum.map(|s| s / (2 * r + 1) as f64));
            sum = std::array::from_fn(|c| sum[c] + at(i + r + 1)[c] - at(i - r)[c]);
        }
        out
    };
    px.chunks_exact(width).flat_map(blur).collect()
}

fn transpose(px: &[Premul], width: usize, height: usize) -> Vec<Premul> {
    (0..width).flat_map(|x| (0..height).map(move |y| px[y * width + x])).collect()
}

/// The formulas of [`BlendMode`], on colours as they come.
pub fn blend(mode: BlendMode, cb: Rgb, cs: Rgb) -> Rgb {
    let each = |f: fn(f64, f64) -> f64| std::array::from_fn(|k| f(cb[k], cs[k]));
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Multiply => each(|b, s| b * s),
        BlendMode::Screen => each(screen),
        BlendMode::Overlay => each(|b, s| hard_light(s, b)),
        BlendMode::Darken => each(f64::min),
        BlendMode::Lighten => each(f64::max),
        BlendMode::ColorDodge => each(|b, s| match (b, s) {
            (0.0, _) => 0.0,
            (_, 1.0) => 1.0,
            _ => (b / (1.0 - s)).min(1.0),
        }),
        BlendMode::ColorBurn => each(|b, s| match (b, s) {
            (1.0, _) => 1.0,
            (_, 0.0) => 0.0,
            _ => 1.0 - ((1.0 - b) / s).min(1.0),
        }),
        BlendMode::HardLight => each(hard_light),
        BlendMode::SoftLight => each(soft_light),
        BlendMode::Difference => each(|b, s| (b - s).abs()),
        BlendMode::Exclusion => each(|b, s| b + s - 2.0 * b * s),
        BlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        BlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        BlendMode::Color => set_lum(cs, lum(cb)),
        BlendMode::Luminosity => set_lum(cb, lum(cs)),
        BlendMode::LinearDodge => each(|b, s| b + s),
        BlendMode::LinearBurn => each(|b, s| (b + s - 1.0).max(0.0)),
        BlendMode::Subtract => each(|b, s| (b - s).max(0.0)),
        BlendMode::Divide => each(|b, s| match (b, s) {
            (0.0, _) => 0.0,
            (_, 0.0) => 1.0,
            _ => (b / s).min(1.0),
        }),
    }
}

fn screen(b: f64, s: f64) -> f64 {
    b + s - b * s
}

fn hard_light(b: f64, s: f64) -> f64 {
    if s <= 0.5 { b * 2.0 * s } else { screen(b, 2.0 * s - 1.0) }
}

fn soft_light(b: f64, s: f64) -> f64 {
    if s <= 0.5 {
        b - (1.0 - 2.0 * s) * b * (1.0 - b)
    } else {
        let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
        b + (2.0 * s - 1.0) * (d - b)
    }
}

fn lum([r, g, b]: Rgb) -> f64 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn min_max(c: Rgb) -> (f64, f64) {
    (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]))
}

fn sat(c: Rgb) -> f64 {
    let (lo, hi) = min_max(c);
    hi - lo
}

fn set_sat(c: Rgb, s: f64) -> Rgb {
    let (lo, hi) = min_max(c);
    if hi > lo { c.map(|v| (v - lo) * s / (hi - lo)) } else { [0.0; 3] }
}

fn set_lum(c: Rgb, l: f64) -> Rgb {
    let d = l - lum(c);
    let c = c.map(|v| v + d);
    let (lo, hi) = min_max(c);
    let c = if lo < 0.0 { c.map(|v| l + (v - l) * l / (l - lo)) } else { c };
    if hi > 1.0 { c.map(|v| l + (v - l) * (1.0 - l) / (hi - l)) } else { c }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(got: Rgb, want: Rgb) {
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-9), "{got:?} is not {want:?}");
    }

    /// Values worked out by hand from the W3C text, so the reference is not its own judge.
    #[test]
    fn blend_formulas() {
        let (b, s) = ([0.2, 0.5, 0.8], [0.6, 0.25, 0.9]);
        let check = |mode, want| close(blend(mode, b, s), want);
        check(BlendMode::Normal, s);
        check(BlendMode::Multiply, [0.12, 0.125, 0.72]);
        check(BlendMode::Screen, [0.68, 0.625, 0.98]);
        check(BlendMode::Overlay, [0.24, 0.25, 0.96]);
        check(BlendMode::Darken, [0.2, 0.25, 0.8]);
        check(BlendMode::Lighten, [0.6, 0.5, 0.9]);
        check(BlendMode::ColorDodge, [0.5, 0.5 / 0.75, 1.0]);
        check(BlendMode::ColorBurn, [0.0, 0.0, 1.0 - 0.2 / 0.9]);
        check(BlendMode::HardLight, [0.36, 0.25, 0.96]);
        // Red: D(0.2) = ((3.2 - 12) * 0.2 + 4) * 0.2 = 0.448.
        check(BlendMode::SoftLight, [0.2 + 0.2 * 0.248, 0.375, 0.8 + 0.8 * (0.8f64.sqrt() - 0.8)]);
        check(BlendMode::Difference, [0.4, 0.25, 0.1]);
        check(BlendMode::Exclusion, [0.56, 0.5, 0.26]);
        check(BlendMode::LinearDodge, [0.8, 0.75, 1.7]);
        check(BlendMode::LinearBurn, [0.0, 0.0, 0.7]);
        check(BlendMode::Subtract, [0.0, 0.25, 0.0]);
        check(BlendMode::Divide, [0.2 / 0.6, 1.0, 0.8 / 0.9]);
    }

    /// The four that mix channels, by what defines them.
    #[test]
    fn hue_saturation_color_luminosity() {
        // Close enough together that nothing is clipped, so the properties hold exactly.
        let (b, s) = ([0.4, 0.5, 0.45], [0.55, 0.45, 0.5]);
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
        for (mode, l, st) in [
            (BlendMode::Hue, lum(b), sat(b)),
            (BlendMode::Saturation, lum(b), sat(s)),
            (BlendMode::Color, lum(b), sat(s)),
            (BlendMode::Luminosity, lum(s), sat(b)),
        ] {
            let c = blend(mode, b, s);
            near(lum(c), l);
            near(sat(c), st);
        }
        // Hue and Color take the source's order of channels, the others the backdrop's.
        assert!(blend(BlendMode::Hue, b, s)[0] > blend(BlendMode::Hue, b, s)[1]);
        assert!(blend(BlendMode::Saturation, b, s)[0] < blend(BlendMode::Saturation, b, s)[1]);
        // Clipping, by hand: red at the luminosity of white is white; of black, black.
        close(blend(BlendMode::Color, [1.0; 3], [1.0, 0.0, 0.0]), [1.0; 3]);
        close(blend(BlendMode::Color, [0.0; 3], [1.0, 0.0, 0.0]), [0.0; 3]);
        // Red at luminosity 0.5: 1.2, 0.2, 0.2, pulled back so the largest is 1.
        close(blend(BlendMode::Color, [0.5; 3], [1.0, 0.0, 0.0]), [1.0, 0.5 - 0.15 / 0.7, 0.5 - 0.15 / 0.7]);
    }

    #[test]
    fn edges_of_dodge_burn_and_divide() {
        let one = |mode, b: f64, s: f64| blend(mode, [b; 3], [s; 3])[0];
        assert_eq!([one(BlendMode::ColorDodge, 0.0, 1.0), one(BlendMode::ColorDodge, 0.1, 1.0)], [0.0, 1.0]);
        assert_eq!([one(BlendMode::ColorBurn, 1.0, 0.0), one(BlendMode::ColorBurn, 0.9, 0.0)], [1.0, 0.0]);
        assert_eq!([one(BlendMode::Divide, 0.0, 0.0), one(BlendMode::Divide, 0.1, 0.0)], [0.0, 1.0]);
    }

    #[test]
    fn blur_repeats_the_edge() {
        let px = |v: f64| [v, v, v, 1.0];
        let row = [px(0.0), px(0.3), px(0.9)];
        let got: Vec<f64> = blur_rows(&row, 3, 1).iter().map(|p| p[0]).collect();
        for (g, w) in got.iter().zip([0.1, 0.4, 0.7]) {
            assert!((g - w).abs() < 1e-12, "{got:?}");
        }
        assert_eq!(transpose(&transpose(&row, 3, 1), 1, 3), row);
    }

    #[test]
    fn samples_round_trip() {
        for depth in [Depth::U8, Depth::U16, Depth::F32] {
            let v = [0.0, 0.2, 1.0];
            assert!(decode(depth, &encode(depth, v)).iter().zip(v).all(|(a, b)| (a - b).abs() < 0.003));
        }
        assert_eq!(decode(Depth::F32, &encode(Depth::F32, [-2.0, 4.0])), [-2.0, 4.0], "floats are not clamped");
    }
}
