//! Toolkit- and wgpu-neutral core of the GPU canvas: a tiled image pyramid, viewport maths,
//! visible-tile selection with coarser-level fallback, a GPU slot cache (LRU) and an upload
//! queue with a per-frame budget. Renderers turn a `FramePlan` into draw calls.

use std::collections::HashMap;
use std::sync::OnceLock;

pub const TILE: u32 = 256;
pub const TILE_BYTES: usize = (TILE * TILE * 4) as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub level: u8,
    pub x: u32,
    pub y: u32,
}

pub struct Level {
    pub width: u32,
    pub height: u32,
    pub tiles_x: u32,
    pub tiles_y: u32,
    tiles: Vec<OnceLock<Box<[u8]>>>,
}

/// A tiled RGBA8 image with a lazily built mip pyramid. Level 0 is generated up front (it
/// stands in for a decoded image); coarser levels are built on first request by a 2x2 box
/// filter of the level below.
pub struct Pyramid {
    pub levels: Vec<Level>,
}

impl Pyramid {
    /// Procedural test image: gradient, grid lines every 100 px, labelled-looking blocks.
    pub fn procedural(width: u32, height: u32) -> Pyramid {
        let mut levels = vec![];
        let (mut w, mut h) = (width, height);
        loop {
            let tx = w.div_ceil(TILE);
            let ty = h.div_ceil(TILE);
            levels.push(Level { width: w, height: h, tiles_x: tx, tiles_y: ty, tiles: (0..tx * ty).map(|_| OnceLock::new()).collect() });
            if tx == 1 && ty == 1 {
                break;
            }
            w = w.div_ceil(2);
            h = h.div_ceil(2);
        }
        let p = Pyramid { levels };
        // Fill level 0 in parallel.
        let l0 = &p.levels[0];
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let count = (l0.tiles_x * l0.tiles_y) as usize;
        std::thread::scope(|s| {
            for t in 0..threads {
                s.spawn(move || {
                    let mut i = t;
                    while i < count {
                        let (x, y) = (i as u32 % l0.tiles_x, i as u32 / l0.tiles_x);
                        let _ = l0.tiles[i].set(gen_tile(x, y, width, height));
                        i += threads;
                    }
                });
            }
        });
        p
    }

    /// Build every mip level now (in parallel per level). A real app does this off the render
    /// thread; doing it lazily inside a frame costs a 200 ms stall the first time.
    pub fn build_all_levels(&self) {
        for level in 1..self.levels.len() {
            let l = &self.levels[level];
            let count = (l.tiles_x * l.tiles_y) as usize;
            let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(count);
            std::thread::scope(|s| {
                for t in 0..threads {
                    s.spawn(move || {
                        let mut i = t;
                        while i < count {
                            self.tile(TileKey { level: level as u8, x: i as u32 % l.tiles_x, y: i as u32 / l.tiles_x });
                            i += threads;
                        }
                    });
                }
            });
        }
    }

    pub fn coarsest(&self) -> u8 {
        (self.levels.len() - 1) as u8
    }

    pub fn tile(&self, k: TileKey) -> &[u8] {
        let lvl = &self.levels[k.level as usize];
        let i = (k.y * lvl.tiles_x + k.x) as usize;
        lvl.tiles[i].get_or_init(|| {
            assert!(k.level > 0, "level 0 is pre-generated");
            self.downsample(k)
        })
    }

    fn downsample(&self, k: TileKey) -> Box<[u8]> {
        let below = &self.levels[k.level as usize - 1];
        let mut out = vec![0u8; TILE_BYTES].into_boxed_slice();
        for qy in 0..2u32 {
            for qx in 0..2u32 {
                let (sx, sy) = (k.x * 2 + qx, k.y * 2 + qy);
                if sx >= below.tiles_x || sy >= below.tiles_y {
                    continue;
                }
                let src = self.tile(TileKey { level: k.level - 1, x: sx, y: sy });
                for y in 0..TILE / 2 {
                    for x in 0..TILE / 2 {
                        let mut acc = [0u32; 4];
                        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                            let si = (((y * 2 + dy) * TILE + x * 2 + dx) * 4) as usize;
                            for c in 0..4 {
                                acc[c] += src[si + c] as u32;
                            }
                        }
                        let di = (((qy * TILE / 2 + y) * TILE + qx * TILE / 2 + x) * 4) as usize;
                        for c in 0..4 {
                            out[di + c] = (acc[c] / 4) as u8;
                        }
                    }
                }
            }
        }
        out
    }
}

