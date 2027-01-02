// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which pixels of a canvas edits may change, and how much: a number from 0 to 1 for each.
//!
//! This always runs on the CPU, so a selection is the same whatever the document is composited on. It is the
//! one part of the crate that starts threads: as many as the caller allows.

use crate::{Combine, Depth, TILE};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

const EDGE: usize = TILE as usize;
const PIXELS: usize = EDGE * EDGE;

/// Lines in a row of pixels along which [`Area`]s are measured.
pub const LINES: usize = 16;

/// A closed shape on the canvas, in pixels. How much of a pixel it covers is the mean over [`LINES`] lines, at
/// (n + 0.5) / 16 of its height, of how much of the line is inside.
#[derive(Clone, Debug, PartialEq)]
pub enum Area {
    Rectangle {
        at: [f64; 2],
        size: [f64; 2],
    },
    /// The one that fits in this rectangle.
    Ellipse {
        at: [f64; 2],
        size: [f64; 2],
    },
    /// By its corners. The last one joins the first. Where it crosses itself, all it goes round is inside (the
    /// "nonzero" rule).
    Polygon(Vec<[f32; 2]>),
}

/// A change to a selection.
#[derive(Clone, Debug, PartialEq)]
pub enum Select {
    All,
    Nothing,
    /// `None`: in place of what was selected.
    Area(Area, Option<Combine>),
    Invert,
    /// Three box blurs one after the other, whose radii are as equal as whole numbers can be, larger ones
    /// first, and add up to this. Past the edge of the canvas its nearest pixel repeats.
    Feather(u32),
    /// The highest value among the pixels whose middle is less than this and a half away.
    Grow(u32),
    /// The lowest one. The edge of the canvas is not an edge of the selection.
    Shrink(u32),
}

#[derive(Clone, Debug, PartialEq)]
enum Tile {
    /// All of it is on the canvas, and selected.
    Full,
    Partly(Box<[u8]>),
}

/// How much of the pixels of a tile are selected.
#[derive(Clone, Debug, PartialEq)]
pub enum Cover {
    Nothing,
    All,
    Partly(Vec<f32>),
}

/// The selected pixels of a canvas. Samples have the document's depth.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    size: (u32, u32),
    depth: Depth,
    /// Nothing is selected in one that is not here, nor past the edge of the canvas.
    tiles: BTreeMap<(u32, u32), Tile>,
}

impl Selection {
    pub fn nothing(size: (u32, u32), depth: Depth) -> Selection {
        Selection { size, depth, tiles: BTreeMap::new() }
    }

    pub fn all(size: (u32, u32), depth: Depth) -> Selection {
        let mut out = Selection::nothing(size, depth);
        for at in out.grid() {
            if (at.0 + 1) * TILE <= size.0 && (at.1 + 1) * TILE <= size.1 {
                out.tiles.insert(at, Tile::Full);
            } else {
                out.put(at, vec![1.0; PIXELS]);
            }
        }
        out
    }

    /// Bytes of one tile: one sample per pixel.
    pub fn tile_bytes(depth: Depth) -> usize {
        PIXELS * depth.sample_bytes()
    }

    /// The memory its tiles take.
    pub fn bytes(&self) -> u64 {
        let partly = self.tiles.values().filter(|t| matches!(t, Tile::Partly(_))).count();
        (partly * Selection::tile_bytes(self.depth)) as u64
    }

