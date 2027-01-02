// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Strokes on the open documents. `brush-engine` works out the tiles; they go straight into the layer, so
//! a stroke shows through the layers above it as it is painted.

use crate::convert;
use crate::documents::{Doc, Documents, rect, write};
use abyss_hadal_port_raster::{Graph, Layer, LayerId, MAX_OFFSET, Plane, Rect, TILE, check_stroke, check_tile_position};
use brush_engine::{Device, Error, Image, Painted, Stroke, Target};
use brush_model::{Join, Point, Setting, Setup};
use port_harness::PortError;
use raster_engine::selection::{Cover, Selection, in_parallel, keep_unselected};
use raster_engine::{Document, Lost, PlaneId};
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// A document and the stroke on it.
type Which = (u64, u64);

pub struct OpenStroke {
    id: u64,
    stroke: Stroke,
    plane: PlaneId,
    offset: [i32; 2],
    /// What counts where the plane has no tile, if it is a mask.
    outside: Option<f32>,
    painted: BTreeSet<(i32, i32)>,
    /// It runs on the CPU, and what it paints is composited there.
    near: bool,
}

// What a stroke paints can be written back as a tile.
const _: () = assert!(brush_engine::MAX_TILE_POSITION == MAX_OFFSET / TILE as i32);

/// The outer error is the request's, the inner one the GPU's.
type Done<T> = Result<Result<T, Lost>, PortError>;

/// What a stroke changed: canvas pixels since the last answer, and every tile of its plane.
pub(crate) type Ended = (Vec<Rect>, Vec<(i32, i32)>);

impl OpenStroke {
    pub fn bytes(&self) -> u64 {
        (self.stroke.tiles() * self.stroke.bytes_per_tile()) as u64
    }

    /// What of the painted tiles is selected, mixed with what was there.
    fn selected(&self, tiles: Vec<Painted>, selection: &Selection, depth: raster_engine::Depth, threads: usize) -> Vec<Painted> {
        let tiles: Vec<_> = tiles.into_iter().map(|(at, px)| (at, Mutex::new(px))).collect();
        let kept = in_parallel(&tiles, threads, |(at, px)| {
            let cover = selection.cover(on_canvas(self.offset, *at));
            if cover == Cover::Nothing {
                return None;
            }
            // Each is taken once.
            let mut px = std::mem::take(&mut *px.lock().unwrap_or_else(|e| e.into_inner()));
            if let Cover::Partly(cover) = cover {
                keep_unselected(depth, self.stroke.tile_before(*at), self.outside, &mut px, &cover);
            }
            Some((*at, px))
        });
        kept.into_iter().flatten().collect()
    }
}

/// The largest brush whose strokes the CPU paints for a GPU, in pixels.
const NEAR_SIZE: f32 = 500.0;
/// The most dab pixels it paints for each pixel the stroke is long. Grain and wet pigment, the slowest,
/// then take about half a frame at 6000 px/s.
const NEAR_WORK: f32 = 5000.0;
/// The fewest hardware threads for that,
const NEAR_THREADS: u32 = 8;
/// and the most layers.
const NEAR_LAYERS: usize = 10;

/// Whether the CPU keeps up with a stroke, so that it need not wait for a GPU that also draws the window
/// (`docs/raster-engine.md`, "Small strokes on the CPU"). It goes by the brush, the layers and the
/// machine, never by a timing: a stroke that is painted again takes the same way.
fn is_small(setup: &Setup, graph: &Graph, threads: u32) -> bool {
    let light = |l: &Layer| l.spreading() == 0 && l.planes().all(|p| !l.is_resampled(p));
    // Drives multiply, and a curve is highest and lowest at one of its points.
    let driven = |s: Setting, pick: fn(f32, f32) -> f32| {
        let ends = setup.brush.drives.iter().filter(|d| d.setting == s).map(|d| d.curve.0.iter().map(|p| p[1]).reduce(pick).unwrap_or(1.0));
        ends.fold(setup.brush.get(s), |v, end| v * end).clamp(s.info().min, s.info().max)
    };
    let (size, count) = (driven(Setting::Size, f32::max), driven(Setting::Count, f32::max).round());
    let step = (size * driven(Setting::Spacing, f32::min)).max(0.5);
    // A second tip that lightens can reach past the first.
    let second = setup.brush.second_tip.as_ref().filter(|t| t.join == Join::Lighten);
    let width = size * second.map_or(1.0, |t| (t.size + 2.0 * t.scatter).max(1.0));
    let copies = setup.symmetry.sectors as f32 * if setup.symmetry.mirrored { 2.0 } else { 1.0 };
    threads >= NEAR_THREADS
        && width <= NEAR_SIZE
        && copies * count * width * width / step <= NEAR_WORK
        && graph.layers.iter().filter(|l| l.visible).count() <= NEAR_LAYERS
        && graph.layers.iter().all(|l| !l.visible || light(l))
}