fn gen_tile(tx: u32, ty: u32, width: u32, height: u32) -> Box<[u8]> {
    let mut out = vec![0u8; TILE_BYTES].into_boxed_slice();
    for y in 0..TILE {
        for x in 0..TILE {
            let (gx, gy) = (tx * TILE + x, ty * TILE + y);
            let i = ((y * TILE + x) * 4) as usize;
            if gx >= width || gy >= height {
                continue; // transparent outside the image
            }
            let mut r = (gx * 200 / width) as u8 + 30;
            let mut g = (gy * 200 / height) as u8 + 30;
            let mut b = (((gx / 500) + (gy / 500)) % 2 * 60 + 60) as u8;
            // Fine detail only visible near 1:1: a 4 px checker inside each 100 px block.
            if ((gx / 4) + (gy / 4)) % 2 == 0 {
                b = b.saturating_add(25);
            }
            if gx % 100 == 0 || gy % 100 == 0 {
                (r, g, b) = (230, 230, 230);
            }
            if gx % 1000 < 3 || gy % 1000 < 3 {
                (r, g, b) = (255, 80, 60);
            }
            out[i..i + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

/// Screen-space view onto the image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Image pixel at the centre of the viewport.
    pub center: [f64; 2],
    /// Screen pixels per image pixel.
    pub zoom: f64,
    /// Viewport size in physical pixels.
    pub size: [f64; 2],
}

impl View {
    pub fn fit(image: [f64; 2], size: [f64; 2]) -> View {
        let zoom = (size[0] / image[0]).min(size[1] / image[1]) * 0.95;
        View { center: [image[0] / 2.0, image[1] / 2.0], zoom, size }
    }
    pub fn screen_to_image(&self, p: [f64; 2]) -> [f64; 2] {
        [self.center[0] + (p[0] - self.size[0] / 2.0) / self.zoom, self.center[1] + (p[1] - self.size[1] / 2.0) / self.zoom]
    }
    /// Zoom by `factor`, keeping the image point under `anchor` (screen px) fixed.
    pub fn zoom_at(&mut self, factor: f64, anchor: [f64; 2]) {
        let before = self.screen_to_image(anchor);
        self.zoom = (self.zoom * factor).clamp(1.0 / 256.0, 64.0);
        let after = self.screen_to_image(anchor);
        self.center[0] += before[0] - after[0];
        self.center[1] += before[1] - after[1];
    }
    pub fn pan_screen(&mut self, dx: f64, dy: f64) {
        self.center[0] -= dx / self.zoom;
        self.center[1] -= dy / self.zoom;
    }
}

/// One textured quad: screen rectangle (physical px), atlas slot, and the part of the slot's
/// tile to sample (0..1 within the tile).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub rect: [f32; 4],
    pub slot: u32,
    pub uv: [f32; 4],
}

#[derive(Default, Debug)]
pub struct FramePlan {
    pub quads: Vec<Quad>,
    /// Tiles to copy into GPU slots before drawing this frame.
    pub uploads: Vec<(u32, TileKey)>,
    /// Tiles wanted but over this frame's upload budget (drawn from a coarser level).
    pub deferred: usize,
}

/// GPU tile slot cache: which tile lives in which atlas slot, evicted least recently used.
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

    fn alloc(&mut self, k: TileKey) -> Option<u32> {
        // Free slot, else the least recently used one not touched this frame.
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

    /// Plan one frame for `view` over `pyr`.
    pub fn plan(&mut self, pyr: &Pyramid, view: &View) -> FramePlan {
        self.frame += 1;
        let mut plan = FramePlan::default();
        // Keep the coarsest tile resident so there is always something to draw.
        let root = TileKey { level: pyr.coarsest(), x: 0, y: 0 };
        if !self.map.contains_key(&root) {
            let s = self.alloc(root).expect("cache has a free slot");
            self.pinned[s as usize] = true;
            plan.uploads.push((s, root));
        }

        let level = ((1.0 / view.zoom).log2().floor().max(0.0) as u8).min(pyr.coarsest());
        let lvl = &pyr.levels[level as usize];
        let scale = (1u64 << level) as f64; // image px per level px
        let tl = view.screen_to_image([0.0, 0.0]);
        let br = view.screen_to_image(view.size);
        let tile_img = TILE as f64 * scale;
        let x0 = (tl[0] / tile_img).floor().max(0.0) as u32;
        let y0 = (tl[1] / tile_img).floor().max(0.0) as u32;
        let x1 = ((br[0] / tile_img).ceil().max(0.0) as u32).min(lvl.tiles_x);
        let y1 = ((br[1] / tile_img).ceil().max(0.0) as u32).min(lvl.tiles_y);

        for ty in y0..y1 {
            for tx in x0..x1 {
                let want = TileKey { level, x: tx, y: ty };
                let img_rect = [tx as f64 * tile_img, ty as f64 * tile_img, (tx + 1) as f64 * tile_img, (ty + 1) as f64 * tile_img];
                let rect = self.to_screen(view, img_rect);
                // Resident? Otherwise upload within budget, else fall back to the nearest
                // resident ancestor, sampling the matching sub-rectangle.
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
                if let Some(s) = slot {
                    self.last_used[s as usize] = self.frame;
                    plan.quads.push(Quad { rect, slot: s, uv: [0.0, 0.0, 1.0, 1.0] });
                    continue;
                }
                let mut k = want;
                let (mut u0, mut v0, mut span) = (0.0f32, 0.0f32, 1.0f32);
                while k.level < pyr.coarsest() {
                    // Position of this tile inside its parent.
                    u0 = u0 * 0.5 + (k.x % 2) as f32 * 0.5;
                    v0 = v0 * 0.5 + (k.y % 2) as f32 * 0.5;
                    span *= 0.5;
                    k = TileKey { level: k.level + 1, x: k.x / 2, y: k.y / 2 };
                    if let Some(&s) = self.map.get(&k) {
                        self.last_used[s as usize] = self.frame;
                        plan.quads.push(Quad { rect, slot: s, uv: [u0, v0, u0 + span, v0 + span] });
                        break;
                    }
                }
            }
        }
        plan
    }

    fn to_screen(&self, view: &View, r: [f64; 4]) -> [f32; 4] {
        let f = |x: f64, y: f64| [((x - view.center[0]) * view.zoom + view.size[0] / 2.0) as f32, ((y - view.center[1]) * view.zoom + view.size[1] / 2.0) as f32];
        let a = f(r[0], r[1]);
        let b = f(r[2], r[3]);
        [a[0], a[1], b[0], b[1]]
    }
}

/// Deterministic pan and zoom path for benchmarks, indexed by frame (60 per second of path)
/// so every toolkit replays the same views regardless of its frame rate.
pub fn bench_view(frame: u32, image: [f64; 2], size: [f64; 2]) -> View {
    let t = frame as f64 / 60.0;
    let fit = View::fit(image, size);
    let lerp = |a: f64, b: f64, u: f64| a + (b - a) * u.clamp(0.0, 1.0);
    let zlerp = |a: f64, b: f64, u: f64| (a.ln() + (b.ln() - a.ln()) * u.clamp(0.0, 1.0)).exp();
    let c = [image[0] / 2.0, image[1] / 2.0];
    let (zoom, center) = match t {
        t if t < 3.0 => (zlerp(fit.zoom, 1.0, t / 3.0), c),
        t if t < 8.0 => (1.0, [lerp(c[0], image[0] * 0.15, (t - 3.0) / 5.0), lerp(c[1], image[1] * 0.2, (t - 3.0) / 5.0)]),
        t if t < 10.0 => (zlerp(1.0, 4.0, (t - 8.0) / 2.0), [image[0] * 0.15, image[1] * 0.2]),
        t if t < 13.0 => (4.0, [lerp(image[0] * 0.15, image[0] * 0.8, (t - 10.0) / 3.0), lerp(image[1] * 0.2, image[1] * 0.75, (t - 10.0) / 3.0)]),
        t => (zlerp(4.0, fit.zoom, (t - 13.0) / 2.0), [lerp(image[0] * 0.8, c[0], (t - 13.0) / 2.0), lerp(image[1] * 0.75, c[1], (t - 13.0) / 2.0)]),
    };
    View { center, zoom, size }
}

pub const BENCH_FRAMES: u32 = 15 * 60;

/// Frame-time statistics in milliseconds.
pub struct FrameStats {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub over_16_7: usize,
    /// Frames longer than 1.5x the median: dropped or doubled frames, valid with or without vsync.
    pub dropped: usize,
    pub count: usize,
}

pub fn frame_stats(mut ms: Vec<f64>) -> FrameStats {
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f64| ms[((ms.len() as f64 - 1.0) * p).round() as usize];
    let p50 = q(0.5);
    FrameStats {
        p50,
        p95: q(0.95),
        p99: q(0.99),
        max: *ms.last().unwrap(),
        over_16_7: ms.iter().filter(|&&m| m > 16.7).count(),
        dropped: ms.iter().filter(|&&m| m > p50 * 1.5).count(),
        count: ms.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyramid_levels_and_fallback() {
        let p = Pyramid::procedural(10_000, 10_000);
        assert_eq!(p.levels[0].tiles_x, 40);
        assert_eq!(p.levels.last().unwrap().tiles_x, 1);
        let mut cache = TileCache::new(1024, 8);
        let view = View { center: [5000.0, 5000.0], zoom: 1.0, size: [1920.0, 1080.0] };
        let plan = cache.plan(&p, &view);
        // Budget limits uploads; the rest fall back to the root tile so the screen has no holes.
        assert_eq!(plan.uploads.len(), 8, "budget includes the pinned root tile");
        let visible = plan.quads.len();
        assert!(visible >= 8 * 5, "{visible}");
        assert!(plan.deferred > 0);
        // Upload of every wanted tile completes over a few frames.
        let mut frames = 1;
        while cache.plan(&p, &view).deferred > 0 {
            frames += 1;
        }
        assert!(frames < 10);
        assert_eq!(p.tile(TileKey { level: p.coarsest(), x: 0, y: 0 }).len(), TILE_BYTES);
    }

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let mut v = View { center: [5000.0, 5000.0], zoom: 0.5, size: [1000.0, 800.0] };
        let anchor = [100.0, 700.0];
        let before = v.screen_to_image(anchor);
        v.zoom_at(2.0, anchor);
        let after = v.screen_to_image(anchor);
        assert!((before[0] - after[0]).abs() < 1e-9 && (before[1] - after[1]).abs() < 1e-9);
    }
}