    /// The tiles that are selected whole, and those that are in part.
    #[allow(clippy::type_complexity)]
    pub fn tiles(&self) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
        let (full, partly): (Vec<_>, Vec<_>) = self.tiles.iter().partition(|(_, t)| **t == Tile::Full);
        let at = |tiles: Vec<(&(u32, u32), &Tile)>| tiles.into_iter().map(|(at, _)| *at).collect();
        (at(full), at(partly))
    }

    /// Copies a tile into `out`, which is [`Selection::tile_bytes`] long. `false` if nothing is selected in it.
    pub fn read_tile(&self, at: (u32, u32), out: &mut [u8]) -> bool {
        match self.tiles.get(&at) {
            None => return false,
            Some(Tile::Partly(bytes)) => out.copy_from_slice(bytes),
            Some(Tile::Full) => encode(self.depth, &[1.0; PIXELS], out),
        }
        true
    }

    /// Replaces a tile. Samples that are no number count as 0, others are clamped to 0..=1. If the selection
    /// would take over `room` bytes more than it does, it stays as it is, and the error says how many.
    pub fn write_tile(&mut self, at: (u32, u32), tile: Option<&[u8]>, room: usize) -> Result<(), usize> {
        let new = tile.and_then(|bytes| self.kept(at, decode(self.depth, bytes)));
        let bytes = |t: Option<&Tile>| if matches!(t, Some(Tile::Partly(_))) { Selection::tile_bytes(self.depth) } else { 0 };
        let more = bytes(new.as_ref()).saturating_sub(bytes(self.tiles.get(&at)));
        if more > room {
            return Err(more);
        }
        match new {
            Some(tile) => drop(self.tiles.insert(at, tile)),
            None => drop(self.tiles.remove(&at)),
        }
        Ok(())
    }

    /// The selection after a change, made on up to `threads` threads.
    pub fn changed(&self, by: &Select, threads: usize) -> Selection {
        self.changed_with(by, threads, &|| {})
    }

    /// The same, and calls `going` every now and then, from any of the threads: after each tile, or for an
    /// [`Area`] each row of tiles.
    pub fn changed_with(&self, by: &Select, threads: usize, going: &(dyn Fn() + Sync)) -> Selection {
        let tiles = match by {
            Select::Nothing => return Selection::nothing(self.size, self.depth),
            Select::All => return Selection::all(self.size, self.depth),
            Select::Area(area, combine) => self.with(area, *combine, threads, going),
            Select::Invert => self.each(threads, going, |at| match self.tiles.get(&at) {
                None => self.kept(at, vec![1.0; PIXELS]),
                Some(Tile::Full) => None,
                Some(Tile::Partly(bytes)) => self.kept(at, decode(self.depth, bytes).into_iter().map(|v| 1.0 - v).collect()),
            }),
            Select::Feather(0) | Select::Grow(0) | Select::Shrink(0) => return self.clone(),
            Select::Feather(r) => {
                self.each(threads, going, |at| self.even(at, *r).unwrap_or_else(|| self.kept(at, self.feathered(at, *r))))
            }
            Select::Grow(r) => {
                let disc = disc(*r);
                self.each(threads, going, |at| self.even(at, *r).unwrap_or_else(|| self.kept(at, self.grown(at, &disc, |v| v))))
            }
            Select::Shrink(r) => {
                let disc = disc(*r);
                self.each(threads, going, |at| self.even(at, *r).unwrap_or_else(|| self.kept(at, self.grown(at, &disc, |v| 1.0 - v))))
            }
        };
        Selection { tiles, ..*self }
    }

    /// How much is selected of the 256 x 256 pixels from (x, y) on, which may be off the canvas.
    pub fn cover(&self, [x, y]: [i64; 2]) -> Cover {
        let edge = EDGE as i64;
        let (tx, ty) = (x.div_euclid(edge), y.div_euclid(edge));
        let (dx, dy) = (x.rem_euclid(edge) as usize, y.rem_euclid(edge) as usize);
        let tile = |i: i64, j: i64| self.tiles.get(&(u32::try_from(tx + i).ok()?, u32::try_from(ty + j).ok()?));
        let under: Vec<_> = (0..=i64::from(dy > 0)).flat_map(|j| (0..=i64::from(dx > 0)).map(move |i| (i, j))).collect();
        if under.iter().all(|(i, j)| tile(*i, *j).is_none()) {
            return Cover::Nothing;
        }
        if under.iter().all(|(i, j)| tile(*i, *j) == Some(&Tile::Full)) {
            return Cover::All;
        }
        let mut out = vec![0.0; PIXELS];
        for (i, j) in under {
            let Some(tile) = tile(i, j) else { continue };
            // Of the tile, and where that goes.
            let part = |n: i64, d: usize| if n == 0 { (d..EDGE, 0) } else { (0..d, EDGE - d) };
            let ((xs, to_x), (ys, to_y)) = (part(i, dx), part(j, dy));
            for (n, row) in ys.enumerate() {
                let to = &mut out[(to_y + n) * EDGE + to_x..][..xs.len()];
                match tile {
                    Tile::Full => to.fill(1.0),
                    Tile::Partly(bytes) => {
                        let size = self.depth.sample_bytes();
                        decode_into(self.depth, &bytes[(row * EDGE + xs.start) * size..][..xs.len() * size], to);
                    }
                }
            }
        }
        // What is selected may be in another part of the tiles under it.
        if out.iter().all(|v| *v == 0.0) { Cover::Nothing } else { Cover::Partly(out) }
    }

    fn grid(&self) -> Vec<(u32, u32)> {
        let (cols, rows) = (self.size.0.div_ceil(TILE), self.size.1.div_ceil(TILE));
        (0..rows).flat_map(|ty| (0..cols).map(move |tx| (tx, ty))).collect()
    }

    fn put(&mut self, at: (u32, u32), values: Vec<f32>) {
        match self.kept(at, values) {
            Some(tile) => drop(self.tiles.insert(at, tile)),
            None => drop(self.tiles.remove(&at)),
        }
    }

    /// A tile as it is stored: nothing past the edge of the canvas.
    fn kept(&self, (tx, ty): (u32, u32), mut values: Vec<f32>) -> Option<Tile> {
        let left = |size: u32, t: u32| (size.saturating_sub(t * TILE) as usize).min(EDGE);
        let (w, h) = (left(self.size.0, tx), left(self.size.1, ty));
        for (y, row) in values.as_chunks_mut::<EDGE>().0.iter_mut().enumerate() {
            row[if y < h { w } else { 0 }..].fill(0.0);
        }
        let mut bytes = vec![0; Selection::tile_bytes(self.depth)].into_boxed_slice();
        encode(self.depth, &values, &mut bytes);
        // By what is stored, so that a tile that is written back is the same.
        let is = |v: &[u8]| bytes.chunks_exact(v.len()).all(|b| b == v);
        let full = match self.depth {
            Depth::U8 => is(&[u8::MAX]),
            Depth::U16 => is(&u16::MAX.to_ne_bytes()),
            Depth::F32 => is(&1.0f32.to_ne_bytes()),
        };
        if full {
            return Some(Tile::Full);
        }
        bytes.iter().any(|b| *b != 0).then_some(Tile::Partly(bytes))
    }

    /// Makes every tile of the canvas.
    fn each(
        &self,
        threads: usize,
        going: &(dyn Fn() + Sync),
        make: impl Fn((u32, u32)) -> Option<Tile> + Sync,
    ) -> BTreeMap<(u32, u32), Tile> {
        let made = in_parallel(&self.grid(), threads, |at| {
            let tile = make(*at);
            going();
            tile.map(|tile| (*at, tile))
        });
        made.into_iter().flatten().collect()
    }

    /// The tile itself if all within `r` of it is selected, or none is.
    fn even(&self, (tx, ty): (u32, u32), r: u32) -> Option<Option<Tile>> {
        let more = r.div_ceil(TILE);
        let last = |size: u32| size.div_ceil(TILE) - 1;
        let around = |t: u32, size: u32| t.saturating_sub(more)..=(t + more).min(last(size));
        let mut tiles = around(ty, self.size.1).flat_map(|y| around(tx, self.size.0).map(move |x| self.tiles.get(&(x, y))));
        let first = self.tiles.get(&(tx, ty));
        let even = !matches!(first, Some(Tile::Partly(_))) && tiles.all(|t| t == first);
        even.then(|| first.cloned())
    }

    /// The tile grown by `r` on every side, as far as the canvas goes: x0, y0, x1, y1, and the values.
    fn around(&self, (tx, ty): (u32, u32), r: u32) -> ([usize; 4], Vec<f32>) {
        let from = |t: u32| (t * TILE).saturating_sub(r) as usize;
        let to = |t: u32, size: u32| ((t + 1) * TILE).saturating_add(r).min(size) as usize;
        let [x0, y0, x1, y1] = [from(tx), from(ty), to(tx, self.size.0), to(ty, self.size.1)];
        let width = x1 - x0;
        let mut out = vec![0.0; width * (y1 - y0)];
        let size = self.depth.sample_bytes();
        for ty in y0 / EDGE..y1.div_ceil(EDGE) {
            for tx in x0 / EDGE..x1.div_ceil(EDGE) {
                let Some(tile) = self.tiles.get(&(tx as u32, ty as u32)) else { continue };
                let (left, right) = (x0.max(tx * EDGE), x1.min((tx + 1) * EDGE));
                for y in y0.max(ty * EDGE)..y1.min((ty + 1) * EDGE) {
                    let to = &mut out[(y - y0) * width + left - x0..][..right - left];
                    match tile {
                        Tile::Full => to.fill(1.0),
                        Tile::Partly(bytes) => {
                            let from = ((y - ty * EDGE) * EDGE + left - tx * EDGE) * size;
                            decode_into(self.depth, &bytes[from..][..to.len() * size], to);
                        }
                    }
                }
            }
        }
        ([x0, y0, x1, y1], out)
    }

    fn feathered(&self, at: (u32, u32), r: u32) -> Vec<f32> {
        let ([x0, y0, x1, y1], mut values) = self.around(at, r);
        let (width, height) = (x1 - x0, y1 - y0);
        let radii = [r.div_ceil(3), (r + 1) / 3, r / 3].map(|r| r as usize);
        // A blur is wrong near a side that is not the canvas's, but no further in than all radii together.
        let mut line = vec![0.0; width];
        for row in values.chunks_exact_mut(width) {
            for r in radii {
                blur_line(row, &mut line, r);
            }
        }
        let mut other = vec![0.0; values.len()];
        for r in radii {
            blur_columns(&values, &mut other, width, height, r);
            std::mem::swap(&mut values, &mut other);
        }
        let mut out = vec![0.0; PIXELS];
        let (left, top) = (at.0 as usize * EDGE - x0, at.1 as usize * EDGE - y0);
        for (row, to) in values.chunks_exact(width).skip(top).zip(out.as_chunks_mut::<EDGE>().0) {
            let row = &row[left..][..(width - left).min(EDGE)];
            to[..row.len()].copy_from_slice(row);
        }
        out
    }

    /// The highest of `turn(value)` in a disc around each pixel, turned back.
    fn grown(&self, at: (u32, u32), disc: &[Vec<i64>], turn: impl Fn(f32) -> f32) -> Vec<f32> {
        let r = disc.len() - 1;
        let ([x0, y0, x1, _], mut values) = self.around(at, r as u32);
        values.iter_mut().for_each(|v| *v = turn(*v));
        let width = x1 - x0;
        let (left, top) = (at.0 as usize * EDGE, at.1 as i64 * EDGE as i64);
        let mut out = vec![0.0f32; PIXELS];
        // A row with room on both sides: pixel x of the tile is at r + x.
        let mut row = vec![0.0f32; EDGE + 2 * r];
        let mut most = vec![0.0f32; EDGE];
        for (y, from) in values.chunks_exact(width).enumerate() {
            if from.iter().all(|v| *v == 0.0) {
                continue;
            }
            row.fill(0.0);
            let start = r - (left - x0);
            row[start..start + width].copy_from_slice(from);
            most.copy_from_slice(&row[r..r + EDGE]);
            let y = (y0 + y) as i64 - top;
            for (wide, rows) in disc.iter().enumerate() {
                if wide > 0 {
                    let (before, after) = (&row[r - wide..][..EDGE], &row[r + wide..][..EDGE]);
                    for ((m, a), b) in most.iter_mut().zip(before).zip(after) {
                        *m = m.max(*a).max(*b);
                    }
                }
                for to in rows.iter().map(|dy| y + dy).filter(|to| (0..EDGE as i64).contains(to)) {
                    for (o, m) in out[to as usize * EDGE..][..EDGE].iter_mut().zip(&most) {
                        *o = o.max(*m);
                    }
                }
            }
        }
        out.iter_mut().for_each(|v| *v = turn(*v));
        out
    }

    /// The selection joined with a shape.
    fn with(&self, area: &Area, combine: Option<Combine>, threads: usize, going: &(dyn Fn() + Sync)) -> BTreeMap<(u32, u32), Tile> {
        let rows: Vec<u32> = (0..self.size.1.div_ceil(TILE)).collect();
        let made = in_parallel(&rows, threads, |ty| {
            let band = band(area, *ty, self.size);
            let width = self.size.0 as usize;
            let tiles = (0..self.size.0.div_ceil(TILE)).filter_map(|tx| {
                let at = (tx, *ty);
                let old = self.tiles.get(&at);
                let Some(band) = &band else {
                    let stays = matches!(combine, Some(Combine::Add | Combine::Subtract | Combine::Exclude));
                    return old.filter(|_| stays).map(|t| (at, t.clone()));
                };
                let mut shape = vec![0.0; PIXELS];
                let left = tx as usize * EDGE;
                for (row, to) in band.chunks_exact(width).zip(shape.as_chunks_mut::<EDGE>().0) {
                    let row = &row[left..width.min(left + EDGE)];
                    to[..row.len()].copy_from_slice(row);
                }
                if let Some(combine) = combine {
                    let had = match old {
                        None => vec![0.0; PIXELS],
                        Some(Tile::Full) => vec![1.0; PIXELS],
                        Some(Tile::Partly(bytes)) => decode(self.depth, bytes),
                    };
                    for (s, m) in shape.iter_mut().zip(had) {
                        *s = match combine {
                            Combine::Intersect => m * *s,
                            Combine::Add => m + *s - m * *s,
                            Combine::Subtract => m * (1.0 - *s),
                            Combine::Exclude => m + *s - 2.0 * m * *s,
                        };
                    }
                }
                self.kept(at, shape).map(|tile| (at, tile))
            });
            let tiles: Vec<_> = tiles.collect();
            going();
            tiles
        });
        made.into_iter().flatten().collect()
    }
}

