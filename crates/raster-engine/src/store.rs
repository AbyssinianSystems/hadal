// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tiles a document was given, and reading them where they lie on the canvas.

use crate::cache::{Cache, Key, Value};
use crate::maths::{unit, whole};
use crate::model::Placed;
use crate::region::{Picture, Px, Rect, Region};
use crate::simd::{N, load_block, pixel, set_pixel, widest};
use crate::{Depth, PlaneId, TILE};
use std::collections::HashMap;
use std::sync::Arc;

const EDGE: i32 = TILE as i32;

pub struct Plane {
    pub placed: Placed,
    tiles: HashMap<(i32, i32), Box<[u8]>>,
}

impl Plane {
    pub fn new(placed: Placed) -> Plane {
        Plane { placed, tiles: HashMap::new() }
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// A tile without any alpha is the same as none, so it is not kept.
    pub fn write(&mut self, depth: Depth, id: PlaneId, at: (i32, i32), tile: Option<&[u8]>) {
        let Some(bytes) = tile else {
            self.tiles.remove(&at);
            return;
        };
        let pixels = matches!(id, PlaneId::Pixels(_));
        let mut tile: Box<[u8]> = bytes.into();
        if depth == Depth::F32 {
            for (i, sample) in tile.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let v = f32::from_ne_bytes(*sample);
                let v = if v.is_finite() { v } else { 0.0 };
                *sample = if pixels && i % 4 != 3 { v } else { unit(v) }.to_ne_bytes();
            }
        }
        let size = depth.sample_bytes();
        if pixels && tile.chunks_exact(4 * size).all(|px| px[3 * size..].iter().all(|b| *b == 0)) {
            self.tiles.remove(&at);
        } else {
            self.tiles.insert(at, tile);
        }
    }

    #[cfg(test)]
    pub fn tiles(&self) -> impl Iterator<Item = ((i32, i32), &[u8])> {
        self.tiles.iter().map(|(at, tile)| (*at, &tile[..]))
    }

    /// The smallest canvas rectangle with every tile that is on it.
    pub fn extent(&self, size: (u32, u32)) -> Option<Rect> {
        self.tiles.keys().filter_map(|&at| self.placed.tile_rect(size, at)).reduce(|a, b| a.hull(b))
    }

    /// Calls `f(run, samples)` for each stretch of a row in `rect` that lies on one tile, with the
    /// tile's samples from there on.
    fn runs(&self, rect: Rect, sample_bytes: usize, mut f: impl FnMut(Rect, &[u8])) {
        let [ox, oy] = self.placed.offset;
        let (x0, y0) = (rect.x0 as i32 - ox, rect.y0 as i32 - oy);
        let (x1, y1) = (rect.x1 as i32 - ox, rect.y1 as i32 - oy);
        for ty in y0.div_euclid(EDGE)..=(y1 - 1).div_euclid(EDGE) {
            for tx in x0.div_euclid(EDGE)..=(x1 - 1).div_euclid(EDGE) {
                let Some(tile) = self.tiles.get(&(tx, ty)) else { continue };
                let (left, right) = (x0.max(tx * EDGE), x1.min((tx + 1) * EDGE));
                for y in y0.max(ty * EDGE)..y1.min((ty + 1) * EDGE) {
                    let start = ((y - ty * EDGE) * EDGE + left - tx * EDGE) as usize * sample_bytes;
                    let len = (right - left) as usize * sample_bytes;
                    let row = (y + oy) as u32;
                    f(Rect::new((left + ox) as u32, row, (right + ox) as u32, row + 1), &tile[start..start + len]);
                }
            }
        }
    }

    fn any(&self, rect: Rect) -> bool {
        let [ox, oy] = self.placed.offset;
        let span = |a: u32, b: u32, o: i32| (a as i32 - o).div_euclid(EDGE)..=(b as i32 - 1 - o).div_euclid(EDGE);
        span(rect.y0, rect.y1, oy).any(|ty| span(rect.x0, rect.x1, ox).any(|tx| self.tiles.contains_key(&(tx, ty))))
    }
}

/// A plane shrunk to some level, on one canvas tile, channel by channel, premultiplied. `U8` and
/// `U16` documents keep theirs in 16 bits.
pub struct View {
    rect: Rect,
    channels: Vec<Samples>,
}

enum Samples {
    Whole(Vec<u16>),
    Float(Vec<f32>),
}

impl View {
    pub fn bytes(&self) -> usize {
        let bytes = |s: &Samples| match s {
            Samples::Whole(v) => size_of_val(&v[..]),
            Samples::Float(v) => size_of_val(&v[..]),
        };
        self.channels.iter().map(bytes).sum()
    }

    /// Copies one channel of the pixels both cover into `out`, which fills `rect`.
    fn copy_to(&self, channel: usize, rect: Rect, out: &mut [f32]) {
        let both = rect.and(self.rect);
        let span = |r: Rect, y: u32| {
            let start = (y - r.y0) as usize * r.width() + (both.x0 - r.x0) as usize;
            start..start + both.width()
        };
        for y in both.y0..both.y1 {
            let (to, from) = (&mut out[span(rect, y)], span(self.rect, y));
            match &self.channels[channel] {
                Samples::Whole(v) => to.iter_mut().zip(&v[from]).for_each(|(o, v)| *o = from_whole(*v)),
                Samples::Float(v) => to.copy_from_slice(&v[from]),
            }
        }
    }
}

