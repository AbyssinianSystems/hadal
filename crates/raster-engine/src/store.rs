// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tiles a document was given, and reading them where they lie on the canvas.

use crate::cache::{Cache, Key, Value};
use crate::formulas::unit;
use crate::kernels::{Kernels, Raw, Shares};
use crate::maths::{from_whole, to_whole};
use crate::place::{AROUND, BIAS, DIRECT, Job, Placed, SPACE, biased, repeat_at, shrink_job, shrunk};
use crate::region::Rect;
use crate::{Depth, PlaneId, TILE};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

const EDGE: i32 = TILE as i32;
/// Pixels worth reading at once for several uses, although some may go unused.
const MOST: usize = 1 << 20;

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

    pub fn tile(&self, at: (i32, i32)) -> Option<&[u8]> {
        self.tiles.get(&at).map(|tile| &tile[..])
    }

    #[cfg(test)]
    pub fn tiles(&self) -> impl Iterator<Item = ((i32, i32), &[u8])> {
        self.tiles.iter().map(|(at, tile)| (*at, &tile[..]))
    }

    /// The smallest canvas rectangle with every tile that is on it.
    pub fn extent(&self, size: (u32, u32)) -> Option<Rect> {
        if self.placed.only_moved() {
            return self.tiles.keys().filter_map(|&at| self.placed.shows(size, at, at)).reduce(|a, b| a.hull(b));
        }
        let (first, last) = self.bounds()?;
        self.placed.shows(size, first, last)
    }

    /// The first and the last column and row of tiles.
    fn bounds(&self) -> Option<((i32, i32), (i32, i32))> {
        let each = self.tiles.keys().map(|&at| (at, at));
        each.reduce(|(a, b), (c, d)| ((a.0.min(c.0), a.1.min(c.1)), (b.0.max(d.0), b.1.max(d.1))))
    }

    /// Where its tiles are, with its origin at [`BIAS`].
    fn painted(&self) -> Option<Rect> {
        let (first, last) = self.bounds()?;
        Some(biased(first).hull(biased(last)))
    }

    /// Its tiles that show in `rect` when its origin is at `origin`.
    fn tiles_in<'a>(&'a self, id: PlaneId, depth: Depth, [ox, oy]: [i32; 2], rect: Rect) -> impl Iterator<Item = Raw<'a>> {
        let span = |a: u32, b: u32, o: i32| (a as i32 - o).div_euclid(EDGE)..=(b as i32 - 1 - o).div_euclid(EDGE);
        let across = span(rect.x0, rect.x1, ox);
        let at = span(rect.y0, rect.y1, oy).flat_map(move |ty| across.clone().map(move |tx| (tx, ty)));
        at.filter_map(move |at| {
            let samples = self.tiles.get(&at)?;
            Some(Raw { depth, id, at, origin: (at.0 * EDGE + ox, at.1 * EDGE + oy), samples })
        })
    }
}

/// What positions count from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Canvas,
    /// The planes', whose origins are at [`BIAS`]. Their transforms do not count, but `repeat` does.
    Plane,
}

/// Reads planes at one level of one document.
pub struct Reader<'a, K: Kernels> {
    pub planes: &'a HashMap<PlaneId, Plane>,
    pub cache: &'a Cache<K>,
    pub depth: Depth,
    /// The canvas, or `place::SPACE`.
    pub size: (u32, u32),
    pub level: u8,
    pub space: Space,
    pub seen: &'a Seen<K>,
}

/// What a tile has read from the cache already. Its next strip then finds it without the lock that
/// all threads share.
pub type Seen<K> = RefCell<Vec<(Key, Value<K>)>>;