/// Runs `f` on each item, on up to `threads` threads. The results are in order.
pub fn in_parallel<T: Sync, R: Send>(items: &[T], threads: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = threads.min(items.len());
    if threads <= 1 {
        return items.iter().map(f).collect();
    }
    let (next, done) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(items.len())));
    let run = || {
        let mut mine = vec![];
        while let Some((i, item)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, items.get(i)?))) {
            mine.push((i, f(item)));
        }
        done.lock().unwrap_or_else(|e| e.into_inner()).extend(mine);
    };
    std::thread::scope(|s| {
        (1..threads).for_each(|_| drop(s.spawn(run)));
        run();
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

/// For each half width of the rows of a disc, which rows have it, counted from its middle.
fn disc(r: u32) -> Vec<Vec<i64>> {
    let r = i64::from(r);
    let mut out = vec![vec![]; r as usize + 1];
    for dy in -r..=r {
        // (r + 1/2)^2 without the quarter, which no sum of two squares falls into.
        let wide = (0..=r).rev().find(|dx| dx * dx + dy * dy <= r * r + r).unwrap_or(0);
        out[wide as usize].push(dy);
    }
    out
}

/// The mean of the `2 r + 1` values around each. Past the ends the last one repeats.
fn blur_line(line: &mut [f32], from: &mut [f32], r: usize) {
    if r == 0 {
        return;
    }
    from.copy_from_slice(line);
    let last = from.len() - 1;
    let at = |i: i64| f64::from(from[i.clamp(0, last as i64) as usize]);
    let r = r as i64;
    let mut sum: f64 = (-r..=r).map(at).sum();
    let share = 1.0 / (2 * r + 1) as f64;
    for (i, to) in line.iter_mut().enumerate() {
        *to = (sum * share) as f32;
        sum += at(i as i64 + r + 1) - at(i as i64 - r);
    }
}

/// The same down each column.
fn blur_columns(from: &[f32], to: &mut [f32], width: usize, height: usize, r: usize) {
    let r = r as i64;
    let row = |y: i64| &from[y.clamp(0, height as i64 - 1) as usize * width..][..width];
    let mut sums = vec![0.0f64; width];
    for y in -r..=r {
        sums.iter_mut().zip(row(y)).for_each(|(s, v)| *s += f64::from(*v));
    }
    let share = 1.0 / (2 * r + 1) as f64;
    for (y, out) in to.chunks_exact_mut(width).enumerate() {
        let (new, old) = (row(y as i64 + r + 1), row(y as i64 - r));
        for (((o, s), new), old) in out.iter_mut().zip(&mut sums).zip(new).zip(old) {
            *o = (*s * share) as f32;
            *s += f64::from(*new) - f64::from(*old);
        }
    }
}

/// How much `area` covers of each pixel in row `ty` of tiles, as wide as the canvas. `None` if it does not reach it.
fn band(area: &Area, ty: u32, (width, height): (u32, u32)) -> Option<Vec<f32>> {
    let (top, bottom) = (ty * TILE, height.min((ty + 1) * TILE));
    let (above, below) = match area {
        Area::Rectangle { at, size } | Area::Ellipse { at, size } => (at[1], at[1] + size[1]),
        Area::Polygon(corners) => {
            let ys = corners.iter().map(|c| f64::from(c[1]));
            ys.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), y| (a.min(y), b.max(y)))
        }
    };
    if below <= f64::from(top) || above >= f64::from(bottom) {
        return None;
    }
    // The edges that are in these rows, by the first row they are in, and the last one.
    let mut edges: Vec<(i64, i64, [[f64; 2]; 2])> = vec![];
    if let Area::Polygon(corners) = area {
        let rows = i64::from(bottom - top);
        for (a, b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
            let (a, b) = (a.map(f64::from), b.map(f64::from));
            let row = |y: f64| (y - f64::from(top)).floor().clamp(-1.0, rows as f64) as i64;
            let (first, last) = (row(a[1].min(b[1])).max(0), row(a[1].max(b[1])));
            if first <= last && first < rows {
                edges.push((first, last, [a, b]));
            }
        }
        edges.sort_unstable_by_key(|(first, ..)| *first);
    }
    // Those the row of pixels meets.
    let (mut coming, mut here) = (edges.iter().peekable(), vec![]);
    let width = width as usize;
    let mut out = vec![0.0; width * (bottom - top) as usize];
    // What changes from each pixel to the next in how many lines cover it whole.
    let mut steps = vec![0i32; width + 1];
    let mut crossings: Vec<(f64, i32)> = vec![];
    for (i, row) in out.chunks_exact_mut(width).enumerate() {
        steps.fill(0);
        here.retain(|(last, _)| *last >= i as i64);
        while let Some((_, last, edge)) = coming.next_if(|(first, ..)| *first <= i as i64) {
            here.push((*last, edge));
        }
        for n in 0..LINES {
            let y = f64::from(top) + i as f64 + (n as f64 + 0.5) / LINES as f64;
            match area {
                Area::Rectangle { at, size } => {
                    if y >= at[1] && y < at[1] + size[1] {
                        span(row, &mut steps, at[0], at[0] + size[0]);
                    }
                }
                Area::Ellipse { at, size } => {
                    let half = size.map(|v| v / 2.0);
                    let v = (y - at[1] - half[1]) / half[1];
                    if v.abs() < 1.0 {
                        let (middle, wide) = (at[0] + half[0], half[0] * (1.0 - v * v).sqrt());
                        span(row, &mut steps, middle - wide, middle + wide);
                    }
                }
                Area::Polygon(_) => {
                    crossings.clear();
                    for (_, [a, b]) in &here {
                        if (a[1] <= y) != (b[1] <= y) {
                            let x = a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                            crossings.push((x, if a[1] <= y { 1 } else { -1 }));
                        }
                    }
                    crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                    let mut around = 0;
                    for pair in crossings.windows(2) {
                        around += pair[0].1;
                        if around != 0 {
                            span(row, &mut steps, pair[0].0, pair[1].0);
                        }
                    }
                }
            }
        }
        let mut whole = 0;
        for (v, step) in row.iter_mut().zip(&steps) {
            whole += step;
            let sum = (*v + whole as f32) / LINES as f32;
            // Parts that make a whole pixel together may miss it by a rounding.
            *v = if sum > 1.0 - 1e-6 { 1.0 } else { sum };
        }
    }
    Some(out)
}