const FULL: f32 = 65535.0;

#[inline(always)]
fn to_whole(v: f32) -> u16 {
    whole(unit(v) * FULL) as u16
}

#[inline(always)]
fn from_whole(v: u16) -> f32 {
    f32::from(v) * (1.0 / FULL)
}

/// Reads planes at one level of one document.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    pub planes: &'a HashMap<PlaneId, Plane>,
    pub cache: &'a Cache,
    pub depth: Depth,
    pub size: (u32, u32),
    pub level: u8,
}

impl Reader<'_> {
    /// The canvas at this level.
    pub fn canvas(&self) -> Rect {
        Rect::new(0, 0, self.size.0.div_ceil(1 << self.level), self.size.1.div_ceil(1 << self.level))
    }

    /// The layer's pixels in `rect`, premultiplied. `None` if nothing was painted there.
    pub fn pixels(&self, layer: u64, rect: Rect) -> Option<Picture> {
        let id = PlaneId::Pixels(layer);
        if self.level == 0 {
            let plane = self.planes.get(&id).filter(|p| p.any(rect))?;
            let mut out = Picture::filled(rect, [0.0; 4]);
            plane.runs(rect, 4 * self.depth.sample_bytes(), |run, samples| decode_pixels(self.depth, samples, out.row_mut(run, run.y0)));
            return Some(out);
        }
        let mut out = None;
        for at in rect.tiles() {
            let Some(view) = self.view(id, at) else { continue };
            let out = out.get_or_insert_with(|| Picture::filled(rect, [0.0; 4]));
            out.channels.iter_mut().enumerate().for_each(|(c, channel)| view.copy_to(c, rect, channel));
        }
        out
    }

    /// A painted shape's values in `rect`.
    pub fn mask(&self, layer: u64, shape: u32, rect: Rect) -> Region<f32> {
        let id = PlaneId::Mask(layer, shape);
        let plane = self.planes.get(&id);
        let outside = plane.map_or(0.0, |p| p.placed.outside);
        // As a smaller copy has it: a tile without one must not differ from its neighbour with one.
        let kept = self.level > 0 && self.depth != Depth::F32;
        let mut out = Region::filled(rect, if kept { from_whole(to_whole(outside)) } else { outside });
        if self.level == 0 {
            if let Some(plane) = plane {
                plane.runs(rect, self.depth.sample_bytes(), |run, samples| decode(self.depth, samples, out.row_mut(run, run.y0)));
            }
            return out;
        }
        for at in rect.tiles() {
            if let Some(view) = self.view(id, at) {
                view.copy_to(0, rect, &mut out.px);
            }
        }
        out
    }

    /// A plane on canvas tile `at` of this level, from the level below. `None` if nothing is painted
    /// there.
    fn view(&self, id: PlaneId, at: (u32, u32)) -> Option<Arc<View>> {
        let plane = self.planes.get(&id)?;
        let make = || {
            let rect = Rect::of_tile(at).and(self.canvas());
            let larger = Reader { level: self.level - 1, ..*self };
            let from = Rect::new(rect.x0 * 2, rect.y0 * 2, rect.x1 * 2, rect.y1 * 2).and(larger.canvas());
            if larger.level == 0 && !plane.any(from) {
                return Value::View(None);
            }
            let keep = |channel: &[f32]| {
                let small = self.shrink(rect, from, channel);
                if self.depth == Depth::F32 { Samples::Float(small) } else { Samples::Whole(small.into_iter().map(to_whole).collect()) }
            };
            let channels = match id {
                PlaneId::Pixels(layer) => larger.pixels(layer, from).map(|p| p.channels.iter().map(|c| keep(c)).collect()),
                PlaneId::Mask(layer, shape) => Some(vec![keep(&larger.mask(layer, shape, from).px)]),
            };
            Value::View(channels.map(|channels| Arc::new(View { rect, channels })))
        };
        match self.cache.get(Key::View { plane: id, level: self.level, at }, make) {
            Value::View(view) => view,
            Value::Below(_) => unreachable!("a view's key holds a view"),
        }
    }

    /// The mean of the two by two values of `from`, one level larger, under each pixel of `rect`. A
    /// value counts for as many canvas pixels as it stands for: fewer at the far edges.
    fn shrink(&self, rect: Rect, from: Rect, values: &[f32]) -> Vec<f32> {
        // Whether there is a second of a pair, and its share.
        let pair = |i: u32, size: u32| {
            let covers = |j: u32| (((j + 1) << (self.level - 1)).min(size)).saturating_sub(j << (self.level - 1));
            let (first, second) = (covers(2 * i), covers(2 * i + 1));
            (second > 0, second as f32 / (first + second) as f32)
        };
        let mut out = Vec::with_capacity(rect.area());
        for (row, y) in (rect.y0..rect.y1).enumerate() {
            let (two, down) = pair(y, self.size.1);
            let top = &values[2 * row * from.width()..][..from.width()];
            let bottom = if two { &values[(2 * row + 1) * from.width()..][..from.width()] } else { top };
            let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
            // All but the last column stand for as much as their neighbour.
            let (tops, bottoms) = (top.as_chunks::<2>().0, bottom.as_chunks::<2>().0);
            out.extend(tops.iter().zip(bottoms).map(|(t, b)| mix((t[0] + t[1]) * 0.5, (b[0] + b[1]) * 0.5, down)));
            let (two, across) = pair(rect.x1 - 1, self.size.0);
            let last = 2 * (rect.width() - 1);
            let end = |row: &[f32]| if two { mix(row[last], row[last + 1], across) } else { row[last] };
            let value = mix(end(top), end(bottom), down);
            out.truncate((row + 1) * rect.width() - 1);
            out.push(value);
        }
        out
    }
}

