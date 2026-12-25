// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the port says a document looks like (`docs/design-raster-port.md`, "Compositing"), worked
//! out the slow and plain way: the whole canvas, one layer at a time, in `f64`. Nothing here is
//! meant to be fast or to be shared with an engine, so a mistake cannot hide in both.

use abyss_hadal_port_raster::{
    Band, BlendMode, Channel, Combine, Composite, Content, Depth, DocSpec, Graph, Layer, LayerId, MAX_LEVEL, MaskInput, MaskSource,
    MaskStep, Op, Painted, Plane, Sampling, Shape, TILE, TIP, Transform, dissolve_threshold, level_size,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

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
type Decoded = HashMap<(i32, i32), Arc<[f64]>>;

/// Every written tile.
#[derive(Clone, Default)]
pub struct Tiles(HashMap<(LayerId, Plane), Decoded>);

impl Tiles {
    /// Writes a tile given as the port carries it, or clears it.
    pub fn write(&mut self, depth: Depth, layer: LayerId, plane: Plane, at: (i32, i32), tile: Option<&[u8]>) {
        let tiles = self.0.entry((layer, plane)).or_default();
        match tile {
            None => drop(tiles.remove(&at)),
            Some(bytes) => drop(tiles.insert(at, stored(depth, plane, bytes))),
        }
    }

    /// Puts in a tile that [`stored`] has decoded.
    pub fn insert(&mut self, layer: LayerId, plane: Plane, at: (i32, i32), tile: Arc<[f64]>) {
        self.0.entry((layer, plane)).or_default().insert(at, tile);
    }

    /// The tiles of a plane as the port carries them.
    pub fn encoded(&self, depth: Depth, layer: LayerId, plane: Plane) -> HashMap<(i32, i32), Vec<u8>> {
        let tiles = self.0.get(&(layer, plane)).into_iter().flatten();
        tiles.map(|(at, samples)| (*at, encode(depth, samples.iter().copied()))).collect()
    }

    /// Drops the tiles of planes `graph` does not have.
    pub fn prune(&mut self, graph: &Graph) {
        self.0.retain(|&(layer, plane), _| graph.has_plane(layer, plane));
    }

    fn plane(&self, layer: LayerId, plane: Plane) -> Samples<'_> {
        Samples { tiles: self.0.get(&(layer, plane)), last: Cell::new(None) }
    }

    /// What a plane that is transformed shows at each pixel of the canvas, by the text on [`Sampling`].
    /// `pixel` is the plane's at a position of its own.
    fn resampled<const N: usize>(
        size: (u32, u32),
        offset: [i32; 2],
        transform: Transform,
        outside: [f64; N],
        pixel: impl Fn(i32, i32) -> [f64; N],
    ) -> Vec<[f64; N]> {
        let m = transform.inverse().expect("the graph is valid");
        let place = |x: u32, y: u32| {
            let (x, y) = (f64::from(x) + 0.5 - f64::from(offset[0]), f64::from(y) + 0.5 - f64::from(offset[1]));
            let [u, v, w] = m.map(|[a, b, c]| a * x + b * y + c);
            (u / w, v / w, w)
        };
        let (mut across, mut down) = (vec![], vec![]);
        let mut one = |x: u32, y: u32| {
            let (u, v, w) = place(x, y);
            if w <= 0.0 {
                return outside;
            }
            let (kernel, reach): (fn(f64) -> f64, f64) = match transform.sampling {
                Sampling::Nearest => return pixel((u + 1.0 / 1024.0).floor() as i32, (v + 1.0 / 1024.0).floor() as i32),
                Sampling::Linear => (|t| (1.0 - t.abs()).max(0.0), 1.0),
                Sampling::Cubic => (keys, 2.0),
            };
            // The quotient rule.
            let step = |k: usize, at: f64| (((m[k][0] - at * m[2][0]) / w).hypot((m[k][1] - at * m[2][1]) / w)).max(1.0);
            let (a, b) = (step(0, u), step(1, v));
            let near = |to: &mut Vec<(i32, f64)>, at: f64, by: f64| {
                let all = (at - reach * by).floor() as i32..=(at + reach * by).ceil() as i32;
                to.clear();
                to.extend(all.map(|p| (p, kernel((f64::from(p) + 0.5 - at) / by))).filter(|&(_, weight)| weight != 0.0));
            };
            near(&mut across, u, a);
            near(&mut down, v, b);
            let (mut sum, mut all) = ([0.0; N], 0.0);
            for &(py, wy) in &down {
                for &(px, wx) in &across {
                    let (p, weight) = (pixel(px, py), wx * wy);
                    sum = std::array::from_fn(|c| sum[c] + p[c] * weight);
                    all += weight;
                }
            }
            sum.map(|s| s / all)
        };
        (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y))).map(|(x, y)| one(x, y)).collect()
    }
}