/// Adds the part of a line from `a` to `b`: to `row` the pixels it covers in part, to `steps` the others.
fn span(row: &mut [f32], steps: &mut [i32], a: f64, b: f64) {
    let width = row.len() as f64;
    let (a, b) = (a.clamp(0.0, width), b.clamp(0.0, width));
    if a >= b {
        return;
    }
    let (first, last) = (a as usize, b as usize);
    if first == last {
        row[first] += (b - a) as f32;
        return;
    }
    row[first] += (first as f64 + 1.0 - a) as f32;
    if last < row.len() {
        row[last] += (b - last as f64) as f32;
    }
    steps[first + 1] += 1;
    steps[last] -= 1;
}

fn decode(depth: Depth, bytes: &[u8]) -> Vec<f32> {
    let mut out = vec![0.0; bytes.len() / depth.sample_bytes()];
    decode_into(depth, bytes, &mut out);
    out
}

fn decode_into(depth: Depth, bytes: &[u8], out: &mut [f32]) {
    match depth {
        Depth::U8 => out.iter_mut().zip(bytes).for_each(|(o, b)| *o = f32::from(*b) / 255.0),
        Depth::U16 => {
            out.iter_mut().zip(bytes.as_chunks::<2>().0).for_each(|(o, b)| *o = f32::from(u16::from_ne_bytes(*b)) / 65535.0);
        }
        Depth::F32 => out.iter_mut().zip(bytes.as_chunks::<4>().0).for_each(|(o, b)| *o = f32::from_ne_bytes(*b)),
    }
}

