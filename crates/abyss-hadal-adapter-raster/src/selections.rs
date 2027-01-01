// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Selections of the open documents, and fills. Both run on the CPU, whatever device composites: a selection
//! is the same everywhere, and a fill goes into the layer's tiles, which are in the CPU's memory.

use crate::convert;
use crate::documents::{Doc, Documents, rect, write};
use crate::strokes::{Ended, on_canvas};
use abyss_hadal_port_raster::{Area, FillPaint, LayerId, Plane, SelectStep, TILE, check_canvas_tile, check_fill, selection_tile_bytes};
use brush_model::Mode;
use port_harness::PortError;
use raster_engine::selection::{Cover, Onto, Selection, filled, in_parallel};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type Tiles = Vec<(u32, u32)>;

fn no_selection() -> PortError {
    PortError::InvalidRequest("the document has no selection".into())
}

impl Doc {
    fn size(&self) -> (u32, u32) {
        (self.spec.width, self.spec.height)
    }

    fn all(&self) -> Selection {
        Selection::all(self.size(), convert::depth(self.spec.depth))
    }
}

/// Calls `report` at most once a second, however often it is called itself.
pub fn now_and_then(report: impl Fn() + Sync) -> impl Fn() + Sync {
    let last = Mutex::new(Instant::now());
    move || {
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed() >= Duration::from_secs(1) {
            *last = Instant::now();
            report();
        }
    }
}

/// Whether a step can take many seconds on a large canvas, so that others should not wait for all of it.
pub fn is_long(step: &SelectStep) -> bool {
    match step {
        SelectStep::Feather(r) | SelectStep::Grow(r) | SelectStep::Shrink(r) => *r > 100,
        SelectStep::Area { area: Area::Polygon(corners), .. } => corners.len() > 4096,
        _ => false,
    }
}

impl Documents {
    /// Returns the tiles that are selected whole, and in part. Calls `going` while it works.
    pub fn select(&self, id: u64, step: &SelectStep, threads: usize, going: &(dyn Fn() + Sync)) -> Result<(Tiles, Tiles), PortError> {
        step.validate()?;
        let doc = self.get(id)?;
        let doc = &mut *write(&doc);
        doc.check_not_painting()?;
        let next = match convert::select(step) {
            None => None,
            Some(by) => {
                let all;
                let (now, held) = match &doc.selection {
                    Some(s) => (s, s.bytes()),
                    None => {
                        all = doc.all();
                        (&all, 0)
                    }
                };
                let next = now.changed_with(&by, threads, going);
                // The old one makes room for it.
                self.check_room(next.bytes().saturating_sub(held) as usize)?;
                Some(next)
            }
        };
        let tiles = next.as_ref().map(Selection::tiles).unwrap_or_default();
        doc.selection = next;
        doc.count();
        Ok(tiles)
    }

    /// `tile`: at least as long as a tile of a selection.
    pub fn write_selection(&self, id: u64, at: (u32, u32), tile: Option<&[u8]>) -> Result<(), PortError> {
        let doc = self.get(id)?;
        let doc = &mut *write(&doc);
        doc.check_not_painting()?;
        check_canvas_tile(doc.size(), 0, at)?;
        let bytes = selection_tile_bytes(doc.spec.depth);
        let tile = tile.map(|t| t.get(..bytes).ok_or_else(too_small)).transpose()?;
        let selection = doc.selection.as_mut().ok_or_else(no_selection)?;
        if let Err(more) = selection.write_tile(at, tile, self.room()) {
            self.check_room(more)?;
        }
        doc.count();
        Ok(())
    }

