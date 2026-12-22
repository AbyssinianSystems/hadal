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
    /// Per entry of `uploads`: true when it refreshes an invalidated tile in the slot that
    /// already holds it, so the old pixels can keep drawing until the new ones are ready.
    pub in_place: Vec<bool>,
    /// Tiles wanted but over this frame's upload budget, drawn from a coarser level meanwhile.
    pub deferred: usize,
    /// How many of `uploads` re-upload an invalidated tile into the slot it already holds.
    pub reuploads: usize,
    /// Visible invalidated tiles over this frame's budget, drawn with their old pixels meanwhile.
    pub stale: usize,
    /// Wanted tiles (visible, or the root) whose mips are not built yet
    /// ([`Pyramid::gutter_ready`] is false). They get no slot and no upload this frame, so no
    /// frame waits on a mip chain: they draw from a coarser resident tile, or not at all, until
    /// the renderer has built them off the calling thread. Visible ones count in `deferred`.
    pub unbuilt: Vec<TileKey>,
}

/// How many tiles a frame may upload, from what uploads cost on this machine.
///
/// The count stays at `max_tiles` while upload frames fit in `target_ms` of CPU on the calling
/// thread. When one costs more (a slower machine, or cores busy elsewhere), the next frames
/// upload fewer tiles and show coarser ones for longer, instead of running past the frame. The
/// count is set before a frame is planned, from earlier frames, so one sudden slow frame is not
/// cut short; the frames after it are.
#[derive(Clone, Copy, Debug)]
pub struct UploadBudget {
    /// Most tiles a frame uploads, however cheap they are.
    pub max_tiles: usize,
    /// Fewest tiles a frame uploads, however slow they are, so detail always arrives.
    pub min_tiles: usize,
    /// Upload CPU to aim for per frame, in milliseconds.
    pub target_ms: f64,
    /// The current count, between the two limits.
    now: usize,
}

impl UploadBudget {
    /// 32 tiles, as before the time limit existed, and 4 ms: about a quarter of a 60 Hz frame
    /// and half of a 120 Hz one.
    pub const DEFAULT: UploadBudget = UploadBudget::new(32, 4.0);

    pub const fn new(max_tiles: usize, target_ms: f64) -> UploadBudget {
        UploadBudget { max_tiles, min_tiles: if max_tiles < 4 { max_tiles } else { 4 }, target_ms, now: max_tiles }
    }

    /// Tiles the next frame may upload.
    pub fn tiles(&self) -> usize {
        self.now.clamp(self.min_tiles.min(self.max_tiles), self.max_tiles)
    }

    /// Records that a frame spent `ms` uploading `tiles` tiles.
    ///
    /// Over the target, the count drops to what would have fit at that frame's cost per tile.
    /// At half the target or less it doubles, so a hiccup holds uploads back for a few upload
    /// frames only. In between it stays put, which keeps it from swinging: the cost per tile is
    /// not constant (small batches are built on fewer threads), so the count is steered by
    /// what frames measure, not predicted from one number.
    pub fn record(&mut self, tiles: usize, ms: f64) {
        if tiles == 0 || ms.is_nan() || ms < 0.0 {
            return;
        }
        if ms > self.target_ms {
            // A frame of fewer tiles than the floor cannot lower the count any further.
            if tiles >= self.min_tiles {
                self.now = (tiles as f64 * self.target_ms / ms).floor() as usize;
            }
        } else if ms <= self.target_ms / 2.0 {
            self.now = self.tiles().saturating_mul(2).max(1);
        }
        self.now = self.tiles();
    }
}

impl Default for UploadBudget {
    fn default() -> UploadBudget {
        UploadBudget::DEFAULT
    }
}