/// Values that are no number become 0, and others go into 0..=1.
fn encode(depth: Depth, values: &[f32], out: &mut [u8]) {
    // `as` takes what is no number to 0, and keeps to the range.
    match depth {
        Depth::U8 => out.iter_mut().zip(values).for_each(|(o, v)| *o = (v * 255.0 + 0.5) as u8),
        Depth::U16 => {
            out.as_chunks_mut::<2>().0.iter_mut().zip(values).for_each(|(o, v)| *o = ((v * 65535.0 + 0.5) as u16).to_ne_bytes());
        }
        Depth::F32 => out.as_chunks_mut::<4>().0.iter_mut().zip(values).for_each(|(o, v)| {
            let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
            *o = v.to_ne_bytes();
        }),
    }
}

/// How a colour goes on what is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Onto {
    Over,
    Behind,
    /// Its alpha stays.
    Inside,
    Erase,
}

/// The tile `before` of a layer, or of a mask if there is an `outside`, with a colour on it as far as `cover` goes.
/// A mask takes the colour's brightness, and erasing it paints 0; it is only painted `Over` or erased.
/// `None` if it stays as it is.
pub fn filled(
    depth: Depth,
    before: Option<&[u8]>,
    outside: Option<f32>,
    ([r, g, b], opacity): ([f32; 3], f32),
    onto: Onto,
    cover: &Cover,
) -> Option<Vec<u8>> {
    let cover = |i: usize| match cover {
        Cover::Nothing => 0.0,
        Cover::All => opacity,
        Cover::Partly(values) => opacity * values[i],
    };
    if (0..PIXELS).all(|i| cover(i) == 0.0) {
        return None;
    }
    let mut px = samples(depth, before, outside);
    if outside.is_some() {
        let grey = if onto == Onto::Erase { 0.0 } else { (0.3 * r + 0.59 * g + 0.11 * b).clamp(0.0, 1.0) };
        px.iter_mut().enumerate().for_each(|(i, v)| *v += (grey - *v) * cover(i));
    } else {
        for (i, px) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = cover(i);
            if a == 0.0 {
                continue;
            }
            let was = px[3];
            // How much of the colour and of what was there is left, and the alpha of both.
            let (new, old, alpha) = match onto {
                Onto::Over => (a, was * (1.0 - a), a + was * (1.0 - a)),
                Onto::Behind => (a * (1.0 - was), was, was + a * (1.0 - was)),
                Onto::Inside => (a * was, was * (1.0 - a), was),
                Onto::Erase => (0.0, was * (1.0 - a), was * (1.0 - a)),
            };
            if was == 0.0 && alpha == 0.0 {
                continue;
            }
            *px = joined([r, g, b], new, [px[0], px[1], px[2]], old, alpha);
        }
    }
    Some(stored(depth, &px, outside.is_some()))
}