/// Straight samples to premultiplied pixels.
fn decode_pixels(depth: Depth, samples: &[u8], out: [&mut [f32]; 4]) {
    match depth {
        Depth::U8 => premultiplied(
            samples.as_chunks::<4>().0,
            out,
            #[inline(always)]
            |p| std::array::from_fn(|c| f32::from(p[c]) * (1.0 / 255.0)),
        ),
        Depth::U16 => premultiplied(
            samples.as_chunks::<8>().0,
            out,
            #[inline(always)]
            |p| std::array::from_fn(|c| f32::from(u16::from_ne_bytes([p[2 * c], p[2 * c + 1]])) * (1.0 / FULL)),
        ),
        Depth::F32 => premultiplied(
            samples.as_chunks::<16>().0,
            out,
            #[inline(always)]
            |p| std::array::from_fn(|c| f32::from_ne_bytes([p[4 * c], p[4 * c + 1], p[4 * c + 2], p[4 * c + 3]])),
        ),
    }
}

fn premultiplied<const B: usize>(from: &[[u8; B]], mut out: [&mut [f32]; 4], decode: impl Fn([u8; B]) -> Px) {
    widest(
        #[inline(always)]
        || {
            for (n, from) in from.chunks(N).enumerate() {
                let mut raw = [[0; B]; N];
                raw[..from.len()].copy_from_slice(from);
                let mut block = [[0.0; N]; 4];
                for (i, raw) in raw.iter().enumerate() {
                    let [r, g, b, a] = decode(*raw);
                    set_pixel(&mut block, i, [r * a, g * a, b * a, a]);
                }
                out.iter_mut().zip(&block).for_each(|(o, c)| o[n * N..][..from.len()].copy_from_slice(&c[..from.len()]));
            }
        },
    );
}

fn decode(depth: Depth, samples: &[u8], out: &mut [f32]) {
    match depth {
        Depth::U8 => out.iter_mut().zip(samples).for_each(|(o, v)| *o = f32::from(*v) * (1.0 / 255.0)),
        Depth::U16 => {
            out.iter_mut().zip(samples.as_chunks().0).for_each(|(o, v)| *o = f32::from(u16::from_ne_bytes(*v)) * (1.0 / FULL));
        }
        Depth::F32 => out.iter_mut().zip(samples.as_chunks().0).for_each(|(o, v)| *o = f32::from_ne_bytes(*v)),
    }
}

/// Premultiplied pixels to straight samples.
pub fn encode_pixels(depth: Depth, px: [&[f32]; 4], out: &mut [u8]) {
    match depth {
        Depth::U8 => straight(
            px,
            out.as_chunks_mut::<4>().0,
            #[inline(always)]
            |p| std::array::from_fn(|c| whole(unit(p[c]) * 255.0) as u8),
        ),
        Depth::U16 => straight(
            px,
            out.as_chunks_mut::<8>().0,
            #[inline(always)]
            |p| {
                let [r, g, b, a] = p.map(|v| (whole(unit(v) * FULL) as u16).to_ne_bytes());
                [r[0], r[1], g[0], g[1], b[0], b[1], a[0], a[1]]
            },
        ),
        Depth::F32 => straight(
            px,
            out.as_chunks_mut::<16>().0,
            #[inline(always)]
            |p| {
                let p = p.map(f32::to_ne_bytes);
                std::array::from_fn(|i| p[i / 4][i % 4])
            },
        ),
    }
}

fn straight<const B: usize>(px: [&[f32]; 4], out: &mut [[u8; B]], encode: impl Fn(Px) -> [u8; B]) {
    widest(
        #[inline(always)]
        || {
            for (n, out) in out.chunks_mut(N).enumerate() {
                let block = load_block(px, n * N..n * N + out.len());
                let mut raw = [[0; B]; N];
                for (i, raw) in raw.iter_mut().enumerate() {
                    let [r, g, b, a] = pixel(&block, i);
                    let by = if a > 0.0 { 1.0 / a } else { 0.0 };
                    *raw = encode([r * by, g * by, b * by, a]);
                }
                out.copy_from_slice(&raw[..out.len()]);
            }
        },
    );
}