impl<K: Kernels> Reader<'_, K> {
    /// The canvas at this level.
    pub fn canvas(&self) -> Rect {
        Rect::new(0, 0, self.size.0.div_ceil(1 << self.level), self.size.1.div_ceil(1 << self.level))
    }

    /// The value for `key`, from `make` if no tile has made it yet.
    pub fn kept(&self, key: Key, make: impl FnOnce() -> Value<K>) -> Value<K> {
        let seen = self.seen.borrow().iter().find(|(k, _)| *k == key).map(|(_, value)| value.clone());
        seen.unwrap_or_else(|| {
            let value = self.cache.get(key, make);
            self.seen.borrow_mut().push((key, value.clone()));
            value
        })
    }

    /// Whether `plane` has to be resampled for this level, and is not a smaller copy of the one below.
    fn resamples(&self, plane: &Plane) -> bool {
        self.space == Space::Canvas && !plane.placed.only_moved() && self.level <= DIRECT
    }

    fn origin(&self, plane: &Plane) -> [i32; 2] {
        if self.space == Space::Plane { [BIAS; 2] } else { plane.placed.offset }
    }

    /// The layer's pixels in `rect`, premultiplied. `None` if nothing was painted there.
    pub fn pixels(&self, k: &K, layer: u64, rect: Rect) -> Option<K::Picture> {
        let id = PlaneId::Pixels(layer);
        let plane = self.planes.get(&id)?;
        if self.space == Space::Plane && plane.placed.repeat.is_some() {
            return self.repeated(k, plane, id, BIAS >> self.level, rect);
        }
        let mut out = None;
        // One tile often has all of it, and then nothing needs clearing first.
        let empty = |all: bool| if all { k.unwritten(rect) } else { k.filled(rect, [0.0; 4]) };
        if self.level > 0 || self.resamples(plane) {
            for at in rect.tiles() {
                if let Some(view) = self.view(k, id, at) {
                    // A view has all of its tile that is on the canvas, and `rect` is on it.
                    k.read(out.get_or_insert_with(|| empty(Rect::of_tile(at).and(rect) == rect)), &view);
                }
            }
        } else {
            for tile in plane.tiles_in(id, self.depth, self.origin(plane), rect) {
                k.decode(self.cache, out.get_or_insert_with(|| empty(tile.covers(rect))), tile);
            }
        }
        out
    }

    /// After how many pixels a plane that repeats does so in its copy at this level.
    fn period(&self, plane: &Plane) -> [u32; 2] {
        plane.placed.repeat.expect("a plane that repeats").map(|len| repeat_at(len, self.level))
    }

    /// A plane's first pixels side by side in all of `rect`, where the first one is at `origin` both
    /// ways.
    fn repeated(&self, k: &K, plane: &Plane, id: PlaneId, origin: i32, rect: Rect) -> Option<K::Picture> {
        // Few pixels are first doubled until they fill a tile, so that no more than a few pieces are
        // ever put together.
        let doubled = |len: u32| if len < TILE { len * TILE.div_ceil(len).next_power_of_two() } else { len };
        let whole = self.period(plane).map(doubled);
        // Worked out once for all pieces, unless it is much larger than they are.
        let all = Rect::new(0, 0, whole[0], whole[1]);
        let small = all.area() <= MOST;
        let once = if small { Some(self.piece(k, plane, id, whole, all)?) } else { None };
        let mut out = None;
        let cells = |a: u32, b: u32, len: u32| (a as i32 - origin).div_euclid(len as i32)..=(b as i32 - 1 - origin).div_euclid(len as i32);
        for (cx, cy) in cells(rect.y0, rect.y1, whole[1]).flat_map(|cy| cells(rect.x0, rect.x1, whole[0]).map(move |cx| (cx, cy))) {
            let start = (origin + cx * whole[0] as i32, origin + cy * whole[1] as i32);
            let within = |v: u32, start: i32, len: u32| (v as i32 - start).clamp(0, len as i32) as u32;
            let piece = Rect::new(
                within(rect.x0, start.0, whole[0]),
                within(rect.y0, start.1, whole[1]),
                within(rect.x1, start.0, whole[0]),
                within(rect.y1, start.1, whole[1]),
            );
            let part = if small { None } else { self.piece(k, plane, id, whole, piece) };
            if let Some(from) = once.as_ref().or(part.as_ref()) {
                k.copy(out.get_or_insert_with(|| k.filled(rect, [0.0; 4])), from, start);
            }
        }
        out
    }

    /// At least the pixels `piece` of the first `whole` ones, counted from the plane's origin.
    fn piece(&self, k: &K, plane: &Plane, id: PlaneId, whole: [u32; 2], piece: Rect) -> Option<K::Picture> {
        let period = self.period(plane);
        let mut rect = piece;
        if period[0] < whole[0] {
            (rect.x0, rect.x1) = (0, period[0]);
        }
        if period[1] < whole[1] {
            (rect.y0, rect.y1) = (0, period[1]);
        }
        let mut out = None;
        let empty = || k.filled(rect, [0.0; 4]);
        if self.level > 0 {
            for at in rect.tiles() {
                if let Some(view) = self.view(k, id, at) {
                    k.read(out.get_or_insert_with(empty), &view);
                }
            }
        } else {
            for tile in plane.tiles_in(id, self.depth, [0, 0], rect) {
                k.decode(self.cache, out.get_or_insert_with(empty), tile);
            }
        }
        let mut out = out?;
        let mut double = |rect: &mut Rect, by: (u32, u32)| {
            (rect.x1, rect.y1) = (rect.x1 + by.0, rect.y1 + by.1);
            let mut both = k.filled(*rect, [0.0; 4]);
            k.copy(&mut both, &out, (0, 0));
            k.copy(&mut both, &out, (by.0 as i32, by.1 as i32));
            out = both;
        };
        while period[0] < whole[0] && rect.x1 < whole[0] {
            let by = rect.x1;
            double(&mut rect, (by, 0));
        }
        while period[1] < whole[1] && rect.y1 < whole[1] {
            let by = rect.y1;
            double(&mut rect, (0, by));
        }
        Some(out)
    }

    /// One tile of the copy at this level of a plane that repeats, from the level below. Counted from the
    /// plane's origin.
    fn smaller_period(&self, k: &K, plane: &Plane, id: PlaneId, at: (u32, u32)) -> Option<K::View> {
        let [w, h] = self.period(plane);
        let rect = Rect::of_tile(at).and(Rect::new(0, 0, w, h));
        let larger = Reader { level: self.level - 1, ..*self };
        let before = larger.period(plane);
        if before == [2 * w, 2 * h] {
            let from = larger.repeated(k, plane, id, 0, Rect::new(rect.x0 * 2, rect.y0 * 2, rect.x1 * 2, rect.y1 * 2))?;
            return Some(k.shrink(&from, rect, Shares { across: 0.5, down: 0.5 }, self.depth));
        }
        let job = shrink_job(rect, [f64::from(before[0]) / f64::from(w), f64::from(before[1]) / f64::from(h)]);
        let from = larger.repeated(k, plane, id, AROUND, job.from)?;
        let mut out = k.filled(rect, [0.0; 4]);
        k.resample(&mut out, &from, &job, self.depth == Depth::F32);
        Some(k.keep(out, self.depth))
    }

    /// A painted shape's values in `rect`.
    pub fn mask(&self, k: &K, layer: u64, shape: u32, rect: Rect) -> K::Mask {
        let id = PlaneId::Mask(layer, shape);
        let Some(plane) = self.planes.get(&id) else { return k.filled_mask(rect, 0.0) };
        let mut out = k.filled_mask(rect, self.outside(plane));
        if self.level > 0 || self.resamples(plane) {
            for at in rect.tiles() {
                if let Some(view) = self.view(k, id, at) {
                    k.read_mask(&mut out, &view);
                }
            }
        } else {
            for tile in plane.tiles_in(id, self.depth, self.origin(plane), rect) {
                k.decode_mask(self.cache, &mut out, tile);
            }
        }
        out
    }

    /// What a shape has where nothing was painted: as a smaller copy has it, if this level is one, for
    /// a tile without one must not differ from its neighbour with one.
    fn outside(&self, plane: &Plane) -> f32 {
        let rounded = self.level > 0 && !self.resamples(plane) && self.depth != Depth::F32;
        if rounded { from_whole(to_whole(plane.placed.outside)) } else { plane.placed.outside }
    }

    /// A plane on tile `at` of this level: resampled, or from the level below. `None` if nothing is
    /// painted there.
    fn view(&self, k: &K, id: PlaneId, at: (u32, u32)) -> Option<Arc<K::View>> {
        let plane = self.planes.get(&id)?;
        let make = |k: &K| {
            let rect = Rect::of_tile(at).and(self.canvas());
            if self.resamples(plane) {
                return self.resampled(k, plane, id, rect).map(Arc::new);
            }
            if self.space == Space::Plane {
                if plane.placed.repeat.is_some() {
                    return self.smaller_period(k, plane, id, at).map(Arc::new);
                }
                // Without looking at every tile there could be under a very small copy.
                if rect.and(shrunk(plane.painted()?, self.level)).is_empty() {
                    return None;
                }
            }
            let larger = Reader { level: self.level - 1, ..*self };
            let from = Rect::new(rect.x0 * 2, rect.y0 * 2, rect.x1 * 2, rect.y1 * 2).and(larger.canvas());
            // The only way to see that a mask has nothing there.
            let tiles = larger.level == 0 && !larger.resamples(plane);
            if tiles && plane.tiles_in(id, self.depth, self.origin(plane), from).next().is_none() {
                return None;
            }
            let shares = Shares { across: self.share(rect.x1 - 1, self.size.0), down: self.share(rect.y1 - 1, self.size.1) };
            Some(Arc::new(match id {
                PlaneId::Pixels(layer) => k.shrink(&larger.pixels(k, layer, from)?, rect, shares, self.depth),
                PlaneId::Mask(layer, shape) => k.shrink_mask(&larger.mask(k, layer, shape, from), rect, shares, self.depth),
            }))
        };
        let key = match self.space {
            Space::Canvas => Key::View { plane: id, level: self.level, at },
            Space::Plane => Key::Copy { plane: id, level: self.level, at },
        };
        match self.kept(key, || Value::View(k.apart(make))) {
            Value::View(view) => view,
            _ => unreachable!("a view's key holds a view"),
        }
    }

    /// A plane that is more than moved, in part of one canvas tile.
    fn resampled(&self, k: &K, plane: &Plane, id: PlaneId, rect: Rect) -> Option<K::View> {
        let painted = if plane.placed.repeat.is_some() { Rect::new(0, 0, SPACE.0, SPACE.1) } else { plane.painted()? };
        let copy = |shrink: u8| Reader { level: shrink, space: Space::Plane, size: SPACE, ..*self };
        let reads = groups(plane.placed.jobs(self.level, rect), painted);
        match id {
            PlaneId::Pixels(layer) => {
                let mut out = None;
                for (shrink, from, jobs) in reads {
                    let Some(from) = copy(shrink).pixels(k, layer, from) else { continue };
                    let onto = out.get_or_insert_with(|| k.filled(rect, [0.0; 4]));
                    jobs.iter().for_each(|job| k.resample(onto, &from, job, self.depth == Depth::F32));
                }
                out.map(|picture| k.keep(picture, self.depth))
            }
            PlaneId::Mask(layer, shape) => {
                let mut out = None;
                for (shrink, from, jobs) in reads {
                    let from = copy(shrink).mask(k, layer, shape, from);
                    let onto = out.get_or_insert_with(|| k.filled_mask(rect, self.outside(plane)));
                    jobs.iter().for_each(|job| k.resample_mask(onto, &from, job, copy(shrink).outside(plane)));
                }
                out.map(|mask| k.keep_mask(mask))
            }
        }
    }

    /// Of the two pixels one level larger under pixel `i`, how much the second one counts: as many
    /// canvas pixels as it stands for, which are fewer at the far edges.
    fn share(&self, i: u32, size: u32) -> f32 {
        let covers = |j: u32| (((j + 1) << (self.level - 1)).min(size)).saturating_sub(j << (self.level - 1));
        let (first, second) = (covers(2 * i), covers(2 * i + 1));
        second as f32 / (first + second) as f32
    }
}

/// Jobs that read the same copy, with all they read of it: only what is `painted`, given at full size.
/// Neighbours read much the same pixels, so they share them unless that is far more than a tile.
fn groups(jobs: impl Iterator<Item = Job>, painted: Rect) -> Vec<(u8, Rect, Vec<Job>)> {
    let mut out: Vec<(u8, Rect, Vec<Job>)> = vec![];
    for job in jobs {
        let from = job.from.and(shrunk(painted, job.shrink));
        if from.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(shrink, all, _)| *shrink == job.shrink && all.hull(from).area() <= MOST) {
            Some((_, all, jobs)) => {
                *all = all.hull(from);
                jobs.push(job);
            }
            None => out.push((job.shrink, from, vec![job])),
        }
    }
    out
}