/// Puts back what of the tile `painted` is not selected: `before` it was painted. What is not selected at all
/// keeps every bit, and so does what the paint did not change.
pub fn keep_unselected(depth: Depth, before: Option<&[u8]>, outside: Option<f32>, painted: &mut [u8], cover: &[f32]) {
    let mask = outside.is_some();
    let channels = if mask { 1 } else { 4 };
    let (bytes, across) = (channels * depth.sample_bytes(), channels * EDGE);
    // What a row was where there was no tile.
    let blank = stored(depth, &vec![outside.unwrap_or(0.0); across], mask);
    let (mut was, mut now, mut mixed) = (vec![0.0; across], vec![0.0; across], vec![0; EDGE * bytes]);
    for (y, (row, cover)) in painted.chunks_exact_mut(EDGE * bytes).zip(cover.as_chunks::<EDGE>().0).enumerate() {
        let old = before.map_or(&blank[..], |t| &t[y * EDGE * bytes..][..EDGE * bytes]);
        if row == old || cover.iter().all(|s| *s >= 1.0) {
            continue;
        }
        if cover.iter().all(|s| *s <= 0.0) {
            row.copy_from_slice(old);
            continue;
        }
        decode_into(depth, old, &mut was);
        decode_into(depth, row, &mut now);
        if mask {
            now.iter_mut().zip(&was).zip(cover).for_each(|((now, was), s)| *now = was + (*now - was) * s);
        } else {
            let px = now.as_chunks_mut::<4>().0.iter_mut().zip(was.as_chunks::<4>().0);
            for ((now, was), s) in px.zip(cover) {
                let (new, left) = (now[3] * s, was[3] * (1.0 - s));
                *now = joined([now[0], now[1], now[2]], new, [was[0], was[1], was[2]], left, new + left);
            }
        }
        put(depth, &now, mask, &mut mixed);
        for (x, s) in cover.iter().enumerate() {
            let at = x * bytes..(x + 1) * bytes;
            let (px, old) = (&mut row[at.clone()], &old[at.clone()]);
            if *s >= 1.0 || px == old {
                continue;
            }
            // Neither shows, but the colour is there.
            let clear = !mask && was[4 * x + 3] <= 0.0 && now[4 * x + 3] <= 0.0;
            px.copy_from_slice(if *s <= 0.0 || clear { old } else { &mixed[at] });
        }
    }
}

/// A straight pixel from two colours, of which `new` and `old` are left.
fn joined(a: [f32; 3], new: f32, b: [f32; 3], old: f32, alpha: f32) -> [f32; 4] {
    let sum = new + old;
    if sum <= 0.0 {
        return [0.0; 4];
    }
    let mix = |i: usize| (a[i] * new + b[i] * old) / sum;
    [mix(0), mix(1), mix(2), alpha]
}

fn samples(depth: Depth, tile: Option<&[u8]>, outside: Option<f32>) -> Vec<f32> {
    match (tile, outside) {
        (Some(tile), _) => decode(depth, tile),
        (None, Some(v)) => vec![v; PIXELS],
        (None, None) => vec![0.0; 4 * PIXELS],
    }
}

fn stored(depth: Depth, px: &[f32], mask: bool) -> Vec<u8> {
    let mut out = vec![0; px.len() * depth.sample_bytes()];
    put(depth, px, mask, &mut out);
    out
}