/// One plane's samples by pixel. Remembers the tile it read last: pixels are asked for in runs, and
/// looking the tile up for each one took most of the suite's time.
struct Samples<'a> {
    tiles: Option<&'a Decoded>,
    last: Cell<Option<LastTile<'a>>>,
}

type LastTile<'a> = ((i32, i32), Option<&'a [f64]>);

impl Samples<'_> {
    /// `None` where no tile was written.
    fn at<const N: usize>(&self, px: i32, py: i32) -> Option<[f64; N]> {
        let edge = TILE as i32;
        let at = (px.div_euclid(edge), py.div_euclid(edge));
        let tile = match self.last.get() {
            Some((last, tile)) if last == at => tile,
            _ => {
                let tile = self.tiles.and_then(|t| t.get(&at)).map(|t| &t[..]);
                self.last.set(Some((at, tile)));
                tile
            }
        };
        let i = (py.rem_euclid(edge) * edge + px.rem_euclid(edge)) as usize * N;
        tile?[i..].first_chunk().copied()
    }
}

/// A plane's tile as the port carries it, as an engine has to take it.
pub fn stored(depth: Depth, plane: Plane, bytes: &[u8]) -> Arc<[f64]> {
    let mut samples = decode(depth, bytes);
    for (i, s) in samples.iter_mut().enumerate() {
        if !s.is_finite() {
            *s = 0.0;
        }
        if plane != Plane::Pixels || i % 4 == 3 {
            *s = s.clamp(0.0, 1.0);
        }
    }
    samples.into()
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
                    let mask = self.mask(layer, &below, &adjusted);
                    let under = below.clone();
                    self.each(&mut below, |i, x, y, b| {
                        let (cb, ab) = unpremultiply(b);
                        let (ca, aa) = unpremultiply(adjusted.px[i]);
                        let c = self.over_backdrop(layer.blend, cb, ab, ca);
                        let strength = mask[i] * f64::from(layer.opacity) * blend_if(layer, unpremultiply(under.px[i]), ca);
                        mix(b, premultiply((c, aa)), dissolved(layer, x, y, strength))
                    });
                }
                Content::Group { isolated: false } => {
                    let inside = self.siblings(Some(layer.id), below.clone());
                    let mask = self.mask(layer, &below, &inside);
                    self.each(&mut below, |i, _, _, b| mix(b, inside.px[i], mask[i] * f64::from(layer.opacity)));
                }
                Content::Pixels { .. } | Content::Fill(_) | Content::Group { isolated: true } => {
                    let mut own = self.own_pixels(layer);
                    for l in clipped.iter().filter(|l| l.visible) {
                        self.clip_onto(l, &mut own);
                    }
                    let mask = self.mask(layer, &below, &own);
                    self.each(&mut below, |i, x, y, b| {
                        let (cb, ab) = unpremultiply(b);
                        let (cs, a) = unpremultiply(own.px[i]);
                        let (mut a, mut strength) = (a * mask[i], f64::from(layer.opacity) * blend_if(layer, (cb, ab), cs));
                        if layer.blend == BlendMode::Dissolve {
                            (a, strength) = (dissolved(layer, x, y, a * strength), 1.0);
                        }
                        let c = self.over_backdrop(layer.blend, cb, ab, cs);
                        mix(b, self.combine(layer.composite, premultiply((c, a)), b), strength)
                    });
                }
            }
        }
        below
    }

    /// The W3C operators, on premultiplied pixels.
    fn combine(&self, composite: Composite, s: Premul, b: Premul) -> Premul {
        let (a, ab) = (s[3], b[3]);
        let (fa, fb) = match composite {
            Composite::Over => (1.0, 1.0 - a),
            Composite::Behind => (1.0 - ab, 1.0),
            Composite::Copy => (1.0, 0.0),
            Composite::In => (ab, 0.0),
            Composite::BelowIn => (0.0, a),
            Composite::Out => (1.0 - ab, 0.0),
            Composite::BelowOut => (0.0, 1.0 - a),
            Composite::Atop => (ab, 1.0 - a),
            Composite::BelowAtop => (1.0 - ab, a),
            Composite::Xor => (1.0 - ab, 1.0 - a),
            Composite::Lighter => (1.0, 1.0),
        };
        let mut out: Premul = std::array::from_fn(|k| s[k] * fa + b[k] * fb);
        if composite == Composite::Lighter {
            out[3] = out[3].min(1.0);
            if self.depth != Depth::F32 {
                out = out.map(|v| v.min(1.0));
            }
        }
        out
    }

    /// A clipped layer changes the colour of `base` and never its alpha.
    fn clip_onto(&self, layer: &Layer, base: &mut Image) {
        let own = match &layer.content {
            Content::Adjustment(op) => self.run(op, base),
            _ => self.own_pixels(layer),
        };
        let adjusts = matches!(layer.content, Content::Adjustment(_));
        let mask = self.mask(layer, base, &own);
        self.each(base, |i, x, y, b| {
            let (cb, ab) = unpremultiply(b);
            let (cs, alpha) = unpremultiply(own.px[i]);
            let strength = mask[i] * f64::from(layer.opacity) * blend_if(layer, (cb, 1.0), cs);
            let a = dissolved(layer, x, y, if adjusts { 1.0 } else { alpha } * strength);
            let mixed = self.blend(layer.blend, cb, cs);
            premultiply((std::array::from_fn(|k| cb[k] + (mixed[k] - cb[k]) * a), ab))
        });
    }

    /// The layer by itself, before its mask and opacity.
    fn own_pixels(&self, layer: &Layer) -> Image {
        let mut out = Image::transparent(self.size);
        match &layer.content {
            Content::Pixels { offset, transform, repeat } => {
                let samples = self.tiles.plane(layer.id, Plane::Pixels);
                let pixel = |x: i32, y: i32| {
                    let (x, y) = repeat.map_or((x, y), |[w, h]| (x.rem_euclid(w as i32), y.rem_euclid(h as i32)));
                    let [r, g, b, a] = samples.at(x, y).unwrap_or([0.0; 4]);
                    premultiply(([r, g, b], a))
                };
                match transform {
                    None => self.each(&mut out, |_, x, y, _| pixel(x as i32 - offset[0], y as i32 - offset[1])),
                    Some(t) => {
                        out.px = Tiles::resampled(self.size, *offset, *t, [0.0; 4], pixel);
                        self.each(&mut out, |_, _, _, p| {
                            let a = p[3].clamp(0.0, 1.0);
                            if a == 0.0 {
                                return [0.0; 4];
                            }
                            let [r, g, b] = [p[0], p[1], p[2]].map(|v| self.kept(v / a));
                            premultiply(([r, g, b], a))
                        });
                    }
                }
            }
            Content::Fill([r, g, b, a]) => {
                let c = [r, g, b].map(|v| f64::from(*v)).map(|v| if self.depth == Depth::F32 { v } else { v.clamp(0.0, 1.0) });
                out.px.fill(premultiply((c, f64::from(*a))));
            }
            Content::Group { .. } => out = self.siblings(Some(layer.id), out),
            Content::Adjustment(_) => unreachable!("an adjustment has no pixels of its own"),
        }
        out
    }

    /// The mask's value at every pixel: 1 if there is none.
    fn mask(&self, layer: &Layer, below: &Image, own: &Image) -> Vec<f64> {
        // As an opaque grey picture, which is what operations on it see.
        let mut mask = Image { size: self.size, px: vec![[1.0; 4]; below.px.len()] };
        for step in layer.mask.iter().filter(|m| m.enabled).flat_map(|m| &m.steps) {
            match step {
                MaskStep::Filter(op) => {
                    mask = self.run(op, &mask);
                    self.each(&mut mask, |_, _, _, m| [m[0].clamp(0.0, 1.0), m[0].clamp(0.0, 1.0), m[0].clamp(0.0, 1.0), 1.0]);
                }
                MaskStep::Shape(Shape { source, invert, combine }) => {
                    let shape = self.shape(layer.id, source, below, own);
                    self.each(&mut mask, |i, _, _, [m, ..]| {
                        let s = if *invert { 1.0 - shape[i] } else { shape[i] };
                        let m = match combine {
                            Combine::Intersect => m * s,
                            Combine::Add => m + s - m * s,
                            Combine::Subtract => m * (1.0 - s),
                            Combine::Exclude => m + s - 2.0 * m * s,
                        };
                        [m, m, m, 1.0]
                    });
                }
            }
        }
        mask.px.into_iter().map(|[m, ..]| m).collect()
    }

    fn shape(&self, layer: LayerId, source: &MaskSource, below: &Image, own: &Image) -> Vec<f64> {
        let of = |input: MaskInput| if input == MaskInput::Below { below } else { own };
        match *source {
            MaskSource::Painted(Painted { id, offset, transform, outside }) => {
                let (w, h) = self.size;
                let samples = self.tiles.plane(layer, Plane::Mask(id));
                let own = |x, y| samples.at(x, y).unwrap_or([f64::from(outside)]);
                if let Some(t) = transform {
                    let values = Tiles::resampled(self.size, offset, t, [f64::from(outside)], own);
                    return values.into_iter().map(|[v]| v.clamp(0.0, 1.0)).collect();
                }
                (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| own(x as i32 - offset[0], y as i32 - offset[1])[0]).collect()
            }
            MaskSource::Brightness { of: input, band } => {
                let value = |&p: &Premul| {
                    let (c, a) = unpremultiply(p);
                    a * in_band(band, lum(c))
                };
                of(input).px.iter().map(value).collect()
            }
            MaskSource::Hue { of: input, center, width, softness } => {
                let value = |&p: &Premul| {
                    let (c, a) = unpremultiply(p);
                    let c = c.map(|v| v.clamp(0.0, 1.0));
                    let away = (hue(c) - f64::from(center)).rem_euclid(1.0);
                    let past = away.min(1.0 - away) - f64::from(width) / 2.0;
                    let near = 1.0 - rise(past, 0.0, f64::from(softness), false);
                    a * near * (16.0 * sat(c)).min(1.0)
                };
                of(input).px.iter().map(value).collect()
            }
            MaskSource::Detail { of: input, radius, band } => {
                let mut grey = of(input).clone();
                self.each(&mut grey, |_, _, _, p| {
                    let (c, a) = unpremultiply(p);
                    [a * lum(c); 4]
                });
                let mean = self.box_blur(&grey, radius);
                grey.px.iter().zip(&mean.px).map(|(v, m)| in_band(band, (v[0] - m[0]).abs())).collect()
            }
        }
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
                premultiply((c.map(f).map(|v| self.kept(v)), a))
            })
        };
        match *op {
            Op::Invert => colours(&|c| 1.0 - c),
            Op::Levels { in_black, in_white, gamma, out_black, out_white } => {
                let [ib, iw, g, ob, ow] = [in_black, in_white, gamma, out_black, out_white].map(f64::from);
                colours(&|c| ob + ((c - ib) / (iw - ib)).clamp(0.0, 1.0).powf(1.0 / g) * (ow - ob));
            }
            Op::BoxBlur { radius } => out = self.box_blur(input, radius),
            Op::SlopeOffsetPower { slope, offset, power } => self.each(&mut out, |_, _, _, p| {
                let (c, a) = unpremultiply(p);
                let channel = |k: usize| {
                    let v = c[k] * f64::from(slope[k]) + f64::from(offset[k]);
                    self.kept(if power[k] == 1.0 { v } else { v.max(0.0).powf(power[k].into()) })
                };
                premultiply((std::array::from_fn(channel), a))
            }),
            Op::ClampAlpha { low, high } => self.each(&mut out, |_, _, _, p| {
                let (c, a) = unpremultiply(p);
                premultiply((c, a.clamp(low.into(), high.into())))
            }),
        }
        out
    }

    /// Whole-number documents hold nothing outside 0 to 1, in between steps either.
    fn kept(&self, v: f64) -> f64 {
        if self.depth == Depth::F32 { v } else { v.clamp(0.0, 1.0) }
    }

    fn box_blur(&self, input: &Image, radius: u32) -> Image {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let turned = transpose(&blur_rows(&input.px, w, radius as usize), w, h);
        Image { size: self.size, px: transpose(&blur_rows(&turned, h, radius as usize), h, w) }
    }

    /// Replaces each pixel with `f(index, x, y, pixel)`.
    fn each(&self, image: &mut Image, f: impl Fn(usize, u32, u32, Premul) -> Premul) {
        for (i, p) in image.px.iter_mut().enumerate() {
            let (x, y) = (i as u32 % self.size.0, i as u32 / self.size.0);
            *p = f(i, x, y, *p);
        }
    }
}