/// Where the first pixel of a plane's tile is on the canvas.
pub(crate) fn on_canvas(offset: [i32; 2], (tx, ty): (i32, i32)) -> [i64; 2] {
    [(offset[0], tx), (offset[1], ty)].map(|(offset, t)| i64::from(offset) + i64::from(t) * i64::from(TILE))
}

fn no_stroke() -> PortError {
    PortError::InvalidRequest("no such stroke is open".into())
}

impl Documents {
    pub fn begin_stroke(&self, (doc, id): Which, layer: LayerId, plane: Plane, setup: &Setup, images: [Option<Image>; 3]) -> Done<()> {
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
        let near = is_small(setup, &doc.graph, self.spare_threads.load(Ordering::Relaxed));
        // `add_to_stroke` says how many threads each time.
        let device = if near { Ok(Device::Cpu { threads: 1 }) } else { self.brush_device() };
        let device = match device {
            Ok(device) => device,
            Err(lost) => return Ok(Err(lost)),
        };
        match Stroke::new(&device, target, setup, images) {
            Ok(stroke) => {
                let (Target { offset, outside, .. }, plane) = (target, convert::plane(layer, plane));
                doc.stroke = Some(OpenStroke { id, stroke, plane, offset, outside, painted: BTreeSet::new(), near });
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
        open.stroke.set_max_tiles(open.stroke.tiles() + self.room() / each);
        open.stroke.set_threads(threads);
        match f(&mut open.stroke, &doc.engine, open.plane) {
            Ok(tiles) => {
                let tiles = match &doc.selection {
                    Some(selection) => open.selected(tiles, selection, convert::depth(doc.spec.depth), threads),
                    None => tiles,
                };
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
    /// Whether tiles are composited on the CPU although the document is on a GPU.
    pub(crate) fn is_near(&self) -> bool {
        self.stroke.as_ref().is_some_and(|s| s.near)
    }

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
    use abyss_hadal_port_raster::{ColorSpace, Content, Depth, DocSpec, Graph, GraphDelta, Layer, Op};
    use brush_model::{Brush, Curve, Input, SecondTip, Symmetry};

    /// Along the canvas, over four tiles.
    const POINTS: fn() -> [Point; 2] = || [Point::new(10.0, 50.0, 0.0), Point::new(1040.0, 50.0, 8.0)];

    fn open(limit: u64) -> Documents {
        let docs = Documents::with_limit(limit);
        fill(&docs);
        begin(&docs);
        docs
    }

    fn fill(docs: &Documents) {
        let spec = DocSpec { width: 1024, height: 256, depth: Depth::U8, color_space: ColorSpace::Srgb };
        docs.open(1, spec, Graph { layers: vec![Layer::new(LayerId(1), Content::pixels([0, 0]))] }).unwrap();
        docs.write_tile(1, LayerId(1), Plane::Pixels, (0, 0), Some(&vec![200; Plane::Pixels.tile_bytes(Depth::U8)])).unwrap();
    }

    fn begin(docs: &Documents) {
        let brush = Brush::default().with(Setting::Size, 40.0);
        docs.begin_stroke((1, 7), LayerId(1), Plane::Pixels, &Setup { brush, ..Setup::default() }, [None, None, None]).unwrap().unwrap();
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
    fn only_a_small_stroke_on_a_fast_machine_stays_on_the_cpu() {
        let setup = |size| Setup { brush: Brush::default().with(Setting::Size, size), ..Setup::default() };
        let layers = |n| Graph { layers: (1..=n).map(|id| Layer::new(LayerId(id), Content::pixels([0, 0]))).collect() };
        assert!(is_small(&setup(NEAR_SIZE), &layers(10), 8));
        assert!(!is_small(&setup(NEAR_SIZE + 1.0), &layers(10), 8));
        assert!(!is_small(&setup(NEAR_SIZE), &layers(11), 8));
        assert!(!is_small(&setup(NEAR_SIZE), &layers(10), 7));

        let brush = |b: Brush| Setup { brush: b, ..Setup::default() };
        let dense = Brush::default().with(Setting::Size, 250.0).with(Setting::Spacing, 0.02);
        assert!(!is_small(&brush(dense), &layers(1), 8), "dense dabs");
        let base = || Brush::default().with(Setting::Size, 400.0);
        assert!(!is_small(&brush(base().with(Setting::Count, 3.0)), &layers(1), 8), "many dabs");
        let second = |size| Some(SecondTip { size, scatter: 0.0, join: Join::Lighten, ..SecondTip::default() });
        assert!(is_small(&brush(Brush { second_tip: second(1.1), ..base() }), &layers(1), 8));
        assert!(!is_small(&brush(Brush { second_tip: second(1.3), ..base() }), &layers(1), 8), "a wide second tip");
        let copied = |sectors, mirrored| Setup { symmetry: Symmetry { sectors, mirrored, ..Symmetry::default() }, ..setup(250.0) };
        assert!(is_small(&copied(1, true), &layers(1), 8));
        assert!(!is_small(&copied(2, true), &layers(1), 8), "many copies");
        let drive = |s, from, to| base().driven(s, Input::Pressure, 1.0, Curve(vec![[0.0, from], [1.0, to]]));
        assert!(is_small(&brush(drive(Setting::Size, 0.0, 1.0)), &layers(1), 8));
        assert!(!is_small(&brush(drive(Setting::Size, 0.0, 2.0)), &layers(1), 8), "grows past the limit");
        assert!(!is_small(&brush(drive(Setting::Spacing, 0.1, 1.0)), &layers(1), 8), "gets dense");

        let mut blurred = layers(2);
        blurred.layers.push(Layer::new(LayerId(3), Content::Adjustment(Op::BoxBlur { radius: 5 })));
        assert!(!is_small(&setup(20.0), &blurred, 8));
        blurred.layers[2].visible = false;
        assert!(is_small(&setup(20.0), &blurred, 8), "a hidden layer costs nothing");

        let mut repeated = layers(1);
        repeated.layers[0].content = Content::Pixels { offset: [0, 0], transform: None, repeat: Some([64, 64]) };
        assert!(!is_small(&setup(20.0), &repeated, 8));
    }

    /// Paints with each way of choosing the device; a stroke may only differ by what a GPU may.
    #[test]
    fn a_small_stroke_looks_the_same_wherever_it_runs() {
        let (_, gpu) = crate::devices::start(&port_harness::device::DeviceChoice::Auto, true).unwrap();
        let Some(gpu) = gpu else { return eprintln!("skipped: no GPU") };
        let picture = |gpu: Option<Arc<raster_engine::gpu::Gpu>>, spare_threads| {
            let docs = Documents::with_limit(1 << 30);
            docs.move_to(gpu, spare_threads);
            fill(&docs);
            let show = |tx| {
                let mut out = vec![0; Plane::Pixels.tile_bytes(Depth::U8)];
                docs.render_tile(1, 0, (tx, 0), &mut out).unwrap().unwrap();
                out
            };
            let before = show(0);
            begin(&docs);
            let kernels_on_gpu = docs.brushes.lock().unwrap().is_some();
            docs.add_to_stroke((1, 7), &POINTS(), 2).unwrap().unwrap();
            let during = show(0);
            let near = || docs.get(1).unwrap().read().unwrap().is_near();
            assert_eq!(near(), spare_threads > 0);
            docs.end_stroke((1, 7), 2).unwrap().unwrap();
            assert!(!near(), "back on the GPU");
            assert!(before != during, "the stroke shows while it is painted");
            (kernels_on_gpu, [before, during, show(0), show(3)].concat())
        };
        let (_, want) = picture(None, 0);
        for spare_threads in [0, NEAR_THREADS] {
            let (kernels_on_gpu, got) = picture(Some(gpu.clone()), spare_threads);
            assert_eq!(kernels_on_gpu, spare_threads == 0);
            assert!(want.iter().zip(&got).all(|(a, b)| a.abs_diff(*b) <= 1), "{spare_threads} threads to spare");
        }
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