/// Colours of an `F32` document may be outside 0 to 1.
fn put(depth: Depth, px: &[f32], mask: bool, out: &mut [u8]) {
    if depth == Depth::F32 && !mask {
        out.as_chunks_mut::<4>().0.iter_mut().zip(px).for_each(|(o, v)| *o = v.to_ne_bytes());
    } else {
        encode(depth, px, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (600, 300);

    fn nothing() -> Selection {
        Selection::nothing(SIZE, Depth::U8)
    }

    fn rect(at: [f64; 2], size: [f64; 2]) -> Area {
        Area::Rectangle { at, size }
    }

    fn only(area: Area) -> Selection {
        nothing().changed(&Select::Area(area, None), 2)
    }

    fn value(s: &Selection, x: u32, y: u32) -> f32 {
        match s.cover([i64::from(x), i64::from(y)]) {
            Cover::Nothing => 0.0,
            Cover::All => 1.0,
            Cover::Partly(v) => v[0],
        }
    }

    fn sum(s: &Selection) -> f64 {
        let of = |at: (u32, u32)| match s.cover([i64::from(at.0 * TILE), i64::from(at.1 * TILE)]) {
            Cover::Nothing => 0.0,
            Cover::All => PIXELS as f64,
            Cover::Partly(v) => v.into_iter().map(f64::from).sum(),
        };
        s.grid().into_iter().map(of).sum()
    }

    #[test]
    fn shapes_cover_their_area() {
        let s = only(rect([10.0, 20.5], [300.25, 30.0]));
        // Half a pixel is 128 of 255, for each of 600.
        assert!((sum(&s) - 300.25 * 30.0).abs() < 2.0, "{}", sum(&s));
        assert_eq!([value(&s, 9, 30), value(&s, 10, 30), value(&s, 309, 30), value(&s, 311, 30)], [0.0, 1.0, 1.0, 0.0]);
        assert!((value(&s, 310, 30) - 0.25).abs() < 0.01 && (value(&s, 50, 20) - 0.5).abs() < 0.01);

        let s = only(Area::Ellipse { at: [100.0, 50.0], size: [400.0, 200.0] });
        let want = std::f64::consts::PI * 200.0 * 100.0;
        assert!((sum(&s) / want - 1.0).abs() < 1e-3, "{} of {want}", sum(&s));

        let triangle = vec![[10.0, 10.0], [410.0, 10.0], [10.0, 210.0]];
        assert!((sum(&only(Area::Polygon(triangle))) / 40000.0 - 1.0).abs() < 1e-3);
        // Twice round the same square, and past the canvas.
        let square = [[-50.0, -50.0], [100.0, -50.0], [100.0, 100.0], [-50.0, 100.0]];
        let s = only(Area::Polygon([square, square].concat()));
        assert_eq!((sum(&s), value(&s, 99, 99), value(&s, 100, 99)), (10000.0, 1.0, 0.0));
    }

    #[test]
    fn shapes_are_joined() {
        let s = only(rect([0.0, 0.0], [300.0, 100.0]));
        let with = |c| s.changed(&Select::Area(rect([200.0, 0.0], [300.0, 100.0]), Some(c)), 1);
        assert_eq!(sum(&with(Combine::Add)), 50000.0);
        assert_eq!(sum(&with(Combine::Subtract)), 20000.0);
        assert_eq!(sum(&with(Combine::Intersect)), 10000.0);
        let far = |c| s.changed(&Select::Area(rect([0.0, 280.0], [10.0, 10.0]), Some(c)), 1);
        assert_eq!([sum(&far(Combine::Add)), sum(&far(Combine::Subtract)), sum(&far(Combine::Intersect))], [30100.0, 30000.0, 0.0]);
    }

    #[test]
    fn inverting_twice_changes_nothing_and_stops_at_the_canvas() {
        let all = nothing().changed(&Select::Invert, 2);
        assert_eq!(all, Selection::all(SIZE, Depth::U8));
        assert_eq!(sum(&all), 180000.0);
        assert_eq!(all.tiles().0, [(0, 0), (1, 0)], "the others reach past the canvas");
        let s = only(rect([10.5, 10.0], [100.0, 90.0]));
        assert_eq!(s.changed(&Select::Invert, 1).changed(&Select::Invert, 3), s);
    }

    #[test]
    fn growing_and_shrinking_move_the_edge() {
        let s = only(rect([200.0, 100.0], [100.0, 50.0]));
        for r in [1, 7, 60] {
            let grown = s.changed(&Select::Grow(r), 2);
            let r = f64::from(r);
            let want = 5000.0 + 300.0 * r + std::f64::consts::PI * r * r;
            assert!((sum(&grown) - want).abs() < 4.0 * r + 4.0, "{r}: {} instead of {want}", sum(&grown));
            assert_eq!(value(&grown, 199 - r as u32, 120), 0.0);
            assert_eq!(value(&grown, 200 - r as u32, 120), 1.0);
        }
        assert_eq!(sum(&s.changed(&Select::Shrink(10), 2)), 80.0 * 30.0);
        assert_eq!(sum(&s.changed(&Select::Shrink(26), 2)), 0.0);
        let all = Selection::all(SIZE, Depth::U8);
        assert_eq!(all.changed(&Select::Shrink(30), 2), all, "the canvas has no edge to shrink from");
        let corner = only(rect([0.0, 0.0], [100.0, 100.0])).changed(&Select::Shrink(10), 1);
        assert_eq!((sum(&corner), value(&corner, 0, 0)), (8100.0, 1.0));
    }

    #[test]
    fn a_feather_fades_over_its_radius() {
        let s = only(rect([0.0, 0.0], [300.0, 300.0]));
        for r in [1, 10, 200] {
            let soft = s.changed(&Select::Feather(r), 2);
            let at = |x: u32| value(&soft, x, 150);
            assert_eq!((at(299 - r), at(300 + r)), (1.0, 0.0), "{r}");
            assert!(at(300 - r) < 1.0 || r > 9, "{r}");
            assert!((at(299) + at(300) - 1.0).abs() < 0.01, "{r}: half way at the edge");
            assert!((299 - r..300 + r).all(|x| at(x) >= at(x + 1)), "{r}");
            assert_eq!(value(&soft, 0, 0), 1.0, "not at the edge of the canvas");
        }
    }

    #[test]
    fn a_tile_that_is_moved_reads_from_four() {
        let s = only(rect([250.0, 250.0], [20.0, 20.0]));
        let Cover::Partly(v) = s.cover([-6 + 250, 240]) else { panic!() };
        assert_eq!(v.iter().filter(|v| **v == 1.0).count(), 400);
        assert_eq!((v[10 * EDGE + 6], v[9 * EDGE + 6], v[10 * EDGE + 5]), (1.0, 0.0, 0.0));
        assert_eq!(s.cover([-256, 0]), Cover::Nothing);
        assert_eq!(Selection::all(SIZE, Depth::U8).cover([3, 0]), Cover::All);
    }

    #[test]
    fn tiles_come_back_as_they_were_written() {
        for depth in [Depth::U8, Depth::U16, Depth::F32] {
            let s = Selection::all(SIZE, depth).changed(&Select::Area(rect([9.3, 9.0], [500.0, 200.0]), None), 2);
            let s = s.changed(&Select::Feather(9), 2);
            let mut copy = Selection::nothing(SIZE, depth);
            let (full, partly) = s.tiles();
            assert!(!partly.is_empty());
            for at in full.into_iter().chain(partly) {
                let mut tile = vec![0; Selection::tile_bytes(depth)];
                assert!(s.read_tile(at, &mut tile));
                copy.write_tile(at, Some(&tile), tile.len()).unwrap();
            }
            assert_eq!(copy, s);
        }
    }

    #[test]
    fn a_fill_mixes_by_how_much_is_selected() {
        let red = ([1.0, 0.0, 0.0], 1.0);
        let mut cover = vec![0.0; PIXELS];
        cover[..3].copy_from_slice(&[1.0, 0.5, 0.0]);
        let cover = Cover::Partly(cover);
        let px = |t: &[u8], i: usize| [t[4 * i], t[4 * i + 1], t[4 * i + 2], t[4 * i + 3]];
        let blue = [0, 0, 255, 255].repeat(PIXELS);
        let on = |before, onto| filled(Depth::U8, before, None, red, onto, &cover).unwrap();
        let t = on(Some(&blue[..]), Onto::Over);
        assert_eq!([px(&t, 0), px(&t, 1), px(&t, 2)], [[255, 0, 0, 255], [128, 0, 128, 255], [0, 0, 255, 255]]);
        let t = on(None, Onto::Over);
        assert_eq!([px(&t, 0), px(&t, 1), px(&t, 2)], [[255, 0, 0, 255], [255, 0, 0, 128], [0; 4]]);
        assert_eq!(on(None, Onto::Inside), vec![0; 4 * PIXELS]);
        assert_eq!(on(Some(&blue), Onto::Behind), blue);
        assert_eq!(px(&on(Some(&blue), Onto::Erase), 1), [0, 0, 255, 128]);
        assert_eq!(filled(Depth::U8, None, None, red, Onto::Over, &Cover::Nothing), None);
        let mask = filled(Depth::U8, None, Some(1.0), ([0.0; 3], 1.0), Onto::Over, &cover).unwrap();
        assert_eq!(mask[..3], [0, 128, 255]);

        let mut painted = [255, 0, 0, 255].repeat(PIXELS);
        let Cover::Partly(cover) = cover else { unreachable!() };
        keep_unselected(Depth::U8, Some(&blue), None, &mut painted, &cover);
        assert_eq!([px(&painted, 0), px(&painted, 1), px(&painted, 2)], [[255, 0, 0, 255], [128, 0, 128, 255], [0, 0, 255, 255]]);
    }
    #[test]
    fn what_is_not_selected_keeps_every_bit() {
        let mut cover = vec![0.0; PIXELS];
        cover[..PIXELS / 4].fill(0.5);
        for depth in [Depth::U8, Depth::U16, Depth::F32] {
            // Every fourth pixel has a colour that does not show.
            let px = |i: usize| [0.1 + i as f32 / 7e4, 0.3, 0.77, if i.is_multiple_of(4) { 0.0 } else { 0.3 + i as f32 / 1e5 }];
            let before = stored(depth, &(0..PIXELS).flat_map(px).collect::<Vec<_>>(), false);
            let clear = stored(depth, &[0.0; 4 * PIXELS], false);
            let red = stored(depth, &[1.0, 0.0, 0.0, 1.0].repeat(PIXELS), false);
            let size = 4 * depth.sample_bytes();
            let mut painted = red.clone();
            keep_unselected(depth, Some(&before), None, &mut painted, &cover);
            assert!(painted[size * PIXELS / 4..] == before[size * PIXELS / 4..], "{depth:?}");
            assert!(painted[..size] != before[..size] && painted[..size] != red[..size], "{depth:?}");
            let mut erased = clear.clone();
            keep_unselected(depth, Some(&before), None, &mut erased, &cover);
            assert!(erased[..size] == before[..size], "{depth:?}: erasing what does not show");
            let mut same = before.clone();
            keep_unselected(depth, Some(&before), None, &mut same, &[0.5; PIXELS]);
            assert!(same == before, "{depth:?}: no paint");
            let mask = stored(depth, &[0.25; PIXELS], true);
            let mut painted = stored(depth, &[1.0; PIXELS], true);
            keep_unselected(depth, None, Some(0.25), &mut painted, &cover);
            assert!(painted[size / 4 * PIXELS / 4..] == mask[size / 4 * PIXELS / 4..], "{depth:?}: a mask");
        }
    }

    #[test]
    fn a_tile_is_refused_only_if_it_needs_more_room() {
        let size = Selection::tile_bytes(Depth::U8);
        let mut s = nothing();
        assert_eq!(s.write_tile((0, 0), Some(&vec![9; size]), size - 1), Err(size));
        assert_eq!(s, nothing());
        s.write_tile((0, 0), Some(&vec![255; size]), 0).unwrap();
        s.write_tile((0, 0), Some(&vec![9; size]), size).unwrap();
        s.write_tile((0, 0), Some(&vec![8; size]), 0).unwrap();
        s.write_tile((0, 0), None, 0).unwrap();
        assert_eq!(s, nothing());
    }

    #[test]
    fn long_changes_say_that_they_go_on() {
        let s = only(rect([200.0, 100.0], [100.0, 50.0]));
        for (by, want) in [(Select::Grow(300), 6), (Select::Area(rect([1.0, 1.0], [9.0, 9.0]), None), 2)] {
            let count = AtomicUsize::new(0);
            s.changed_with(&by, 2, &|| {
                count.fetch_add(1, Ordering::Relaxed);
            });
            assert_eq!(count.into_inner(), want, "{by:?}");
        }
    }
}