/// What `Dissolve` makes of a layer's strength at a pixel. Other modes leave it alone.
fn dissolved(layer: &Layer, x: u32, y: u32, strength: f64) -> f64 {
    match layer.blend {
        BlendMode::Dissolve => f64::from(u8::from(strength > f64::from(dissolve_threshold(layer.id, x, y)))),
        _ => strength,
    }
}

/// How far the ranges of `layer` let it show, over a pixel of colour and alpha `below`.
fn blend_if(layer: &Layer, (cb, ab): Straight, own: Rgb) -> f64 {
    let factor = |r: &abyss_hadal_port_raster::BlendRange| {
        let look = |c: Rgb| match r.channel {
            Channel::Brightness => lum(c),
            Channel::Red => c[0],
            Channel::Green => c[1],
            Channel::Blue => c[2],
        };
        match r.of {
            MaskInput::Own => in_band(r.band, look(own)),
            MaskInput::Below => 1.0 - ab * (1.0 - in_band(r.band, look(cb))),
        }
    };
    layer.blend_if.iter().map(factor).product()
}

fn in_band(band: Band, v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    let [rise0, rise1, fall0, fall1] = [band.rise[0], band.rise[1], band.fall[0], band.fall[1]].map(f64::from);
    rise(v, rise0, rise1, true) * (1.0 - rise(v, fall0, fall1, false))
}