    /// `out`: at least as long as a tile of a selection. Returns whether anything in it is selected.
    pub fn read_selection(&self, id: u64, at: (u32, u32), out: &mut [u8]) -> Result<bool, PortError> {
        let doc = self.get(id)?;
        let doc = doc.read().unwrap_or_else(|e| e.into_inner());
        doc.check_not_painting()?;
        check_canvas_tile(doc.size(), 0, at)?;
        let out = out.get_mut(..selection_tile_bytes(doc.spec.depth)).ok_or_else(too_small)?;
        Ok(doc.selection.as_ref().ok_or_else(no_selection)?.read_tile(at, out))
    }

    /// Calls `going` while it works.
    pub fn fill(
        &self,
        id: u64,
        layer: LayerId,
        plane: Plane,
        paint: &FillPaint,
        threads: usize,
        going: &(dyn Fn() + Sync),
    ) -> Result<Ended, PortError> {
        let doc = self.get(id)?;
        let doc = &mut *write(&doc);
        doc.check_not_painting()?;
        check_fill(&doc.graph, doc.spec.depth, layer, plane, paint)?;
        let on = doc.graph.layer(layer).ok_or_else(|| PortError::InvalidRequest(format!("no {layer:?}")))?;
        let (offset, outside) = (on.offset(plane).unwrap_or_default(), on.outside(plane));
        let onto = match paint.mode {
            Mode::Paint => Onto::Over,
            Mode::Behind => Onto::Behind,
            Mode::Inside => Onto::Inside,
            Mode::Erase => Onto::Erase,
        };
        let all;
        let selection = match &doc.selection {
            Some(s) => s,
            // Not past the canvas either.
            None => {
                all = doc.all();
                &all
            }
        };
        // The plane's tiles on the canvas.
        let edge = TILE as i32;
        let most = brush_engine::MAX_TILE_POSITION;
        let span = |offset: i32, size: u32| (-offset).div_euclid(edge).max(-most)..=(size as i32 - 1 - offset).div_euclid(edge).min(most);
        let (xs, ys) = (span(offset[0], doc.spec.width), span(offset[1], doc.spec.height));
        let (id, depth) = (convert::plane(layer, plane), convert::depth(doc.spec.depth));
        let tiles: Vec<_> = ys.flat_map(|ty| xs.clone().map(move |tx| (tx, ty))).collect();
        // Nothing is there to keep the shape of, or to take away.
        let skips = outside.is_none() && matches!(onto, Onto::Inside | Onto::Erase);
        // What the layer may grow by, before any of it is made.
        let covered = |at: &&(i32, i32)| selection.cover(on_canvas(offset, **at)) != Cover::Nothing;
        let new = if skips { 0 } else { tiles.iter().filter(|at| doc.engine.tile(id, **at).is_none()).filter(covered).count() };
        self.check_room(new * plane.tile_bytes(doc.spec.depth))?;
        let (mut dirty, mut changed) = (vec![], vec![]);
        // Not all at once: until they are written, they take memory that nobody counts.
        for some in tiles.chunks(4 * threads.max(1)) {
            let painted = in_parallel(some, threads, |at| {
                let before = doc.engine.tile(id, *at);
                if before.is_none() && skips {
                    return None;
                }
                let cover = selection.cover(on_canvas(offset, *at));
                filled(depth, before, outside, (paint.color, paint.opacity), onto, &cover).map(|px| (*at, px))
            });
            for (at, px) in painted.into_iter().flatten() {
                dirty.extend(doc.engine.write_tile(id, at, Some(&px)).into_iter().map(rect));
                changed.push(at);
            }
            going();
        }
        doc.count();
        Ok((dirty, changed))
    }
}

