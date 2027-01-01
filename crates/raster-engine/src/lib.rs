// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Composites layered raster documents, one tile at a time.
//!
//! A [`Document`] holds a tree of [`Layer`]s and the tiles painted on them.
//! [`Document::render_tile`] works from `&self`, so any number of threads can render tiles of one
//! document at once; the engine starts no threads of its own, except for a [`selection`]. Edits say which part of the canvas
//! they can have changed.
//!
//! Pixels are RGBA. They go in and come out with straight alpha at the document's [`Depth`], and are
//! premultiplied `f32` in between. Nothing is converted between colour spaces: blending works on the
//! numbers as stored.
//!
//! The caller checks its input. Values out of the ranges stated on the types give wrong pixels, not
//! a panic; tile sizes and positions on the canvas are asserted.
//!
//! Formulas come from W3C Compositing and Blending Level 1, and from the definitions stated on each
//! type.

mod blend;
mod buffer;
mod cache;
mod cpu;
mod dirty;
mod formulas;
#[cfg(feature = "wgpu")]
pub mod gpu;
mod kernels;
/// Also for `brush-engine`, like [`simd`], [`vector`] and the macro [`formulas!`].
pub mod maths;
mod model;
mod op;
mod paint;
mod place;
mod program;
mod region;
mod render;
pub mod selection;
pub mod simd;
mod store;
pub mod vector;

pub use model::*;
pub use region::Rect;

use cache::{Cache, Key};
use cpu::Cpu;
use program::Program;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use store::Plane;

/// Tile edge in pixels.
pub const TILE: u32 = 256;

/// How samples are stored, in native byte order. Whole numbers stand for 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    U8,
    U16,
    /// Colours may be outside 0 to 1.
    F32,
}

impl Depth {
    pub const fn sample_bytes(self) -> usize {
        match self {
            Depth::U8 => 1,
            Depth::U16 => 2,
            Depth::F32 => 4,
        }
    }
}

/// Something with tiles: a layer's pixels, or a painted shape in its mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaneId {
    /// Four samples per pixel.
    Pixels(u64),
    /// One sample per pixel. The layer, and the shape's id.
    Mask(u64, u32),
}

impl PlaneId {
    pub const fn tile_bytes(self, depth: Depth) -> usize {
        let channels = match self {
            PlaneId::Pixels(_) => 4,
            PlaneId::Mask(..) => 1,
        };
        (TILE * TILE) as usize * channels * depth.sample_bytes()
    }
}

/// The GPU a document is on does not work any more, and why. Nothing on it will work again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost(pub String);

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the GPU was lost: {}", self.0)
    }
}

impl std::error::Error for Lost {}

/// What a document runs on, with what it keeps there.
enum Engine {
    Cpu(Cache<Cpu>),
    /// The second cache is for [`Document::render_tile_near`].
    #[cfg(feature = "wgpu")]
    Gpu(std::sync::Arc<gpu::Gpu>, Cache<gpu::Recorder>, Cache<Cpu>),
}

impl Engine {
    fn set_limit(&mut self, bytes: usize) {
        match self {
            Engine::Cpu(cache) => cache.set_limit(bytes),
            #[cfg(feature = "wgpu")]
            Engine::Gpu(_, cache, near) => {
                cache.set_limit(bytes);
                near.set_limit(bytes);
            }
        }
    }

    /// Drops what `keep` refuses.
    fn retain(&mut self, keep: impl Fn(&Key) -> bool) {
        match self {
            Engine::Cpu(cache) => cache.retain(keep),
            #[cfg(feature = "wgpu")]
            Engine::Gpu(_, cache, near) => {
                cache.retain(&keep);
                near.retain(keep);
            }
        }
    }
}

pub struct Document {
    size: (u32, u32),
    depth: Depth,
    layers: Vec<Layer>,
    program: Program,
    planes: HashMap<PlaneId, Plane>,
    engine: Engine,
    edits: Edits,
}

/// Which layers are being changed, to tell a slider or a brush stroke from a single edit or a document
/// that is being opened. Keeping what is below pays off only for the first two.
#[derive(Default)]
struct Edits {
    /// Changed since a tile was last rendered.
    now: Vec<u64>,
    /// Changed before that, since the rendering before.
    before: Vec<u64>,
    rendered: AtomicBool,
}

impl Edits {
    fn add(&mut self, layers: &[u64]) {
        if std::mem::take(self.rendered.get_mut()) {
            self.before = std::mem::take(&mut self.now);
        }
        self.now.extend(layers.iter().filter(|id| !self.now.contains(id)).copied().collect::<Vec<_>>());
    }

