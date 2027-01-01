// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The open documents and the memory they may use.

use crate::convert;
use crate::strokes::OpenStroke;
use abyss_hadal_port_raster::{DocSpec, Graph, GraphDelta, LayerId, Plane, Rect, check_canvas_tile, check_tile_position};
use port_harness::PortError;
use raster_engine::gpu::Gpu;
use raster_engine::selection::Selection;
use raster_engine::{Document, Lost, PlaneId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

/// Layer tiles of all documents together. With [`CACHE_BYTES`] it has to stay well under the
/// manifests' `memory_mb`: past that an allocation fails and the adapter goes down.
const MAX_TILE_BYTES: u64 = 8 << 30;
/// What the engine may keep besides, shared out evenly.
const CACHE_BYTES: usize = 2 << 30;
/// The same on a GPU, whose memory other programs use too, and which holds copies of the tiles in use
/// there. A document that needs more is slower, not refused.
const GPU_CACHE_BYTES: usize = 1 << 30;

pub struct Documents {
    open: Mutex<HashMap<u64, Arc<RwLock<Doc>>>>,
    /// What new documents run on. `None`: the CPU.
    gpu: Mutex<Option<Arc<Gpu>>>,
    /// Hardware threads that small strokes may use although there is a GPU. 0: the user asked for that GPU.
    pub(crate) spare_threads: AtomicU32,
    /// The brush kernels on that GPU, from the first stroke on.
    pub(crate) brushes: Mutex<Option<Arc<brush_engine::gpu::Gpu>>>,
    pub(crate) used: Arc<AtomicU64>,
    pub(crate) max_tile_bytes: u64,
}

pub struct Doc {
    pub(crate) spec: DocSpec,
    pub(crate) graph: Graph,
    pub(crate) engine: Document,
    pub(crate) stroke: Option<OpenStroke>,
    /// `None`: everything can be painted.
    pub(crate) selection: Option<Selection>,
    /// This document's share of `used`.
    bytes: u64,
    used: Arc<AtomicU64>,
}

impl Drop for Doc {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

impl Default for Documents {
    fn default() -> Documents {
        Documents::with_limit(MAX_TILE_BYTES)
    }
}

impl Documents {
    pub fn with_limit(max_tile_bytes: u64) -> Documents {
        Documents {
            open: Mutex::default(),
            gpu: Mutex::default(),
            spare_threads: AtomicU32::new(0),
            brushes: Mutex::default(),
            used: Arc::default(),
            max_tile_bytes,
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Arc<RwLock<Doc>>>> {
        // Entries go in and out whole.
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn open(&self, id: u64, spec: DocSpec, graph: Graph) -> Result<(), PortError> {
        spec.validate()?;
        graph.validate()?;
        let (size, depth) = ((spec.width, spec.height), convert::depth(spec.depth));
        let mut engine = match self.gpu() {
            Some(gpu) => Document::on_gpu(gpu, size, depth, GPU_CACHE_BYTES),
            None => Document::new(size, depth, CACHE_BYTES),
        };
        engine.set_layers(convert::layers(&graph), &[]);
        let doc = Doc { spec, graph, engine, stroke: None, selection: None, bytes: 0, used: self.used.clone() };
        self.lock().insert(id, Arc::new(RwLock::new(doc)));
        self.share_cache();
        Ok(())
    }

    pub fn close(&self, id: u64) {
        let gone = self.lock().remove(&id);
        // Outside the lock: freeing a large document takes a while.
        drop(gone);
        self.share_cache();
    }

    pub fn gpu(&self) -> Option<Arc<Gpu>> {
        self.gpu.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Moves to a GPU, or to the CPU, and closes every document. `spare_threads`: those
    /// that small strokes may use although there is a GPU.
    pub fn move_to(&self, gpu: Option<Arc<Gpu>>, spare_threads: u32) {
        self.spare_threads.store(spare_threads, Ordering::Relaxed);
        *self.gpu.lock().unwrap_or_else(|e| e.into_inner()) = gpu;
        *self.brushes.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let gone = std::mem::take(&mut *self.lock());
        drop(gone);
    }

    fn share_cache(&self) {
        let docs: Vec<_> = self.lock().values().cloned().collect();
        let bytes = if self.gpu().is_some() { GPU_CACHE_BYTES } else { CACHE_BYTES };
        for doc in &docs {
            write(doc).engine.set_cache_bytes(bytes / docs.len());
        }
    }

    pub fn get(&self, id: u64) -> Result<Arc<RwLock<Doc>>, PortError> {
        let doc = self.lock().get(&id).cloned();
        doc.ok_or_else(|| PortError::InvalidRequest(format!("unknown document {id} (closed, or the adapter restarted since)")))
    }

    pub fn apply(&self, id: u64, deltas: &[GraphDelta]) -> Result<Vec<Rect>, PortError> {
        let doc = self.get(id)?;
        let doc = &mut *write(&doc);
        doc.check_not_painting()?;
        let graph = doc.graph.applied(deltas)?;
        let touched: Vec<u64> = deltas
            .iter()
            .map(|d| match d {
                GraphDelta::Set(layer) | GraphDelta::Place { layer, .. } => layer.id.0,
                GraphDelta::Remove(id) => id.0,
            })
            .collect();
        let dirty = doc.engine.set_layers(convert::layers(&graph), &touched);
        doc.graph = graph;
        doc.count();
        Ok(dirty.into_iter().map(rect).collect())
    }

    /// `tile`: at least as long as a tile of the plane.
    pub fn write_tile(&self, id: u64, layer: LayerId, plane: Plane, at: (i32, i32), tile: Option<&[u8]>) -> Result<Vec<Rect>, PortError> {
        check_tile_position(at.0, at.1)?;
        let doc = self.get(id)?;
        let doc = &mut *write(&doc);
        doc.check_not_painting()?;
        if !doc.graph.has_plane(layer, plane) {
            return Err(PortError::InvalidRequest(format!("{layer:?} has no {plane:?} plane")));
        }
        let bytes = plane.tile_bytes(doc.spec.depth);
        let short = || PortError::InvalidRequest("the lease is too small for a tile".into());
        let tile = tile.map(|t| t.get(..bytes).ok_or_else(short)).transpose()?;
        self.check_room(tile.map_or(0, <[u8]>::len))?;
        let id: PlaneId = convert::plane(layer, plane);
        let dirty = doc.engine.write_tile(id, at, tile);
        doc.count();
        Ok(dirty.into_iter().map(rect).collect())
    }

    /// How many more bytes of tiles fit.
    pub(crate) fn room(&self) -> usize {
        usize::try_from(self.max_tile_bytes.saturating_sub(self.used.load(Ordering::Relaxed))).unwrap_or(usize::MAX)
    }

    /// Refuses what needs more than is left for tiles.
    pub(crate) fn check_room(&self, bytes: usize) -> Result<(), PortError> {
        let used = self.used.load(Ordering::Relaxed);
        if bytes > 0 && used + bytes as u64 > self.max_tile_bytes {
            return Err(PortError::ResourceLimit(format!(
                "the open documents have {used} bytes of tiles, the limit is {}",
                self.max_tile_bytes
            )));
        }
        Ok(())
    }

    /// The outer error is the request's, the inner one the GPU's.
    pub fn render_tile(&self, id: u64, level: u8, at: (u32, u32), out: &mut [u8]) -> Result<Result<(), Lost>, PortError> {
        let doc = self.get(id)?;
        let doc = doc.read().unwrap_or_else(|e| e.into_inner());
        check_canvas_tile((doc.spec.width, doc.spec.height), level, at)?;
        let out = out.get_mut(..Plane::Pixels.tile_bytes(doc.spec.depth));
        let out = out.ok_or_else(|| PortError::InvalidRequest("the lease is too small for a tile".into()))?;
        Ok(if doc.is_near() { doc.engine.render_tile_near(level, at, out) } else { doc.engine.render_tile(level, at, out) })
    }
}

impl Doc {
    pub(crate) fn check_not_painting(&self) -> Result<(), PortError> {
        if self.stroke.is_some() { Err(PortError::InvalidRequest("a stroke is open".into())) } else { Ok(()) }
    }

    /// Brings the shared count up to date.
    pub(crate) fn count(&mut self) {
        let now = self.engine.tile_bytes()
            + self.stroke.as_ref().map_or(0, OpenStroke::bytes)
            + self.selection.as_ref().map_or(0, Selection::bytes);
        self.used.fetch_add(now, Ordering::Relaxed);
        self.used.fetch_sub(self.bytes, Ordering::Relaxed);
        self.bytes = now;
    }
}

pub(crate) fn write(doc: &RwLock<Doc>) -> std::sync::RwLockWriteGuard<'_, Doc> {
    doc.write().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn rect(r: raster_engine::Rect) -> Rect {
    [r.x0, r.y0, r.x1, r.y1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use abyss_hadal_port_raster::{ColorSpace, Content, Depth, Layer};

    #[test]
    fn tiles_count_against_the_limit_until_they_are_gone() {
        let tile = vec![255; Plane::Pixels.tile_bytes(Depth::U8)];
        let docs = Documents::with_limit(2 * tile.len() as u64);
        let spec = DocSpec { width: 900, height: 900, depth: Depth::U8, color_space: ColorSpace::Srgb };
        let layer = Layer::new(LayerId(1), Content::pixels([0, 0]));
        let graph = Graph { layers: vec![layer] };
        docs.open(1, spec.clone(), graph.clone()).unwrap();
        docs.open(2, spec, graph).unwrap();
        let put = |doc, tx, tile: Option<&[u8]>| docs.write_tile(doc, LayerId(1), Plane::Pixels, (tx, 0), tile);
        put(1, 0, Some(&tile)).unwrap();
        put(2, 0, Some(&tile)).unwrap();
        assert!(matches!(put(2, 1, Some(&tile)), Err(PortError::ResourceLimit(_))));
        put(1, 0, None).unwrap();
        put(2, 1, Some(&tile)).unwrap();
        docs.close(2);
        put(1, 0, Some(&tile)).unwrap();
        docs.apply(1, &[GraphDelta::Remove(LayerId(1))]).unwrap();
        assert_eq!(docs.used.load(Ordering::Relaxed), 0);
    }
}
