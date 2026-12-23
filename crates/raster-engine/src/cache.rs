// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a document has worked out and may need again, within a limit.

use crate::kernels::{Bytes, Kernels};
use crate::region::Rect;
use crate::{PlaneId, TILE};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// A copy of a written tile where the kernels can use it. The tile's position in the plane.
    Tile { plane: PlaneId, at: (i32, i32) },
    /// On one canvas tile: a plane as it lies on the canvas at `level`. At level 0 only if it is more
    /// than moved.
    View { plane: PlaneId, level: u8, at: (u32, u32) },
    /// On one tile of a plane whose origin is at `place::BIAS`: the plane shrunk to `level`, at least 1.
    /// If the plane repeats, its origin is at (0, 0), and there are as many as it takes to repeat them.
    Copy { plane: PlaneId, level: u8, at: (u32, u32) },
    /// On one canvas tile: what the steps before `step` of a scope make.
    Below { scope: usize, step: usize, level: u8, at: (u32, u32) },
}

impl Key {
    pub fn is_view_of(&self, id: PlaneId) -> bool {
        matches!(self, Key::View { plane, .. } if *plane == id)
    }

    pub fn is_copy_of(&self, id: PlaneId) -> bool {
        matches!(self, Key::Copy { plane, .. } if *plane == id)
    }

    /// Whether it holds anything of a plane by itself.
    pub fn is_of(&self, id: PlaneId) -> bool {
        matches!(self, Key::View { plane, .. } | Key::Copy { plane, .. } | Key::Tile { plane, .. } if *plane == id)
    }

    /// Whether it is a tile with any of `rect` in it, given at full size where the tile lies.
    pub fn touches(&self, rect: Rect) -> bool {
        let (Key::View { level, at, .. } | Key::Copy { level, at, .. } | Key::Below { level, at, .. }) = *self else { return false };
        let edge = u64::from(TILE) << level;
        let meets = |t: u32, a: u32, b: u32| u64::from(a) < (u64::from(t) + 1) * edge && u64::from(t) * edge < u64::from(b);
        meets(at.0, rect.x0, rect.x1) && meets(at.1, rect.y0, rect.y1)
    }
}

pub enum Value<K: Kernels> {
    #[cfg_attr(not(feature = "wgpu"), allow(dead_code))] // The CPU's kernels need none.
    Tile(Arc<K::Tile>),
    /// `None`: nothing was painted there.
    View(Option<Arc<K::View>>),
    Below(Arc<K::Picture>),
}

impl<K: Kernels> Clone for Value<K> {
    fn clone(&self) -> Self {
        match self {
            Value::Tile(tile) => Value::Tile(tile.clone()),
            Value::View(view) => Value::View(view.clone()),
            Value::Below(picture) => Value::Below(picture.clone()),
        }
    }
}

impl<K: Kernels> Value<K> {
    fn bytes(&self) -> usize {
        match self {
            Value::Tile(t) => t.bytes(),
            Value::View(None) => 0,
            Value::View(Some(v)) => v.bytes(),
            Value::Below(p) => p.bytes(),
        }
    }
}

/// Oldest out first. Threads that want the same thing at once wait for the one that makes it.
pub struct Cache<K: Kernels>(Mutex<State<K>>);

struct State<K: Kernels> {
    entries: HashMap<Key, Entry<K>>,
    /// The finished entries, oldest first. One whose stamp no longer fits has been dropped.
    order: VecDeque<(Key, u64)>,
    stamp: u64,
    bytes: usize,
    limit: usize,
}

struct Entry<K: Kernels> {
    cell: Arc<OnceLock<Value<K>>>,
    stamp: u64,
}

impl<K: Kernels> Cache<K> {
    pub fn new(limit: usize) -> Cache<K> {
        Cache(Mutex::new(State { entries: HashMap::new(), order: VecDeque::new(), stamp: 0, bytes: 0, limit }))
    }

    fn lock(&self) -> MutexGuard<'_, State<K>> {
        // Nothing in here panics halfway through a change.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_limit(&mut self, limit: usize) {
        let mut state = self.lock();
        state.limit = limit;
        state.evict();
    }

    /// The value for `key`, from `make` if it is not there. `make` may ask for other keys, but never
    /// for one that depends on this one.
    pub fn get(&self, key: Key, make: impl FnOnce() -> Value<K>) -> Value<K> {
        let (cell, stamp) = {
            let mut state = self.lock();
            state.stamp += 1;
            let stamp = state.stamp;
            let entry = state.entries.entry(key).or_insert_with(|| Entry { cell: Arc::default(), stamp });
            (entry.cell.clone(), entry.stamp)
        };
        let mut made = false;
        let value = cell.get_or_init(|| {
            made = true;
            make()
        });
        if made {
            let mut state = self.lock();
            state.bytes += value.bytes();
            state.order.push_back((key, stamp));
            state.evict();
        }
        value.clone()
    }

    /// Drops what `keep` refuses. Needs `&mut`, so nothing is being made meanwhile.
    pub fn retain(&mut self, keep: impl Fn(&Key) -> bool) {
        let mut state = self.lock();
        let State { entries, bytes, order, .. } = &mut *state;
        entries.retain(|key, entry| {
            let kept = keep(key) && entry.cell.get().is_some();
            if !kept {
                *bytes -= entry.cell.get().map_or(0, Value::bytes);
            }
            kept
        });
        order.retain(|(key, stamp)| entries.get(key).is_some_and(|e| e.stamp == *stamp));
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.lock().bytes
    }

    #[cfg(test)]
    pub fn count(&self, which: impl Fn(&Key) -> bool) -> usize {
        self.lock().entries.keys().filter(|k| which(k)).count()
    }
}

impl<K: Kernels> State<K> {
    fn evict(&mut self) {
        while self.bytes > self.limit {
            let Some((key, stamp)) = self.order.pop_front() else { return };
            if self.entries.get(&key).is_some_and(|e| e.stamp == stamp)
                && let Some(entry) = self.entries.remove(&key)
            {
                self.bytes -= entry.cell.get().map_or(0, Value::bytes);
            }
        }
    }
}