/// GPU slot cache: which tile lives in which slot, least recently used evicted first.
pub struct TileCache {
    pub slots: u32,
    map: HashMap<TileKey, u32>,
    owner: Vec<Option<TileKey>>,
    last_used: Vec<u64>,
    pinned: Vec<bool>,
    /// Resident but invalidated: re-upload before trusting the slot's pixels.
    dirty: Vec<bool>,
    frame: u64,
    /// Tiles `plan` may upload per frame. The renderer sets it each frame from its
    /// [`UploadBudget`]; a caller that plans without the renderer sets it directly.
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
            dirty: vec![false; slots as usize],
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
        self.dirty[slot as usize] = false;
        self.map.insert(k, slot);
        self.last_used[slot as usize] = self.frame;
        Some(slot)
    }

    /// Marks resident tiles among `keys` as dirty, e.g. from [`Pyramid::dirty_tiles`]. They stay
    /// drawn with their old pixels until `plan` re-uploads them into the same slot, which it does
    /// for visible tiles first, within the frame's upload budget. Tiles not resident need
    /// nothing: they load fresh when next wanted. Returns how many slots were marked.
    pub fn invalidate(&mut self, keys: &[TileKey]) -> usize {
        let mut marked = 0;
        for k in keys {
            if let Some(&s) = self.map.get(k)
                && !self.dirty[s as usize]
            {
                self.dirty[s as usize] = true;
                marked += 1;
            }
        }
        marked
    }

    /// Marks every resident tile written since `pyr` was at `generation`, gutter neighbours
    /// included, as [`TileCache::invalidate`] does. Returns how many slots were marked.
    pub fn invalidate_since(&mut self, pyr: &Pyramid, generation: u64) -> usize {
        let changed: Vec<TileKey> = self.map.keys().copied().filter(|&k| !pyr.unchanged_since(k, generation)).collect();
        self.invalidate(&changed)
    }

    /// True when `slot` holds `k`.
    pub fn holds(&self, slot: u32, k: TileKey) -> bool {
        self.owner.get(slot as usize).copied().flatten() == Some(k)
    }

    /// Slots currently marked dirty, visible or not.
    pub fn dirty_count(&self) -> usize {
        self.dirty.iter().filter(|&&d| d).count()
    }

    /// The pyramid level to draw at `zoom`: the finest level at or below screen resolution.
    pub fn level_for(pyr: &Pyramid, zoom: f64) -> u8 {
        ((1.0 / zoom).log2().floor().max(0.0) as u8).min(pyr.coarsest())
    }

    /// Plans one frame. `view` is in the renderer's pixels (physical).
    pub fn plan(&mut self, pyr: &Pyramid, view: &View) -> FramePlan {
        self.frame += 1;
        let mut plan = FramePlan::default();
        // The coarsest tile stays resident so there is always something to draw, once its mips
        // exist. For a fresh image that is the whole pyramid; until then frames draw what is
        // resident, possibly nothing, rather than wait for it.
        let root = TileKey { level: pyr.coarsest(), x: 0, y: 0 };
        if !self.map.contains_key(&root) {
            if pyr.gutter_ready(root) {
                let s = self.alloc(root).expect("cache has a free slot");
                self.pinned[s as usize] = true;
                plan.uploads.push((s, root));
                plan.in_place.push(false);
            } else {
                plan.unbuilt.push(root);
            }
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

        // Visible tiles with their area in image pixels, clipped to the image.
        let mut visible = vec![];
        for ty in y0..y1 {
            for tx in x0..x1 {
                let r = [
                    tx as f64 * tile_img,
                    ty as f64 * tile_img,
                    ((tx + 1) as f64 * tile_img).min(img_w),
                    ((ty + 1) as f64 * tile_img).min(img_h),
                ];
                if r[2] > r[0] && r[3] > r[1] {
                    visible.push((TileKey { level, x: tx, y: ty }, r));
                }
            }
        }

        // Invalidated tiles on screen first: they show wrong pixels, while a missing tile only
        // shows a coarser version of the right ones. Touching every visible resident slot here
        // also keeps `alloc` below from evicting one that this frame draws or re-uploads.
        for &(want, _) in &visible {
            let Some(s) = self.map.get(&want).copied() else { continue };
            self.last_used[s as usize] = self.frame;
            if self.dirty[s as usize] {
                if plan.uploads.len() < self.upload_budget {
                    self.dirty[s as usize] = false;
                    plan.uploads.push((s, want));
                    plan.in_place.push(true);
                    plan.reuploads += 1;
                } else {
                    plan.stale += 1;
                }
            }
        }

        for (want, r) in visible {
            let a = view.image_to_screen([r[0], r[1]]);
            let b = view.image_to_screen([r[2], r[3]]);
            let rect = [a[0] as f32, a[1] as f32, b[0] as f32, b[1] as f32];
            let slot = match self.map.get(&want).copied() {
                Some(s) => Some(s),
                None if !pyr.gutter_ready(want) => {
                    plan.unbuilt.push(want);
                    plan.deferred += 1;
                    None
                }
                None if plan.uploads.len() < self.upload_budget => {
                    let s = self.alloc(want);
                    if let Some(s) = s {
                        plan.uploads.push((s, want));
                        plan.in_place.push(false);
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

        // A dirty root re-uploads only when this frame may draw it as a fallback (it is handled
        // above when it is the drawn level). Rebuilding it after an edit rebuilds every mip
        // between it and level 0, which costs far more than the level-0 tiles themselves, so a
        // brush at 100% should not pay for it every dab. Like the root's first upload, this sits
        // outside the budget.
        if plan.deferred > 0
            && let Some(s) = self.map.get(&root).copied()
            && self.dirty[s as usize]
        {
            self.dirty[s as usize] = false;
            plan.uploads.push((s, root));
            plan.in_place.push(true);
            plan.reuploads += 1;
        }
        debug_assert_eq!(plan.uploads.len(), plan.in_place.len());
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With every mip built, as the plan only uploads tiles whose mips exist.
    fn flat(w: u32, h: u32) -> Pyramid {
        let p = Pyramid::from_rgba8(w, h, &vec![128u8; (w * h * 4) as usize]);
        p.build_all_levels();
        p
    }

    #[test]
    fn tiles_without_mips_wait_instead_of_building() {
        let p = Pyramid::from_rgba8(3000, 2000, &vec![128u8; 3000 * 2000 * 4]);
        let mut cache = TileCache::new(256, 64);
        let root = TileKey { level: p.coarsest(), x: 0, y: 0 };
        // Zoomed out to level 2: nothing built above level 0.
        let view = View { center: [1500.0, 1000.0], zoom: 0.25, size: [1920.0, 1080.0] };
        let plan = cache.plan(&p, &view);
        assert!(plan.uploads.is_empty(), "no slot for a tile whose mips are missing");
        assert!(plan.quads.is_empty(), "nothing resident to fall back to yet");
        assert!(plan.unbuilt.contains(&root));
        assert_eq!(plan.deferred, plan.unbuilt.len() - 1, "every visible tile waits; the root is not visible");
        assert!(plan.unbuilt.iter().all(|k| !p.gutter_ready(*k)));
        // Level 0 needs no mips: at 100% tiles upload at once, root aside.
        let plan = cache.plan(&p, &View { zoom: 1.0, ..view });
        assert!(!plan.uploads.is_empty());
        assert_eq!(plan.unbuilt, [root]);
        // Once built, the waiting tiles upload as usual.
        p.build_gutters(&cache.plan(&p, &view).unbuilt, 2);
        let plan = cache.plan(&p, &view);
        assert!(plan.unbuilt.is_empty());
        assert!(plan.uploads.iter().any(|&(_, k)| k == root));
    }

    #[test]
    fn upload_budget_follows_what_uploads_cost() {
        let mut b = UploadBudget::new(32, 4.0);
        assert_eq!(b.tiles(), 32, "no measurement yet: the full count");
        // Under the target: the cap holds.
        b.record(32, 3.2);
        assert_eq!(b.tiles(), 32);
        // A slow frame (10.9 ms for 32 tiles, the worst seen) cuts the next one to what fits.
        b.record(32, 10.9);
        assert_eq!(b.tiles(), 11);
        // Between half the target and the target: no change.
        b.record(11, 3.0);
        assert_eq!(b.tiles(), 11);
        // Very slow tiles never stop uploads: the floor holds.
        b.record(11, 55.0);
        assert_eq!(b.tiles(), 4);
        // A slow frame of fewer tiles than the floor says nothing new.
        b.record(1, 9.0);
        assert_eq!(b.tiles(), 4);
        // Cheap frames bring it back by doubling, not at once.
        b.record(4, 0.4);
        assert_eq!(b.tiles(), 8);
        b.record(8, 0.8);
        b.record(16, 1.6);
        assert_eq!(b.tiles(), 32);
        b.record(32, 1.0);
        assert_eq!(b.tiles(), 32, "never past the cap");
        // Frames without uploads and bad timings change nothing.
        b.record(0, 100.0);
        b.record(8, f64::NAN);
        b.record(8, -1.0);
        assert_eq!(b.tiles(), 32);
    }

    #[test]
    fn upload_budget_limits_hold() {
        // A cap below the usual floor is still the cap.
        let mut b = UploadBudget::new(2, 4.0);
        assert_eq!(b.min_tiles, 2);
        b.record(2, 100.0);
        assert_eq!(b.tiles(), 2);
        // A floor set above the cap does not raise the cap.
        let mut b = UploadBudget { min_tiles: 64, ..UploadBudget::new(32, 4.0) };
        b.record(32, 100.0);
        assert_eq!(b.tiles(), 32);
        // A zero target means the floor once anything has been measured.
        let mut b = UploadBudget::new(32, 0.0);
        b.record(32, 1.0);
        assert_eq!(b.tiles(), 4);
        // No time limit: the cap, whatever frames cost.
        let mut b = UploadBudget::new(32, f64::INFINITY);
        b.record(32, 1e9);
        assert_eq!(b.tiles(), 32);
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

    /// Plans frames until nothing is left to upload, returning the slot of each resident key.
    fn settle(cache: &mut TileCache, p: &Pyramid, view: &View) -> HashMap<TileKey, u32> {
        for _ in 0..64 {
            let plan = cache.plan(p, view);
            if plan.uploads.is_empty() && plan.deferred == 0 && plan.stale == 0 {
                return cache.map.clone();
            }
        }
        panic!("never settled");
    }

    #[test]
    fn invalidate_reuploads_resident_tiles_into_the_same_slots() {
        let p = flat(1024, 1024); // levels 0..=2, root is level 2
        let mut cache = TileCache::new(64, 32);
        let view = View { center: [640.0, 640.0], zoom: 1.0, size: [256.0, 256.0] }; // tile (2,2) only
        let slots = settle(&mut cache, &p, &view);
        let dirty = p.dirty_tiles([600, 600, 610, 610]);
        assert_eq!(dirty.len(), 3, "one tile per level");
        // Level 1's tile is not resident, so only tile (2,2) and the root are marked.
        assert_eq!(cache.invalidate(&dirty), 2);
        assert_eq!(cache.invalidate(&dirty), 0, "already marked");
        assert_eq!(cache.dirty_count(), 2);
        let plan = cache.plan(&p, &view);
        let tile = TileKey { level: 0, x: 2, y: 2 };
        assert_eq!(plan.uploads, vec![(slots[&tile], tile)], "same slot as before");
        assert_eq!(plan.in_place, [true]);
        assert_eq!((plan.reuploads, plan.stale, plan.deferred), (1, 0, 0));
        // Nothing falls back to the root at this zoom, so it stays dirty rather than rebuilding
        // the mip chain under it.
        assert_eq!(cache.dirty_count(), 1);
        assert!(cache.plan(&p, &view).uploads.is_empty(), "nothing visible left to upload");
        // Zoomed out to the root's level, it re-uploads into its pinned slot.
        let root = TileKey { level: 2, x: 0, y: 0 };
        let plan = cache.plan(&p, &View::fit([1024.0, 1024.0], [256.0, 256.0]));
        assert_eq!(plan.uploads, vec![(slots[&root], root)]);
        assert_eq!(cache.dirty_count(), 0);
    }

    #[test]
    fn dirty_tiles_over_budget_stay_drawn_until_reuploaded() {
        let p = flat(1024, 1024);
        let mut cache = TileCache::new(64, 4);
        let view = View { center: [512.0, 512.0], zoom: 1.0, size: [1024.0, 1024.0] }; // 16 tiles
        settle(&mut cache, &p, &view);
        assert_eq!(cache.invalidate(&p.dirty_tiles([0, 0, 1024, 1024])), 17, "16 visible tiles and the root");
        let plan = cache.plan(&p, &view);
        assert_eq!(plan.uploads.len(), 4, "within the budget");
        assert_eq!((plan.reuploads, plan.stale), (4, 12));
        assert_eq!(plan.quads.len(), 16, "stale tiles are still drawn: no holes, no fallback");
        let mut frames = 1;
        while cache.plan(&p, &view).stale > 0 {
            frames += 1;
        }
        // 16 at 4 a frame: frames 1 to 3 leave some stale, frame 4 clears the last.
        assert_eq!(frames, 3);
        assert_eq!(cache.dirty_count(), 1, "only the root, which nothing needed");
    }

    #[test]
    fn dirty_tiles_take_the_budget_before_new_tiles() {
        let p = flat(2048, 1024);
        let mut cache = TileCache::new(64, 4);
        let left = View { center: [512.0, 512.0], zoom: 1.0, size: [1024.0, 1024.0] };
        settle(&mut cache, &p, &left);
        // Shift right by one tile column: 4 new tiles come into view, 12 stay resident.
        let shifted = View { center: [768.0, 512.0], ..left };
        cache.invalidate(&p.dirty_tiles([700, 0, 701, 1024])); // column 2, plus the mips above
        let plan = cache.plan(&p, &shifted);
        // Column 2's four dirty tiles take the whole budget; the new column waits.
        assert_eq!(plan.deferred, 4, "new column waits, drawn from a coarser level");
        assert_eq!(plan.stale, 0);
        // The new column falls back to the root, so the dirty root re-uploads too, outside the
        // budget like its first upload.
        assert_eq!((plan.uploads.len(), plan.reuploads), (5, 5));
    }

    #[test]
    fn offscreen_dirty_tiles_wait_until_visible() {
        let p = flat(2048, 256);
        let mut cache = TileCache::new(64, 32);
        let left = View { center: [128.0, 128.0], zoom: 1.0, size: [256.0, 256.0] };
        let right = View { center: [1920.0, 128.0], ..left };
        let slots = settle(&mut cache, &p, &left);
        settle(&mut cache, &p, &right);
        let tile = TileKey { level: 0, x: 0, y: 0 };
        assert_eq!(cache.invalidate(&[tile]), 1);
        let plan = cache.plan(&p, &right);
        assert!(plan.uploads.is_empty(), "off screen: no upload yet");
        assert_eq!(cache.dirty_count(), 1);
        let plan = cache.plan(&p, &left);
        assert_eq!(plan.uploads, vec![(slots[&tile], tile)]);
        assert_eq!(plan.reuploads, 1);
    }
}