    /// The layers changed, if they are those changed the time before.
    fn repeated(&self) -> &[u64] {
        if self.now.len() == self.before.len() && self.now.iter().all(|id| self.before.contains(id)) { &self.now } else { &[] }
    }
}

impl Document {
    /// An empty document. `cache_bytes` limits what it keeps besides the tiles it was given: smaller
    /// copies for previews, and what lies under operations that read past a pixel.
    pub fn new(size: (u32, u32), depth: Depth, cache_bytes: usize) -> Document {
        Document::with(size, depth, Engine::Cpu(Cache::new(cache_bytes)))
    }

    /// An empty document that renders on a GPU. `cache_bytes` limits what it keeps there, which
    /// besides the above is a copy of the tiles in use. The tiles it is given stay in main memory, and
    /// what [`Document::render_tile_near`] keeps does too, up to `cache_bytes` more.
    #[cfg(feature = "wgpu")]
    pub fn on_gpu(gpu: std::sync::Arc<gpu::Gpu>, size: (u32, u32), depth: Depth, cache_bytes: usize) -> Document {
        Document::with(size, depth, Engine::Gpu(gpu, Cache::new(cache_bytes), Cache::new(cache_bytes)))
    }

    fn with(size: (u32, u32), depth: Depth, engine: Engine) -> Document {
        assert!(size.0 > 0 && size.1 > 0, "a canvas needs pixels");
        Document { size, depth, layers: vec![], program: Program::default(), planes: HashMap::new(), engine, edits: Edits::default() }
    }

    pub fn set_cache_bytes(&mut self, bytes: usize) {
        self.engine.set_limit(bytes);
    }

    /// Bytes of the tiles it was given.
    pub fn tile_bytes(&self) -> u64 {
        self.planes.iter().map(|(id, p)| p.len() as u64 * id.tile_bytes(self.depth) as u64).sum()
    }

    /// Replaces the layers, bottom to top. `touched` names every layer that was added, changed, moved
    /// or removed; a layer that contains it, or is clipped to it, need not be named. Tiles of layers
    /// and shapes that are gone are dropped. Returns the canvas pixels that can have changed.
    pub fn set_layers(&mut self, layers: Vec<Layer>, touched: &[u64]) -> Vec<Rect> {
        let mut touched = touched.to_vec();
        touched.extend(dirty::rebased(&self.layers, &layers));
        touched.sort_unstable();
        touched.dedup();

        let mut changed = self.extents(&touched);
        self.layers = layers;
        let program = Program::new(&self.layers, self.depth);
        let old = std::mem::replace(&mut self.program, program);
        let new = &self.program;
        self.engine.retain(|k| !matches!(*k, Key::Below { scope, step, .. } if !new.same_before(&old, scope, step)));
        self.keep_below_edits(&touched, old.kept());
        let mut kept = HashMap::new();
        for (id, placed) in model::planes(&self.layers) {
            let plane = match self.planes.remove(&id) {
                Some(plane) if plane.placed == placed => plane,
                Some(mut plane) => {
                    let same = plane.placed.same_plane(&placed);
                    self.engine.retain(|k| !k.is_view_of(id) && (same || !k.is_copy_of(id)));
                    plane.placed = placed;
                    plane
                }
                None => Plane::new(placed),
            };
            kept.insert(id, plane);
        }
        for gone in std::mem::replace(&mut self.planes, kept).into_keys() {
            self.engine.retain(|k| !k.is_of(gone));
        }
        changed.extend(self.extents(&touched));
        dirty::tidy(changed)
    }

    /// Notes that `layers` changed, and has what is below them kept if they keep changing. Drops what
    /// was kept so far, at the steps `old`, and is not wanted any more.
    fn keep_below_edits(&mut self, layers: &[u64], old: &[(usize, usize)]) {
        self.edits.add(layers);
        self.program.keep_below(self.edits.repeated());
        let gone: Vec<_> = old.iter().filter(|step| !self.program.kept().contains(step)).collect();
        if !gone.is_empty() {
            self.engine.retain(|k| !matches!(*k, Key::Below { scope, step, .. } if gone.contains(&&(scope, step))));
        }
    }

    fn extents(&self, touched: &[u64]) -> Vec<Rect> {
        touched.iter().filter_map(|&id| dirty::of_layer(self, id)).collect()
    }

