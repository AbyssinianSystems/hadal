// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A stroke while it is painted: which dabs touch which tiles, in which order.

use crate::cpu::Cpu;
use crate::image::{Image, Images};
use crate::kernels::{At, Kernels, Part, Reload, Sample, Stamp, Style, Tip};
use crate::path::{Dab, Placer, TooLong, wet};
use brush_model::{Join, Mode, Point, Setup};
use raster_engine::{Depth, Lost, TILE};
use std::collections::BTreeMap;

const EDGE: i64 = TILE as i64;

/// The most tiles one stroke may touch: a whole canvas of 2^27 pixels. Each takes 1 MiB and more while
/// the stroke is open.
pub const MAX_TILES: usize = 2048;

/// Tiles further than this from the plane's origin, each way, are not painted.
pub const MAX_TILE_POSITION: i32 = 1 << 15;

/// Stamps handed to the kernels together. Thousands of dabs can come at once, each on hundreds of tiles.
const STAMPS_AT_ONCE: usize = 1 << 14;

/// A wet brush looks at this many places each way under a dab.
const LOOKS: i32 = 16;

/// What to paint on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    /// The canvas. Nothing is painted past it.
    pub size: (u32, u32),
    /// Where the plane's first tile lies on it.
    pub offset: [i32; 2],
    pub depth: Depth,
    /// `Some` for a mask: its value where it has no tile. `None` for a layer's pixels.
    pub outside: Option<f32>,
}

#[derive(Clone)]
pub enum Device {
    /// On at most this many threads.
    Cpu { threads: usize },
    #[cfg(feature = "wgpu")]
    Gpu(std::sync::Arc<crate::gpu::Gpu>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The setup, a point or an image is not allowed.
    Invalid(String),
    /// More dabs than [`MAX_DABS`](crate::MAX_DABS) or more tiles than [`MAX_TILES`].
    TooLong,
    Lost(Lost),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Invalid(why) => f.write_str(why),
            Error::TooLong => f.write_str("the stroke is too long"),
            Error::Lost(lost) => lost.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<TooLong> for Error {
    fn from(_: TooLong) -> Error {
        Error::TooLong
    }
}

/// A tile that changed, by its position in the plane, and all its samples.
pub type Painted = (At, Vec<u8>);

/// After an error other than [`Error::Invalid`] it is of no more use, but for [`Stroke::before`].
pub struct Stroke {
    target: Target,
    setup: Setup,
    images: Images,
    style: Style,
    kernels: Box<dyn Kernels + Send + Sync>,
    placer: Placer,
    points: Vec<Point>,
    /// The tiles it touches, as they were. `None`: there was none.
    before: BTreeMap<At, Option<Box<[u8]>>>,
    max_tiles: usize,
}

impl Stroke {
    /// `images`: those [`Brush::images`](brush_model::Brush::images) names, in its order.
    pub fn new(device: &Device, target: Target, setup: &Setup, images: [Option<Image>; 3]) -> Result<Stroke, Error> {
        setup.validate().map_err(Error::Invalid)?;
        let mut setup = setup.clone();
        let b = &mut setup.brush;
        for (name, image) in b.images().into_iter().zip(&images) {
            match (name, image) {
                (Some(name), None) => return Err(Error::Invalid(format!("the brush's image `{name}` is missing"))),
                (None, Some(_)) => return Err(Error::Invalid("an image the brush does not use".into())),
                _ => {}
            }
        }
        if target.outside.is_some() {
            match b.mode {
                Mode::Behind => return Err(Error::Invalid("a mask has nothing behind it".into())),
                Mode::Erase => (b.mode, b.color, b.second_color) = (Mode::Paint, [0.0; 3], [0.0; 3]),
                Mode::Inside => return Err(Error::Invalid("a mask has no transparency to keep".into())),
                Mode::Paint => {}
            }
            b.pigment = false;
        }
        let tip = |image: &Option<Image>| if image.is_some() { Tip::Image } else { Tip::Round };
        let style = Style {
            depth: target.depth,
            mask: target.outside.is_some(),
            mode: b.mode,
            wet: wet(b),
            pigment: b.pigment,
            tip: tip(&images[0]),
            second: b.second_tip.as_ref().map(|s| (tip(&images[1]), s.join)),
            grain: b.grain.as_ref().map(|g| g.join),
        };
        let lanes = setup.symmetry.sectors as usize * 2;
        let mut images = Images::new(images);
        let px = std::mem::take(&mut images.px);
        let kernels: Box<dyn Kernels + Send + Sync> = match device {
            Device::Cpu { threads } => Box::new(Cpu::new(style, px, lanes, *threads)),
            #[cfg(feature = "wgpu")]
            Device::Gpu(gpu) => Box::new(crate::gpu::Canvas::new(gpu.clone(), style, px, lanes)),
        };
        let placer = Placer::new(&setup, None);
        Ok(Stroke { target, setup, images, style, kernels, placer, points: vec![], before: BTreeMap::new(), max_tiles: MAX_TILES })
    }

    /// Lets it touch fewer tiles than [`MAX_TILES`].
    pub fn set_max_tiles(&mut self, max: usize) {
        self.max_tiles = max.min(MAX_TILES);
    }

    /// How many threads it may use from now on, on a CPU.
    pub fn set_threads(&mut self, threads: usize) {
        self.kernels.set_threads(threads);
    }

    /// How many tiles it touches so far.
    pub fn tiles(&self) -> usize {
        self.before.len()
    }

    /// The memory it takes for each tile it touches, at most.
    pub fn bytes_per_tile(&self) -> usize {
        let pixels = (TILE * TILE) as usize;
        let channels = if self.style.mask { 1 } else { 4 };
        // As it was, twice; as it is now; and what is painted.
        pixels * (3 * channels * self.target.depth.sample_bytes() + 16)
    }

    /// Goes on through `points`. Returns the tiles that changed. `layer` gives a tile as it is without the
    /// stroke, and is asked once for each.
    pub fn add<'a>(&mut self, points: &[Point], layer: impl Fn(At) -> Option<&'a [u8]>) -> Result<Vec<Painted>, Error> {
        points.iter().try_for_each(Point::validate).map_err(Error::Invalid)?;
        let mut dabs = vec![];
        for p in points {
            self.placer.push(p, &mut dabs)?;
        }
        if self.setup.brush.taper_out > 0.0 {
            self.points.extend(points);
        }
        self.paint(&dabs, layer, false)
    }

    /// The end of the stroke: smoothing catches up, and a taper at the end shows.
    pub fn finish<'a>(&mut self, layer: impl Fn(At) -> Option<&'a [u8]>) -> Result<Vec<Painted>, Error> {
        let mut dabs = vec![];
        let again = self.setup.brush.taper_out > 0.0;
        if again {
            // Only now is it known where the taper starts.
            let length = Placer::measure(&self.setup, &self.points);
            self.placer = Placer::new(&self.setup, Some(length));
            self.kernels.restart();
            for p in &std::mem::take(&mut self.points) {
                self.placer.push(p, &mut dabs)?;
            }
        }
        self.placer.finish(&mut dabs)?;
        self.paint(&dabs, layer, again)
    }

