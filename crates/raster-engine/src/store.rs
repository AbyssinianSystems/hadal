// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tiles a document was given, and reading them where they lie on the canvas.

use crate::cache::{Cache, Key, Value};
use crate::formulas::unit;
use crate::kernels::{Kernels, Raw, Shares};
use crate::maths::{from_whole, to_whole};
use crate::model::Placed;
use crate::region::Rect;
use crate::{Depth, PlaneId, TILE};
use std::cell::RefCell;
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

    pub fn tile(&self, at: (i32, i32)) -> Option<&[u8]> {
        self.tiles.get(&at).map(|tile| &tile[..])
    }

    #[cfg(test)]
    pub fn tiles(&self) -> impl Iterator<Item = ((i32, i32), &[u8])> {
        self.tiles.iter().map(|(at, tile)| (*at, &tile[..]))
    }

    /// The smallest canvas rectangle with every tile that is on it.
    pub fn extent(&self, size: (u32, u32)) -> Option<Rect> {
        self.tiles.keys().filter_map(|&at| self.placed.tile_rect(size, at)).reduce(|a, b| a.hull(b))
    }

    /// Its tiles that show in `rect`.
    fn tiles_in<'a>(&'a self, id: PlaneId, depth: Depth, rect: Rect) -> impl Iterator<Item = Raw<'a>> {
        let [ox, oy] = self.placed.offset;
        let span = |a: u32, b: u32, o: i32| (a as i32 - o).div_euclid(EDGE)..=(b as i32 - 1 - o).div_euclid(EDGE);
        let across = span(rect.x0, rect.x1, ox);
        let at = span(rect.y0, rect.y1, oy).flat_map(move |ty| across.clone().map(move |tx| (tx, ty)));
        at.filter_map(move |at| {
            let samples = self.tiles.get(&at)?;
            Some(Raw { depth, id, at, origin: (at.0 * EDGE + ox, at.1 * EDGE + oy), samples })
        })
    }
}

/// Reads planes at one level of one document.
pub struct Reader<'a, K: Kernels> {
    pub planes: &'a HashMap<PlaneId, Plane>,
    pub cache: &'a Cache<K>,
    pub depth: Depth,
    pub size: (u32, u32),
    pub level: u8,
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

    /// The layer's pixels in `rect`, premultiplied. `None` if nothing was painted there.
    pub fn pixels(&self, k: &K, layer: u64, rect: Rect) -> Option<K::Picture> {
        let id = PlaneId::Pixels(layer);
        let mut out = None;
        // One tile often has all of it, and then nothing needs clearing first.
        let empty = |all: bool| if all { k.unwritten(rect) } else { k.filled(rect, [0.0; 4]) };
        if self.level == 0 {
            for tile in self.planes.get(&id)?.tiles_in(id, self.depth, rect) {
                k.decode(self.cache, out.get_or_insert_with(|| empty(tile.covers(rect))), tile);
            }
            return out;
        }
        for at in rect.tiles() {
            if let Some(view) = self.view(k, id, at) {
                // A view has all of its tile that is on the canvas, and `rect` is on it.
                k.read(out.get_or_insert_with(|| empty(Rect::of_tile(at).and(rect) == rect)), &view);
            }
        }
        out
    }

    /// A painted shape's values in `rect`.
    pub fn mask(&self, k: &K, layer: u64, shape: u32, rect: Rect) -> K::Mask {
        let id = PlaneId::Mask(layer, shape);
        let plane = self.planes.get(&id);
        let outside = plane.map_or(0.0, |p| p.placed.outside);
        // As a smaller copy has it: a tile without one must not differ from its neighbour with one.
        let kept = self.level > 0 && self.depth != Depth::F32;
        let mut out = k.filled_mask(rect, if kept { from_whole(to_whole(outside)) } else { outside });
        if self.level == 0 {
            for tile in plane.into_iter().flat_map(|p| p.tiles_in(id, self.depth, rect)) {
                k.decode_mask(self.cache, &mut out, tile);
            }
            return out;
        }
        for at in rect.tiles() {
            if let Some(view) = self.view(k, id, at) {
                k.read_mask(&mut out, &view);
            }
        }
        out
    }

    /// A plane on canvas tile `at` of this level, from the level below. `None` if nothing is painted
    /// there.
    fn view(&self, k: &K, id: PlaneId, at: (u32, u32)) -> Option<Arc<K::View>> {
        let plane = self.planes.get(&id)?;
        let make = |k: &K| {
            let rect = Rect::of_tile(at).and(self.canvas());
            let larger = Reader { level: self.level - 1, ..*self };
            let from = Rect::new(rect.x0 * 2, rect.y0 * 2, rect.x1 * 2, rect.y1 * 2).and(larger.canvas());
            if larger.level == 0 && plane.tiles_in(id, self.depth, from).next().is_none() {
                return None;
            }
            let shares = Shares { across: self.share(rect.x1 - 1, self.size.0), down: self.share(rect.y1 - 1, self.size.1) };
            Some(Arc::new(match id {
                PlaneId::Pixels(layer) => k.shrink(&larger.pixels(k, layer, from)?, rect, shares, self.depth),
                PlaneId::Mask(layer, shape) => k.shrink_mask(&larger.mask(k, layer, shape, from), rect, shares, self.depth),
            }))
        };
        match self.kept(Key::View { plane: id, level: self.level, at }, || Value::View(k.apart(make))) {
            Value::View(view) => view,
            _ => unreachable!("a view's key holds a view"),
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
