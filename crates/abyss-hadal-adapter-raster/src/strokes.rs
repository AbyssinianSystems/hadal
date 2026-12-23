// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Strokes on the open documents. `brush-engine` works out the tiles; they go straight into the layer, so
//! a stroke shows through the layers above it as it is painted.

use crate::convert;
use crate::documents::{Doc, Documents, rect, write};
use abyss_hadal_port_raster::{LayerId, MAX_OFFSET, Plane, Rect, TILE, check_stroke, check_tile_position};
use brush_engine::{Device, Error, Image, Painted, Stroke, Target};
use brush_model::{Point, Setup};
use port_harness::PortError;
use raster_engine::{Document, Lost, PlaneId};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// A document and the stroke on it.
type Which = (u64, u64);

pub struct OpenStroke {
    id: u64,
    stroke: Stroke,
    plane: PlaneId,
    painted: BTreeSet<(i32, i32)>,
}

// What a stroke paints can be written back as a tile.
const _: () = assert!(brush_engine::MAX_TILE_POSITION == MAX_OFFSET / TILE as i32);

/// The outer error is the request's, the inner one the GPU's.
type Done<T> = Result<Result<T, Lost>, PortError>;

/// What a stroke changed: canvas pixels since the last answer, and every tile of its plane.
type Ended = (Vec<Rect>, Vec<(i32, i32)>);

impl OpenStroke {
    pub fn bytes(&self) -> u64 {
        (self.stroke.tiles() * self.stroke.bytes_per_tile()) as u64
    }
}

fn no_stroke() -> PortError {
    PortError::InvalidRequest("no such stroke is open".into())
}

impl Documents {
    pub fn begin_stroke(&self, (doc, id): Which, layer: LayerId, plane: Plane, setup: &Setup, images: [Option<Image>; 3]) -> Done<()> {
        let device = match self.brush_device() {
            Ok(device) => device,
            Err(lost) => return Ok(Err(lost)),
        };
        let doc = self.get(doc)?;
        let doc = &mut *write(&doc);
        doc.check_not_painting()?;
        check_stroke(&doc.graph, layer, plane, setup, images.each_ref().map(|i| i.as_ref().map(Image::size)))?;
        let on = doc.graph.layer(layer).ok_or_else(|| PortError::InvalidRequest(format!("no {layer:?}")))?;
        let target = Target {
            size: (doc.spec.width, doc.spec.height),
            offset: on.offset(plane).unwrap_or_default(),
            depth: convert::depth(doc.spec.depth),
            outside: on.outside(plane),
        };
        match Stroke::new(&device, target, setup, images) {
            Ok(stroke) => {
                doc.stroke = Some(OpenStroke { id, stroke, plane: convert::plane(layer, plane), painted: BTreeSet::new() });
                Ok(Ok(()))
            }
            Err(Error::Lost(lost)) => Ok(Err(lost)),
            Err(e) => Err(PortError::InvalidRequest(e.to_string())),
        }
    }

    pub fn add_to_stroke(&self, (id, stroke): Which, points: &[Point], threads: usize) -> Done<Vec<Rect>> {
        let doc = self.get(id)?;
        self.go_on(&mut write(&doc), stroke, threads, |stroke, engine, plane| stroke.add(points, |at| engine.tile(plane, at)))
    }

    /// Also returns every tile the stroke changed.
    pub fn end_stroke(&self, (id, stroke): Which, threads: usize) -> Done<Ended> {
        let doc = self.get(id)?;
        let doc = &mut *write(&doc);
        let done = self.go_on(doc, stroke, threads, |stroke, engine, plane| stroke.finish(|at| engine.tile(plane, at)))?;
        let painted = doc.stroke.take().map(|s| s.painted).unwrap_or_default();
        doc.count();
        Ok(done.map(|dirty| (dirty, painted.into_iter().collect())))
    }

    pub fn cancel_stroke(&self, (id, stroke): Which) -> Result<Vec<Rect>, PortError> {
        let doc = self.get(id)?;
        let doc = &mut *write(&doc);
        let stroke = doc.take_stroke(stroke)?;
        Ok(doc.take_back(stroke))
    }

    /// Paints with `f`, and puts what comes out into the layer.
    fn go_on(
        &self,
        doc: &mut Doc,
        id: u64,
        threads: usize,
        f: impl FnOnce(&mut Stroke, &Document, PlaneId) -> Result<Vec<Painted>, Error>,
    ) -> Done<Vec<Rect>> {
        let mut open = doc.take_stroke(id)?;
        // Each tile may also be new to the layer, which then holds it once more.
        let each = open.stroke.bytes_per_tile() * 4 / 3;
        let left = self.max_tile_bytes.saturating_sub(self.used.load(Ordering::Relaxed));
        open.stroke.set_max_tiles(open.stroke.tiles() + usize::try_from(left).unwrap_or(usize::MAX) / each);
        open.stroke.set_threads(threads);
        match f(&mut open.stroke, &doc.engine, open.plane) {
            Ok(tiles) => {
                let mut dirty = vec![];
                for (at, px) in tiles {
                    dirty.extend(doc.engine.write_tile(open.plane, at, Some(&px)).into_iter().map(rect));
                    open.painted.insert(at);
                }
                doc.stroke = Some(open);
                doc.count();
                Ok(Ok(dirty))
            }
            Err(Error::Invalid(why)) => {
                doc.stroke = Some(open);
                Err(PortError::InvalidRequest(why))
            }
            Err(e @ Error::TooLong) => {
                doc.take_back(open);
                Err(PortError::ResourceLimit(e.to_string()))
            }
            Err(Error::Lost(lost)) => Ok(Err(lost)),
        }
    }