    /// A tile the stroke touched, as it was before. `None`: there was none.
    pub fn tile_before(&self, at: At) -> Option<&[u8]> {
        self.before.get(&at)?.as_deref()
    }

    /// The tiles the stroke touched as they were, to go back to.
    pub fn before(self) -> impl Iterator<Item = (At, Option<Box<[u8]>>)> {
        self.before.into_iter()
    }

    fn paint<'a>(&mut self, dabs: &[Dab], layer: impl Fn(At) -> Option<&'a [u8]>, all: bool) -> Result<Vec<Painted>, Error> {
        const WHOLE: Part = Part { x0: 0, y0: 0, x1: TILE, y1: TILE };
        let mut changed: BTreeMap<At, Part> = BTreeMap::new();
        if all {
            changed.extend(self.before.keys().map(|at| (*at, WHOLE)));
        }
        let mut work: BTreeMap<At, Vec<Stamp>> = BTreeMap::new();
        let mut waiting = 0;
        for dab in dabs {
            // A dab of nothing changes nothing, and picks up nothing either.
            if dab.flow == 0.0 || dab.opacity == 0.0 {
                continue;
            }
            let stamps = self.stamps(dab);
            for (at, stamp) in &stamps {
                self.open(*at, &layer)?;
                changed.entry(*at).and_modify(|p| *p = p.hull(stamp.part())).or_insert(stamp.part());
            }
            if !self.style.wet {
                waiting += stamps.len();
                stamps.into_iter().for_each(|(at, stamp)| work.entry(at).or_default().push(stamp));
                if waiting >= STAMPS_AT_ONCE {
                    waiting = 0;
                    self.kernels.stamp(&std::mem::take(&mut work).into_iter().collect::<Vec<_>>(), 0);
                }
                continue;
            }
            // Each dab in the wet waits for the one before.
            let samples = self.samples(dab);
            for (at, _) in &samples {
                self.open(*at, &layer)?;
            }
            self.kernels.pick_up(dab.lane, &samples);
            let (keep, own) = (dab.keep as f32, dab.own as f32);
            self.kernels.reload(Reload { lane: dab.lane, keep, color: self.paint_of(dab), own });
            let stamps: Vec<_> = stamps.into_iter().map(|(at, stamp)| (at, vec![stamp])).collect();
            self.kernels.stamp(&stamps, dab.lane);
        }
        if !work.is_empty() {
            self.kernels.stamp(&work.into_iter().collect::<Vec<_>>(), 0);
        }
        let changed: Vec<(At, Part)> = changed.into_iter().collect();
        let tiles = self.kernels.finish(&changed).map_err(Error::Lost)?;
        Ok(changed.into_iter().map(|(at, _)| at).zip(tiles).collect())
    }

    fn open<'a>(&mut self, at: At, layer: impl Fn(At) -> Option<&'a [u8]>) -> Result<(), Error> {
        if self.before.contains_key(&at) {
            return Ok(());
        }
        if self.before.len() >= self.max_tiles {
            return Err(Error::TooLong);
        }
        let before: Option<Box<[u8]>> = layer(at).map(Into::into);
        self.kernels.open(at, before.clone().unwrap_or_else(|| self.blank()));
        self.before.insert(at, before);
        Ok(())
    }

    /// What a tile that is not there stands for.
    fn blank(&self) -> Box<[u8]> {
        let pixels = (TILE * TILE) as usize;
        let Some(v) = self.target.outside else { return vec![0; pixels * 4 * self.target.depth.sample_bytes()].into() };
        match self.target.depth {
            Depth::U8 => vec![(v * 255.0).round() as u8; pixels].into(),
            Depth::U16 => ((v * 65535.0).round() as u16).to_ne_bytes().repeat(pixels).into(),
            Depth::F32 => v.to_ne_bytes().repeat(pixels).into(),
        }
    }

    /// The dab's colour. A mask takes its brightness, as the W3C weighs it.
    fn paint_of(&self, dab: &Dab) -> [f32; 3] {
        let [r, g, b] = dab.color;
        if self.style.mask { [(0.3 * r + 0.59 * g + 0.11 * b).clamp(0.0, 1.0); 3] } else { dab.color }
    }

    /// The part of the canvas that can be painted, in the plane's own pixels: x0, y0, x1, y1.
    fn canvas(&self) -> [i64; 4] {
        let ([x, y], (w, h)) = (self.target.offset.map(i64::from), self.target.size);
        let most = i64::from(MAX_TILE_POSITION) * EDGE;
        [(-x).max(-most), (-y).max(-most), (i64::from(w) - x).min(most + EDGE), (i64::from(h) - y).min(most + EDGE)]
    }

    /// The tiles under a dab, with what each needs to know of it.
    fn stamps(&self, dab: &Dab) -> Vec<(At, Stamp)> {
        let [ox, oy] = self.target.offset.map(f64::from);
        let mut reach = reach(dab.at, &dab.shape, self.style.tip);
        if let Some((tip, Join::Lighten)) = self.style.second {
            let more = self::reach(dab.second_at, &dab.second_shape, tip);
            reach = [reach[0].min(more[0]), reach[1].min(more[1]), reach[2].max(more[2]), reach[3].max(more[3])];
        }
        let canvas = self.canvas();
        // Comparing first: a dab may be so far off that its place does not fit a whole number's range here.
        let x0 = ((reach[0] - ox).floor() as i64).max(canvas[0]);
        let y0 = ((reach[1] - oy).floor() as i64).max(canvas[1]);
        let x1 = ((reach[2] - ox).ceil() as i64).min(canvas[2]);
        let y1 = ((reach[3] - oy).ceil() as i64).min(canvas[3]);
        if x0 >= x1 || y0 >= y1 {
            return vec![];
        }
        let mut stamp = Stamp {
            to: inverse(&dab.shape),
            second_to: inverse(&dab.second_shape),
            color: self.paint_of(dab),
            hardness: dab.hardness as f32,
            flow: dab.flow as f32,
            opacity: dab.opacity as f32,
            grain: dab.grain as f32,
            second: dab.second as f32,
            ..Stamp::default()
        };
        for (n, shape) in [(0, &dab.shape), (1, &dab.second_shape)] {
            // The image's pixels for one of the canvas, along the tip's wider side.
            let (_, [w, h]) = self.images.level(n, 1.0);
            let wide = [shape[0].hypot(shape[2]), shape[1].hypot(shape[3])];
            let (level, _) = self.images.level(n, (w / (2.0 * wide[0])).min(h / (2.0 * wide[1])));
            stamp.levels[n] = [level.start, level.width, level.height, 0];
        }
        let tiles = |a: i64, b: i64| a.div_euclid(EDGE)..=(b - 1).div_euclid(EDGE);
        let at = tiles(y0, y1).flat_map(|ty| tiles(x0, x1).map(move |tx| (tx, ty)));
        at.map(|(tx, ty)| {
            let (px, py) = (tx * EDGE, ty * EDGE);
            // The middle of the tile's first pixel, on the canvas.
            let first = [px as f64 + ox + 0.5, py as f64 + oy + 0.5];
            let from = |at: [f64; 2]| [(at[0] - first[0]) as f32, (at[1] - first[1]) as f32];
            let part = [(x0 - px).max(0), (y0 - py).max(0), (x1 - px).min(EDGE), (y1 - py).min(EDGE)].map(|v| v as u32);
            let mut s = Stamp { at: from(dab.at), second_at: from(dab.second_at), part, ..stamp };
            if let Some(g) = &self.setup.brush.grain {
                let scale = f64::from(g.scale);
                let (level, full) = self.images.level(2, 1.0 / scale);
                s.levels[2] = [level.start, level.width, level.height, 0];
                let size = [f64::from(level.width), f64::from(level.height)];
                for i in 0..2 {
                    let place = if g.moves { full[i] / 2.0 + (first[i] - dab.at[i]) / scale } else { first[i] / scale };
                    let shrunk = size[i] / full[i];
                    s.grain_at[i] = ((place * shrunk).rem_euclid(size[i]) - 0.5) as f32;
                    s.grain_step[i] = (shrunk / scale) as f32;
                }
            }
            ((tx as i32, ty as i32), s)
        })
        .collect()
    }

    /// The pixels a wet brush looks at: a grid under the dab, counting less towards its edge.
    fn samples(&self, dab: &Dab) -> Vec<(At, Vec<Sample>)> {
        let ([ox, oy], canvas) = (self.target.offset.map(f64::from), self.canvas());
        let mut found: BTreeMap<At, Vec<Sample>> = BTreeMap::new();
        for i in 0..LOOKS * LOOKS {
            let place = |i: i32| (f64::from(i) + 0.5) / f64::from(LOOKS / 2) - 1.0;
            let (u, v) = (place(i % LOOKS), place(i / LOOKS));
            let weight = 1.0 - u * u - v * v;
            if weight <= 0.0 {
                continue;
            }
            let [a, b, c, d] = dab.shape;
            let x = (dab.at[0] + a * u + b * v - ox).floor() as i64;
            let y = (dab.at[1] + c * u + d * v - oy).floor() as i64;
            if x < canvas[0] || y < canvas[1] || x >= canvas[2] || y >= canvas[3] {
                continue;
            }
            let index = (y.rem_euclid(EDGE) * EDGE + x.rem_euclid(EDGE)) as u32;
            let at = (x.div_euclid(EDGE) as i32, y.div_euclid(EDGE) as i32);
            found.entry(at).or_default().push(Sample { index, weight: weight as f32 });
        }
        found.into_iter().collect()
    }
}

/// What a tip can touch on the canvas, soft edge included: x0, y0, x1, y1.
fn reach(at: [f64; 2], [a, b, c, d]: &[f64; 4], tip: Tip) -> [f64; 4] {
    let (x, y) = match tip {
        Tip::Round => (a.hypot(*b), c.hypot(*d)),
        Tip::Image => (a.abs() + b.abs(), c.abs() + d.abs()),
    };
    [at[0] - x - 1.0, at[1] - y - 1.0, at[0] + x + 1.0, at[1] + y + 1.0]
}

fn inverse([a, b, c, d]: &[f64; 4]) -> [f32; 4] {
    let by = 1.0 / (a * d - b * c);
    [d * by, -b * by, -c * by, a * by].map(|v| v as f32)
}