fn too_small() -> PortError {
    PortError::InvalidRequest("the lease is too small for a tile".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use abyss_hadal_port_raster::{ColorSpace, Content, Depth, DocSpec, Graph, Layer};
    use std::sync::atomic::Ordering;

    #[test]
    fn a_selection_counts_against_the_limit() {
        let tile = selection_tile_bytes(Depth::U8) as u64;
        let docs = Documents::with_limit(4 * tile);
        // Four tiles, each reaching past the canvas.
        let spec = |edge| DocSpec { width: edge, height: edge, depth: Depth::U8, color_space: ColorSpace::Srgb };
        let graph = Graph { layers: vec![Layer::new(LayerId(1), Content::pixels([0, 0]))] };
        docs.open(1, spec(300), graph.clone()).unwrap();
        let used = || docs.used.load(Ordering::Relaxed);
        docs.select(1, &SelectStep::All, 1, &|| {}).unwrap();
        docs.select(1, &SelectStep::Feather(3), 2, &|| {}).unwrap();
        assert_eq!(used(), 3 * tile, "the first is selected whole");
        let red = FillPaint { color: [1.0, 0.0, 0.0], opacity: 1.0, mode: Mode::Paint };
        assert!(matches!(docs.fill(1, LayerId(1), Plane::Pixels, &red, 2, &|| {}), Err(PortError::ResourceLimit(_))));
        docs.open(2, spec(700), graph).unwrap();
        assert!(matches!(docs.select(2, &SelectStep::All, 1, &|| {}), Err(PortError::ResourceLimit(_))));
        assert_eq!(used(), 3 * tile);
        docs.select(1, &SelectStep::Drop, 1, &|| {}).unwrap();
        assert_eq!(used(), 0);
        assert!(docs.write_selection(1, (0, 0), None).is_err(), "there is none");
    }
    #[test]
    fn near_the_limit_only_what_needs_memory_is_refused() {
        let tile = selection_tile_bytes(Depth::U8);
        let docs = Documents::with_limit(tile as u64);
        let spec = DocSpec { width: 512, height: 256, depth: Depth::U8, color_space: ColorSpace::Srgb };
        docs.open(1, spec, Graph { layers: vec![Layer::new(LayerId(1), Content::pixels([0, 0]))] }).unwrap();
        docs.select(1, &SelectStep::Nothing, 1, &|| {}).unwrap();
        docs.write_selection(1, (0, 0), Some(&vec![9; tile])).unwrap();
        docs.write_selection(1, (0, 0), Some(&vec![7; tile])).unwrap();
        assert!(matches!(docs.write_selection(1, (1, 0), Some(&vec![9; tile])), Err(PortError::ResourceLimit(_))));
        docs.write_selection(1, (1, 0), Some(&vec![255; tile])).unwrap();
        let fill = |mode| docs.fill(1, LayerId(1), Plane::Pixels, &FillPaint { color: [1.0; 3], opacity: 1.0, mode }, 2, &|| {});
        for mode in [Mode::Erase, Mode::Inside] {
            assert_eq!(fill(mode).unwrap(), (vec![], vec![]), "{mode:?} on an empty layer");
        }
        assert!(matches!(fill(Mode::Paint), Err(PortError::ResourceLimit(_))));
    }

    #[test]
    fn a_fill_far_out_makes_only_tiles_that_can_be_read() {
        let docs = Documents::with_limit(1 << 30);
        let spec = DocSpec { width: 512, height: 512, depth: Depth::U8, color_space: ColorSpace::Srgb };
        let far = abyss_hadal_port_raster::MAX_OFFSET;
        for (offset, at) in [(-far, far / 256), (far, -far / 256)] {
            docs.open(1, spec.clone(), Graph { layers: vec![Layer::new(LayerId(1), Content::pixels([offset, 0]))] }).unwrap();
            let red = FillPaint { color: [1.0, 0.0, 0.0], opacity: 1.0, mode: Mode::Paint };
            let (_, tiles) = docs.fill(1, LayerId(1), Plane::Pixels, &red, 2, &|| {}).unwrap();
            assert!(tiles.contains(&(at, 0)), "{tiles:?}");
            let mut out = vec![0; Plane::Pixels.tile_bytes(Depth::U8)];
            assert!(tiles.iter().all(|at| docs.read_tile(1, LayerId(1), Plane::Pixels, *at, &mut out).unwrap()));
        }
    }
}