    /// `out`: at least as long as a tile of the plane. Returns whether there is such a tile.
    pub fn read_tile(&self, id: u64, layer: LayerId, plane: Plane, at: (i32, i32), out: &mut [u8]) -> Result<bool, PortError> {
        check_tile_position(at.0, at.1)?;
        let doc = self.get(id)?;
        let doc = doc.read().unwrap_or_else(|e| e.into_inner());
        if !doc.graph.has_plane(layer, plane) {
            return Err(PortError::InvalidRequest(format!("{layer:?} has no {plane:?} plane")));
        }
        let Some(tile) = doc.engine.tile(convert::plane(layer, plane), at) else { return Ok(false) };
        let out = out.get_mut(..tile.len()).ok_or_else(|| PortError::InvalidRequest("the lease is too small for a tile".into()))?;
        out.copy_from_slice(tile);
        Ok(true)
    }

    fn brush_device(&self) -> Result<Device, Lost> {
        // `add_to_stroke` says how many threads each time.
        let Some(gpu) = self.gpu() else { return Ok(Device::Cpu { threads: 1 }) };
        let mut brushes = self.brushes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ready) = brushes.as_ref().filter(|b| b.is_on(&gpu)) {
            return Ok(Device::Gpu(ready.clone()));
        }
        let ready = brush_engine::gpu::Gpu::new(gpu)?;
        *brushes = Some(Arc::clone(&ready));
        Ok(Device::Gpu(ready))
    }
}

impl Doc {
    fn take_stroke(&mut self, id: u64) -> Result<OpenStroke, PortError> {
        self.stroke.take_if(|s| s.id == id).ok_or_else(no_stroke)
    }

    /// Leaves the layer as it was before the stroke.
    fn take_back(&mut self, open: OpenStroke) -> Vec<Rect> {
        let mut dirty = vec![];
        for (at, before) in open.stroke.before().filter(|(at, _)| open.painted.contains(at)) {
            dirty.extend(self.engine.write_tile(open.plane, at, before.as_deref()).into_iter().map(rect));
        }
        self.count();
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use abyss_hadal_port_raster::{ColorSpace, Content, Depth, DocSpec, Graph, GraphDelta, Layer};
    use brush_model::{Brush, Setting};

    /// Along the canvas, over four tiles.
    const POINTS: fn() -> [Point; 2] = || [Point::new(10.0, 50.0, 0.0), Point::new(1040.0, 50.0, 8.0)];

    fn open(limit: u64) -> Documents {
        let docs = Documents::with_limit(limit);
        let spec = DocSpec { width: 1024, height: 256, depth: Depth::U8, color_space: ColorSpace::Srgb };
        docs.open(1, spec, Graph { layers: vec![Layer::new(LayerId(1), Content::Pixels { offset: [0, 0] })] }).unwrap();
        docs.write_tile(1, LayerId(1), Plane::Pixels, (0, 0), Some(&vec![200; Plane::Pixels.tile_bytes(Depth::U8)])).unwrap();
        let brush = Brush::default().with(Setting::Size, 40.0);
        docs.begin_stroke((1, 7), LayerId(1), Plane::Pixels, &Setup { brush, ..Setup::default() }, [None, None, None]).unwrap().unwrap();
        docs
    }

    #[test]
    fn a_stroke_counts_against_the_limit_and_ends_there() {
        let tile = Plane::Pixels.tile_bytes(Depth::U8) as u64;
        let docs = open(1 << 30);
        assert_eq!(docs.add_to_stroke((1, 7), &POINTS(), 2).unwrap().unwrap().len(), 3, "the last piece waits");
        assert_eq!(docs.used.load(Ordering::Relaxed), 3 * tile + 3 * 7 * tile);
        let (_, tiles) = docs.end_stroke((1, 7), 2).unwrap().unwrap();
        assert_eq!(tiles, [(0, 0), (1, 0), (2, 0), (3, 0)]);
        assert_eq!(docs.used.load(Ordering::Relaxed), 4 * tile);

        let docs = open(20 * tile);
        assert!(matches!(docs.add_to_stroke((1, 7), &POINTS(), 2), Err(PortError::ResourceLimit(_))));
        assert_eq!(docs.used.load(Ordering::Relaxed), tile);
        assert!(matches!(docs.end_stroke((1, 7), 2), Err(PortError::InvalidRequest(_))), "it is over");
        docs.apply(1, &[GraphDelta::Remove(LayerId(1))]).unwrap();
    }

    #[test]
    fn a_refused_point_leaves_the_stroke_open() {
        let docs = open(1 << 30);
        let bad = Point { pressure: 2.0, ..POINTS()[0] };
        assert!(matches!(docs.add_to_stroke((1, 7), &[POINTS()[0], bad], 1), Err(PortError::InvalidRequest(_))));
        assert!(docs.add_to_stroke((1, 6), &POINTS(), 1).is_err(), "a late request of another stroke");
        docs.add_to_stroke((1, 7), &POINTS(), 1).unwrap().unwrap();
        assert_eq!(docs.cancel_stroke((1, 7)).unwrap().len(), 3);
        assert_eq!(docs.used.load(Ordering::Relaxed), Plane::Pixels.tile_bytes(Depth::U8) as u64);
    }
}