/// From 0 at `from` to 1 at `to`. Where the two are one step, `v` on it counts as `on`.
fn rise(v: f64, from: f64, to: f64, on: bool) -> f64 {
    let tip = f64::from(TIP);
    if to - from <= tip {
        f64::from(u8::from(if on { v >= from - tip } else { v > to + tip }))
    } else {
        ((v - from) / (to - from)).clamp(0.0, 1.0)
    }
}

/// In turns; 0 for a grey.
fn hue(c: Rgb) -> f64 {
    let (_, hi) = min_max(c);
    let d = sat(c);
    let [r, g, b] = c;
    let sixth = match () {
        _ if d == 0.0 => 0.0,
        _ if hi == r => (g - b) / d,
        _ if hi == g => 2.0 + (b - r) / d,
        _ => 4.0 + (r - g) / d,
    };
    (sixth / 6.0).rem_euclid(1.0)
}

/// Keys' cubic convolution, a = -1/2.
fn keys(t: f64) -> f64 {
    let t = t.abs();
    match t {
        _ if t < 1.0 => 1.5 * t.powi(3) - 2.5 * t.powi(2) + 1.0,
        _ if t < 2.0 => -0.5 * t.powi(3) + 2.5 * t.powi(2) - 4.0 * t + 2.0,
        _ => 0.0,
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
        BlendMode::Normal | BlendMode::Dissolve => cs,
        BlendMode::Multiply => each(|b, s| b * s),
        BlendMode::Screen => each(screen),
        BlendMode::Overlay => each(|b, s| hard_light(s, b)),
        BlendMode::Darken => each(f64::min),
        BlendMode::Lighten => each(f64::max),
        BlendMode::ColorDodge => each(dodge),
        BlendMode::ColorBurn => each(burn),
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
        BlendMode::DarkerColor => {
            if lum(cs) < lum(cb) - f64::from(TIP) {
                cs
            } else {
                cb
            }
        }
        BlendMode::LighterColor => {
            if lum(cs) > lum(cb) + f64::from(TIP) {
                cs
            } else {
                cb
            }
        }
        BlendMode::VividLight => each(|b, s| if s <= 0.5 { burn(b, 2.0 * s) } else { dodge(b, 2.0 * s - 1.0) }),
        BlendMode::LinearLight => each(|b, s| (b + 2.0 * s - 1.0).clamp(0.0, 1.0)),
        BlendMode::PinLight => each(|b, s| if s <= 0.5 { b.min(2.0 * s) } else { b.max(2.0 * s - 1.0) }),
        BlendMode::HardMix => each(|b, s| f64::from(u8::from(b + s >= 1.0 - f64::from(TIP)))),
    }
}

