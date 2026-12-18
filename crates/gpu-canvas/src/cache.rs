// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which tiles to draw, and which GPU slots hold them.

use crate::pyramid::{Pyramid, TILE, TileKey};
use crate::view::View;
use std::collections::HashMap;

/// One textured quad: a screen rectangle, a slot, and the part of the slot's tile to sample in
/// tile texels (0..TILE). Quads are already clipped to the image bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub rect: [f32; 4],
    pub slot: u32,
    pub uv: [f32; 4],
}

#[derive(Default, Debug)]
pub struct FramePlan {
    pub quads: Vec<Quad>,
    /// Tiles to copy into slots before drawing this frame.
    pub uploads: Vec<(u32, TileKey)>,
    /// Tiles wanted but over this frame's upload budget, drawn from a coarser level meanwhile.
    pub deferred: usize,
}

/// GPU slot cache: which tile lives in which slot, least recently used evicted first.
pub struct TileCache {
    pub slots: u32,
    map: HashMap<TileKey, u32>,
    owner: Vec<Option<TileKey>>,
    last_used: Vec<u64>,
    pinned: Vec<bool>,
    frame: u64,
    pub upload_budget: usize,
}

impl TileCache {
    pub fn new(slots: u32, upload_budget: usize) -> TileCache {
        TileCache {
            slots,
            map: HashMap::new(),
            owner: vec![None; slots as usize],
            last_used: vec![0; slots as usize],
            pinned: vec![false; slots as usize],
            frame: 0,
            upload_budget,
        }
    }

    /// Forgets every slot, e.g. when a different image is shown.
    pub fn clear(&mut self) {
        *self = TileCache::new(self.slots, self.upload_budget);
    }

    fn alloc(&mut self, k: TileKey) -> Option<u32> {
        // A free slot, else the least recently used one not touched this frame.
        let slot = (0..self.slots as usize)
            .filter(|&s| !self.pinned[s] && self.last_used[s] < self.frame)
            .min_by_key(|&s| (self.owner[s].is_some(), self.last_used[s]))? as u32;
        if let Some(old) = self.owner[slot as usize].take() {
            self.map.remove(&old);
        }
        self.owner[slot as usize] = Some(k);
        self.map.insert(k, slot);
        self.last_used[slot as usize] = self.frame;
        Some(slot)
    }

    /// The pyramid level to draw at `zoom`: the finest level at or below screen resolution.
    pub fn level_for(pyr: &Pyramid, zoom: f64) -> u8 {
        ((1.0 / zoom).log2().floor().max(0.0) as u8).min(pyr.coarsest())
    }