    /// Whether there is such a layer or shape to write tiles to.
    pub fn has_plane(&self, id: PlaneId) -> bool {
        self.planes.contains_key(&id)
    }

    /// A tile as it was written. `None` where nothing is, which in a mask means its `outside`.
    ///
    /// Panics if there is no such plane.
    pub fn tile(&self, id: PlaneId, at: (i32, i32)) -> Option<&[u8]> {
        self.planes.get(&id).expect("no such plane").tile(at)
    }

    /// Replaces a tile of a plane, or clears it. `at` counts in the plane's own coordinates and may
    /// be negative. Samples that are not finite become 0; alpha and masks are clamped to 0..=1.
    /// Returns the canvas pixels that can have changed.
    ///
    /// Panics if there is no such plane, or `tile` is not exactly [`PlaneId::tile_bytes`] long.
    pub fn write_tile(&mut self, id: PlaneId, at: (i32, i32), tile: Option<&[u8]>) -> Option<Rect> {
        assert!(tile.is_none_or(|t| t.len() == id.tile_bytes(self.depth)), "a tile of the wrong size");
        let plane = self.planes.get_mut(&id).expect("no such plane");
        plane.write(self.depth, id, at, tile);
        let (PlaneId::Pixels(layer) | PlaneId::Mask(layer, _)) = id;
        let kept = self.program.kept().to_vec();
        self.keep_below_edits(&[layer], &kept);
        let plane = &self.planes[&id];
        let (in_plane, repeats) = (place::biased(at), plane.placed.repeat.is_some());
        self.engine.retain(|k| *k != Key::Tile { plane: id, at } && !(k.is_copy_of(id) && (repeats || k.touches(in_plane))));
        let on_canvas = plane.placed.shows(self.size, at, at)?;
        self.engine.retain(|k| !k.is_view_of(id) || !k.touches(on_canvas));
        let dirty = on_canvas.grow(dirty::spread(&self.layers, id)?, self.canvas(0));
        let program = &self.program;
        self.engine.retain(|k| match k {
            Key::Below { scope, step, .. } => !k.touches(dirty) || !program.depends(*scope, *step, id),
            Key::View { .. } | Key::Copy { .. } | Key::Tile { .. } => true,
        });
        Some(dirty)
    }

    /// The canvas at `level`: 1/2^level of its size, rounded up.
    fn canvas(&self, level: u8) -> Rect {
        Rect::new(0, 0, self.size.0.div_ceil(1 << level), self.size.1.div_ceil(1 << level))
    }

    /// Composites tile (tx, ty) of the canvas at `level` into `out`: straight RGBA at the document's
    /// depth, transparent black past the canvas edge. `out` has the size of a pixel tile.
    ///
    /// Above level 0 the layers are shrunk first and composited after, so the result can differ a
    /// little from a shrunk full-size picture where neighbouring pixels differ a lot.
    ///
    /// Fails only on a GPU, and then for good; `out` is undefined.
    pub fn render_tile(&self, level: u8, (tx, ty): (u32, u32), out: &mut [u8]) -> Result<(), Lost> {
        self.start_render(out);
        match &self.engine {
            Engine::Cpu(cache) => render::tile(self, &Cpu, cache, level, (tx, ty), out),
            #[cfg(feature = "wgpu")]
            Engine::Gpu(gpu, cache, _) => render::tile(self, &gpu::Recorder::new(gpu), cache, level, (tx, ty), out),
        }
    }

    /// The same on the CPU, also if the document is on a GPU. A few tiles at a time come back sooner that
    /// way: a trip to a GPU can wait for what else it draws. The pixels may differ as they do between the two.
    pub fn render_tile_near(&self, level: u8, (tx, ty): (u32, u32), out: &mut [u8]) -> Result<(), Lost> {
        self.start_render(out);
        let cache = match &self.engine {
            Engine::Cpu(cache) => cache,
            #[cfg(feature = "wgpu")]
            Engine::Gpu(_, _, near) => near,
        };
        render::tile(self, &Cpu, cache, level, (tx, ty), out)
    }

    fn start_render(&self, out: &[u8]) {
        assert_eq!(out.len(), PlaneId::Pixels(0).tile_bytes(self.depth), "a buffer of the wrong size");
        self.edits.rendered.store(true, Ordering::Relaxed);
    }
}

#[cfg(all(test, feature = "wgpu"))]
mod compare;
#[cfg(test)]
mod gegl;
#[cfg(test)]
mod tests;