fn dodge(b: f64, s: f64) -> f64 {
    match (b, s) {
        (0.0, _) => 0.0,
        (_, 1.0) => 1.0,
        _ => (b / (1.0 - s)).min(1.0),
    }
}

fn burn(b: f64, s: f64) -> f64 {
    match (b, s) {
        (1.0, _) => 1.0,
        (_, 0.0) => 0.0,
        _ => 1.0 - ((1.0 - b) / s).min(1.0),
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
        // lum(b) = 0.443, lum(s) = 0.4265.
        check(BlendMode::DarkerColor, s);
        check(BlendMode::LighterColor, b);
        // Dodge with 0.2, burn with 0.5, dodge with 0.8.
        check(BlendMode::VividLight, [0.25, 0.0, 1.0]);
        check(BlendMode::LinearLight, [0.4, 0.0, 1.0]);
        check(BlendMode::PinLight, [0.2, 0.5, 0.8]);
        check(BlendMode::HardMix, [0.0, 0.0, 1.0]);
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
    fn hard_mix_and_the_colour_picks_do_not_tip_on_rounding() {
        // 0.1 + 0.9 in U8 steps, a hair under 1.
        assert_eq!(blend(BlendMode::HardMix, [25.0 / 255.0 - 1e-7; 3], [230.0 / 255.0; 3]), [1.0; 3]);
        let (b, s) = ([0.5; 3], [0.5 - 1e-7; 3]);
        assert_eq!([blend(BlendMode::DarkerColor, b, s), blend(BlendMode::LighterColor, s, b)], [b, s]);
    }

    #[test]
    fn bands_have_soft_and_hard_ends() {
        let band = Band { rise: [0.2, 0.4], fall: [0.7, 0.7] };
        let got = [0.0, 0.2, 0.3, 0.4, 0.7, 0.71, 1.0].map(|v| in_band(band, v));
        for (g, w) in got.iter().zip([0.0, 0.0, 0.5, 1.0, 1.0, 0.0, 0.0]) {
            assert!((g - w).abs() < 1e-6, "{got:?}");
        }
        assert_eq!([-3.0, 0.0, 1.0, 9.0].map(|v| in_band(Band::ALL, v)), [1.0; 4]);
    }

    #[test]
    fn hues_go_round() {
        for (c, want) in [([1.0, 0.0, 0.0], 0.0), ([0.0, 1.0, 0.0], 1.0 / 3.0), ([0.2, 0.2, 0.7], 2.0 / 3.0), ([1.0, 0.0, 1.0], 5.0 / 6.0)]
        {
            assert!((hue(c) - want).abs() < 1e-9, "{c:?} has hue {}", hue(c));
        }
    }

    /// One pixel of each operator, by hand from the W3C table.
    #[test]
    fn composite_operators() {
        let graph = Graph::default();
        let c = Compositor { graph: &graph, tiles: &Tiles::default(), depth: Depth::U8, size: (1, 1) };
        // Red at alpha 0.5 onto blue at alpha 0.8, premultiplied.
        let (s, b) = ([0.5, 0.0, 0.0, 0.5], [0.0, 0.0, 0.8, 0.8]);
        for (composite, [r, blue, a]) in [
            (Composite::Over, [0.5, 0.4, 0.9]),
            (Composite::Behind, [0.1, 0.8, 0.9]),
            (Composite::Copy, [0.5, 0.0, 0.5]),
            (Composite::In, [0.4, 0.0, 0.4]),
            (Composite::BelowIn, [0.0, 0.4, 0.4]),
            (Composite::Out, [0.1, 0.0, 0.1]),
            (Composite::BelowOut, [0.0, 0.4, 0.4]),
            (Composite::Atop, [0.4, 0.4, 0.8]),
            (Composite::BelowAtop, [0.1, 0.4, 0.5]),
            (Composite::Xor, [0.1, 0.4, 0.5]),
            (Composite::Lighter, [0.5, 0.8, 1.0]),
        ] {
            let got = c.combine(composite, s, b);
            assert!(got.iter().zip([r, 0.0, blue, a]).all(|(g, w)| (g - w).abs() < 1e-9), "{composite:?}: {got:?}");
        }
    }

    /// A row of pixels under transforms, worked out by hand.
    #[test]
    fn resampling() {
        let row = [0.0, 1.0, 0.5, 0.25];
        let pixel = |x: i32, y: i32| [if y == 0 { usize::try_from(x).ok().and_then(|x| row.get(x)).copied().unwrap_or(0.0) } else { 0.0 }];
        let show = |width, [sx, x]: [f64; 2], last, sampling| {
            let transform = Transform { matrix: [[sx, 0.0, x], [0.0, 1.0, 0.0], last], sampling };
            Tiles::resampled((width, 1), [0, 0], transform, [0.0], pixel).into_iter().map(|[v]| v).collect::<Vec<_>>()
        };
        let flat = [0.0, 0.0, 1.0];
        let check = |got: Vec<f64>, want: &[f64]| {
            assert!(got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-9), "{got:?} is not {want:?}");
        };
        for sampling in Sampling::ALL {
            check(show(4, [1.0, 0.0], flat, sampling), &row);
            check(show(4, [-1.0, 4.0], flat, sampling), &[0.25, 0.5, 1.0, 0.0]);
        }
        check(show(4, [2.0, 0.0], flat, Sampling::Nearest), &[0.0, 0.0, 1.0, 1.0]);
        // Places 0.25, 0.75, 1.25 and 1.75.
        check(show(4, [2.0, 0.0], flat, Sampling::Linear), &[0.0, 0.25, 0.75, 0.875]);
        // Half a pixel along: (-1, 9, 9, -1) / 16.
        check(show(3, [1.0, 0.5], flat, Sampling::Cubic)[1..].to_vec(), &[(9.0 - 0.5) / 16.0, (9.0 + 4.5 - 0.25) / 16.0]);
        // Half the size: places 1 and 3, weights 1, 3, 3, 1 over 8.
        check(show(2, [0.5, 0.0], flat, Sampling::Linear), &[(3.0 + 0.5) / 8.0, (1.0 + 1.5 + 0.75) / 8.0]);
        // x / (1 - x / 4) has the horizon at 4, and shows nothing past it: x' = 1.5 is from 12 / 11.
        let seen = show(1, [1.0, 0.0], [-0.25, 0.0, 1.0], Sampling::Linear);
        check(seen, &[0.0]);
        let behind = show(3, [-1.0, 0.0], [-0.25, 0.0, 1.0], Sampling::Nearest);
        check(behind, &[0.0; 3]);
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

    /// The fake composites with the same code, so its suite would not notice a mistake here.
    #[test]
    fn samples_across_tiles() {
        let edge = TILE as i32;
        let value = |x: i32, y: i32| f64::from((x.rem_euclid(1000) * 7 + y.rem_euclid(1000) * 1001) % 65521);
        let tile = |(tx, ty): (i32, i32)| (0..edge * edge).map(move |i| value(tx * edge + i % edge, ty * edge + i / edge)).collect();
        let mut tiles = Tiles::default();
        for at in [(-1, -1), (0, -1), (-1, 0), (1, 0), (0, 1)] {
            tiles.insert(LayerId(1), Plane::Mask(0), at, tile(at));
        }
        let samples = tiles.plane(LayerId(1), Plane::Mask(0));
        // The other tiles were never written.
        let want = |x: i32, y: i32| {
            let written = !matches!((x.div_euclid(edge), y.div_euclid(edge)), (0, 0) | (1, 1) | (1, -1) | (-1, 1));
            written.then(|| [value(x, y)])
        };
        let near = [-edge, -edge + 1, -2, -1, 0, 1, edge - 2, edge - 1, edge, edge + 1];
        for a in near {
            for b in near {
                // Along a row and down a column, so that every edge is crossed both ways.
                assert_eq!(samples.at(b, a), want(b, a), "({b}, {a})");
                assert_eq!(samples.at(a, b), want(a, b), "({a}, {b})");
            }
        }
        assert_eq!(tiles.plane(LayerId(2), Plane::Mask(0)).at::<1>(0, 0), None);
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