    /// Plans one frame. `view` is in the renderer's pixels (physical).
    pub fn plan(&mut self, pyr: &Pyramid, view: &View) -> FramePlan {
        self.frame += 1;
        let mut plan = FramePlan::default();
        // The coarsest tile stays resident so there is always something to draw.
        let root = TileKey { level: pyr.coarsest(), x: 0, y: 0 };
        if !self.map.contains_key(&root) {
            let s = self.alloc(root).expect("cache has a free slot");
            self.pinned[s as usize] = true;
            plan.uploads.push((s, root));
        }

        let level = TileCache::level_for(pyr, view.zoom);
        let lvl = &pyr.levels[level as usize];
        let scale = (1u64 << level) as f64; // image pixels per level pixel
        let tile_img = TILE as f64 * scale;
        let (img_w, img_h) = (pyr.width as f64, pyr.height as f64);
        let tl = view.screen_to_image([0.0, 0.0]);
        let br = view.screen_to_image(view.size);
        let x0 = (tl[0] / tile_img).floor().max(0.0) as u32;
        let y0 = (tl[1] / tile_img).floor().max(0.0) as u32;
        let x1 = ((br[0] / tile_img).ceil().max(0.0) as u32).min(lvl.tiles_x);
        let y1 = ((br[1] / tile_img).ceil().max(0.0) as u32).min(lvl.tiles_y);

        for ty in y0..y1 {
            for tx in x0..x1 {
                // The tile's area in image pixels, clipped to the image.
                let r = [
                    tx as f64 * tile_img,
                    ty as f64 * tile_img,
                    ((tx + 1) as f64 * tile_img).min(img_w),
                    ((ty + 1) as f64 * tile_img).min(img_h),
                ];
                if r[2] <= r[0] || r[3] <= r[1] {
                    continue;
                }
                let a = view.image_to_screen([r[0], r[1]]);
                let b = view.image_to_screen([r[2], r[3]]);
                let rect = [a[0] as f32, a[1] as f32, b[0] as f32, b[1] as f32];
                let want = TileKey { level, x: tx, y: ty };
                let slot = match self.map.get(&want).copied() {
                    Some(s) => Some(s),
                    None if plan.uploads.len() < self.upload_budget => {
                        let s = self.alloc(want);
                        if let Some(s) = s {
                            plan.uploads.push((s, want));
                        }
                        s
                    }
                    None => {
                        plan.deferred += 1;
                        None
                    }
                };
                // The wanted tile, or else the nearest resident ancestor.
                let mut k = want;
                let mut found = slot;
                while found.is_none() && k.level < pyr.coarsest() {
                    k = TileKey { level: k.level + 1, x: k.x / 2, y: k.y / 2 };
                    found = self.map.get(&k).copied();
                }
                let Some(s) = found else { continue };
                self.last_used[s as usize] = self.frame;
                // Texel coordinates of `r` inside tile `k`.
                let ks = (1u64 << k.level) as f64;
                let (ox, oy) = (k.x as f64 * TILE as f64 * ks, k.y as f64 * TILE as f64 * ks);
                let uv = [((r[0] - ox) / ks) as f32, ((r[1] - oy) / ks) as f32, ((r[2] - ox) / ks) as f32, ((r[3] - oy) / ks) as f32];
                plan.quads.push(Quad { rect, slot: s, uv });
            }
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: u32, h: u32) -> Pyramid {
        Pyramid::from_rgba8(w, h, &vec![128u8; (w * h * 4) as usize])
    }

    #[test]
    fn budget_defers_and_falls_back_without_holes() {
        let p = flat(3000, 2000);
        let mut cache = TileCache::new(256, 4);
        let view = View { center: [1500.0, 1000.0], zoom: 1.0, size: [1920.0, 1080.0] };
        let plan = cache.plan(&p, &view);
        assert_eq!(plan.uploads.len(), 4, "budget includes the pinned root tile");
        assert!(plan.deferred > 0);
        let visible = plan.quads.len();
        // x 540..2460 is tiles 2..=9, y 460..1540 is tiles 1..=6.
        assert_eq!(visible, 8 * 6, "every visible tile is drawn, some from the root");
        let mut frames = 1;
        while cache.plan(&p, &view).deferred > 0 {
            frames += 1;
        }
        assert!(frames < 20, "{frames}");
    }

    #[test]
    fn quads_are_clipped_to_the_image() {
        let p = flat(300, 100);
        let mut cache = TileCache::new(16, 16);
        let view = View::fit([300.0, 100.0], [600.0, 600.0]);
        let plan = cache.plan(&p, &view);
        let right = plan.quads.iter().map(|q| q.rect[2]).fold(f32::MIN, f32::max);
        let edge = view.image_to_screen([300.0, 0.0])[0] as f32;
        assert!((right - edge).abs() < 1e-3, "{right} vs {edge}");
        let q = plan.quads.iter().find(|q| q.uv[0] == 0.0 && q.rect[0] > 300.0).unwrap();
        assert!((q.uv[2] - 44.0).abs() < 1e-3, "second tile covers 256..300: {:?}", q.uv);
    }

    #[test]
    fn fallback_samples_the_matching_part_of_the_ancestor() {
        let p = flat(1024, 1024);
        let mut cache = TileCache::new(64, 1); // only the root uploads on the first frame
        let view = View { center: [768.0, 768.0], zoom: 1.0, size: [256.0, 256.0] };
        let plan = cache.plan(&p, &view);
        let q = plan.quads.iter().find(|q| q.rect[0] <= 1.0 && q.rect[1] <= 1.0 && q.rect[2] > 100.0).unwrap();
        // Tile (2,2) at level 0 is image 512..768, which is texels 128..192 of the level-2 root.
        assert_eq!(q.uv, [128.0, 128.0, 192.0, 192.0]);
    }
}
