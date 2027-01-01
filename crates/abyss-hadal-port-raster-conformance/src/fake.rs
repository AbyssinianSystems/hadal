// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A correct and very slow adapter on top of [`reference`](crate::reference), so the port and
//! the suite could be built and proven before the real engine. Never ship it.
//!
//! It judges the suite, not the formulas: the suite compares with the same reference. What
//! gives the suite its worth is [`Fault`]: each one breaks the fake the way an engine might be
//! broken, and `tests/faults.rs` checks that the suite notices.

use crate::reference::{self, Image, Tiles};
use abyss_hadal_port_raster::{
    Area, BLEND_IF, BRUSH, BlendMode, Combine, Composite, Content, DebugOp, Depth, DocSpec, FILL, FillPaint, Graph, GraphDelta, ImageLease,
    LIVE_MASK, Layer, LayerId, MASK_FILTER, MaskSource, MaskStep, Op, Painted, Plane, REPEAT, RasterPort, Rect, Reply, Request, SELECTION,
    Sampling, SelectStep, Shape, TILE, TRANSFORM, check_canvas_tile, check_fill, check_stroke, check_tile_position, selection_tile_bytes,
    tile_rect,
};
use brush_engine::{Device as BrushDevice, Error, Image as BrushImage, Stroke, Target};
use brush_model::{Mode, Point, Setup};
use port_harness::adapter::{AdapterArgs, Handler, RequestCtx};
use port_harness::device::{Device, DeviceChoice, DeviceKind, DeviceReply, DeviceRequest};
use port_harness::pool::{Access, AdapterPool, Lease};
use port_harness::wire::Hello;
use port_harness::{PortDescriptor, PortError, Version, fnv1a64};
use raster_engine::selection::{self, Cover, Onto, Select, Selection, filled, keep_unselected};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// For the correct adapter with debug operations, and for the one that reports port major 2.
pub const MANIFEST: &[u8] = include_bytes!("../raster-fake.toml");
pub const MANIFEST_WRONG_MAJOR: &[u8] = include_bytes!("../raster-fake-major.toml");

/// Granularity of `DebugOp::Sleep`.
const CHUNK_MS: u32 = 50;

/// One way to be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Overlay with its two halves swapped, as in GEGL's `svg:overlay`.
    SwappedOverlay,
    /// Clipped layers show everywhere.
    IgnoresClip,
    /// Every group composites on its own.
    IsolatesEveryGroup,
    /// A mask hides nothing where it has no tile.
    IgnoresMaskOutside,
    /// A blur sees only its own tile.
    BlurSeams,
    /// A blur's spread is missing from the changed area.
    DirtyWithoutReach,
    /// The changed area of a moved layer is only where it went.
    DirtyWithoutOldPlace,
    /// Edits before the bad one in a refused list stay.
    KeepsHalfAnEdit,
    /// Colours outside 0 to 1 are clamped in `F32` documents.
    ClampsFloats,
    /// Whatever was in the slot stays past the canvas edge.
    GarbagePastTheEdge,
    /// Accepts what it did not declare.
    HidesWhatItLacks,
    /// Previews are taken from single pixels.
    PreviewsSkipPixels,
    /// Tiles of a removed layer come back with it.
    KeepsRemovedTiles,
    /// The GPU's results are a little too far from the CPU's.
    GpuDrifts,
    /// Says it runs on the CPU, whatever was chosen.
    IgnoresTheChoice,
    /// "Blend If" ranges do nothing.
    IgnoresBlendIf,
    /// Every layer goes on top.
    AlwaysOver,
    /// The steps of a mask run last to first.
    MaskBackwards,
    /// What a mask reads past a pixel is missing from the changed area.
    DirtyWithoutMaskReach,
    /// Dissolves with noise of its own.
    OwnNoise,
    /// Carries on after losing its GPU and tells no one.
    HidesALostDevice,
    /// Every request with points starts a new stroke.
    StrokesByRequest,
    /// What a cancelled stroke painted stays.
    KeepsACancelledStroke,
    /// The end of a stroke lists only the first tile it changed.
    HidesPaintedTiles,
    /// A stroke reports only the first tile it changed.
    DirtyWithoutTheStroke,
    /// Takes edits in the middle of a stroke.
    EditsWhilePainting,
    /// Always takes the nearest pixel of a transformed layer.
    IgnoresSampling,
    /// The changed area of a transformed layer is where it would be without its transform.
    DirtyWithoutTransform,
    /// Every area takes the place of what was selected.
    OnlyReplacesTheSelection,
    /// Shrinks a selection from the edge of the canvas too.
    ShrinksFromTheCanvas,
    /// Leaves out tiles that are selected in part.
    HidesSoftTiles,
    /// Strokes paint everywhere.
    PaintsPastTheSelection,
    /// Fills change everything.
    FillsPastTheSelection,
}

impl Fault {
    pub const ALL: [Fault; 33] = [
        Fault::SwappedOverlay,
        Fault::IgnoresClip,
        Fault::IsolatesEveryGroup,
        Fault::IgnoresMaskOutside,
        Fault::BlurSeams,
        Fault::DirtyWithoutReach,
        Fault::DirtyWithoutOldPlace,
        Fault::KeepsHalfAnEdit,
        Fault::ClampsFloats,
        Fault::GarbagePastTheEdge,
        Fault::HidesWhatItLacks,
        Fault::PreviewsSkipPixels,
        Fault::KeepsRemovedTiles,
        Fault::GpuDrifts,
        Fault::IgnoresTheChoice,
        Fault::IgnoresBlendIf,
        Fault::AlwaysOver,
        Fault::MaskBackwards,
        Fault::DirtyWithoutMaskReach,
        Fault::OwnNoise,
        Fault::HidesALostDevice,
        Fault::StrokesByRequest,
        Fault::KeepsACancelledStroke,
        Fault::HidesPaintedTiles,
        Fault::DirtyWithoutTheStroke,
        Fault::EditsWhilePainting,
        Fault::IgnoresSampling,
        Fault::DirtyWithoutTransform,
        Fault::OnlyReplacesTheSelection,
        Fault::ShrinksFromTheCanvas,
        Fault::HidesSoftTiles,
        Fault::PaintsPastTheSelection,
        Fault::FillsPastTheSelection,
    ];
}

struct Doc {
    spec: DocSpec,
    graph: Graph,
    tiles: Tiles,
    /// The composite of this state, once someone asked for it.
    image: Option<Arc<Image>>,
    stroke: Option<OpenStroke>,
    selection: Option<Selection>,
}

struct OpenStroke {
    id: u64,
    stroke: Stroke,
    layer: LayerId,
    plane: Plane,
    setup: Setup,
    images: [Option<BrushImage>; 3],
    /// The plane before the stroke.
    was: HashMap<(i32, i32), Vec<u8>>,
    painted: BTreeSet<(i32, i32)>,
}

/// The device in use.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Active {
    Cpu,
    Gpu,
    LostGpu,
}

/// It has one CPU and claims one GPU, whose results differ from the CPU's as much as real ones may.
fn devices() -> [Device; 2] {
    let cpu = Device { id: Device::cpu_id(0), name: "Reference CPU".into(), kind: DeviceKind::Cpu, driver: String::new(), threads: 1 };
    let gpu =
        Device { id: Device::gpu_id(0, 0, 0), name: "Pretend GPU".into(), kind: DeviceKind::OtherGpu, driver: "none".into(), threads: 0 };
    [cpu, gpu]
}

/// Debug operations are on. In process, `CrashNow` takes the host down with it.
pub struct FakeEngine {
    fault: Option<Fault>,
    wrong_major: bool,
    active: Mutex<Active>,
    docs: Mutex<HashMap<u64, Doc>>,
}

impl FakeEngine {
    pub fn new(fault: Option<Fault>, wrong_major: bool) -> FakeEngine {
        FakeEngine { fault, wrong_major, active: Mutex::new(Active::Cpu), docs: Mutex::default() }
    }

    /// The arguments must be exactly those of one of the two manifests.
    pub fn from_args(args: &AdapterArgs) -> Result<FakeEngine, String> {
        match args.extra.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["--debug-ops"] => Ok(FakeEngine::new(None, false)),
            ["--fake-major", "2"] => Ok(FakeEngine::new(None, true)),
            _ => Err(format!("unknown arguments {:?}; use --debug-ops or --fake-major 2", args.extra)),
        }
    }

    fn docs(&self) -> MutexGuard<'_, HashMap<u64, Doc>> {
        // Documents change in one assignment per field, so a poisoned lock is still usable.
        self.docs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn active(&self) -> MutexGuard<'_, Active> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn use_device(&self, choice: &DeviceChoice) -> Result<Reply, PortError> {
        let [cpu, gpu] = devices();
        let device = choice.find(&[cpu.clone(), gpu.clone()])?.cloned().unwrap_or(gpu);
        *self.active() = if device.kind.is_gpu() { Active::Gpu } else { Active::Cpu };
        self.docs().clear();
        Ok(Reply::Device(DeviceReply::Using { device: if self.has(Fault::IgnoresTheChoice) { cpu } else { device } }))
    }

    fn has(&self, fault: Fault) -> bool {
        self.fault == Some(fault)
    }

    /// Everything except `Divide`, in order to have something to refuse.
    fn capabilities(&self) -> Vec<String> {
        let blends = BlendMode::ALL.iter().filter(|m| **m != BlendMode::Divide).filter_map(|m| m.capability());
        let blends = blends.chain(Composite::ALL.iter().filter_map(|c| c.capability()));
        let ops = ["raster.op.invert", "raster.op.levels", "raster.op.box-blur", "raster.op.slope-offset-power", "raster.op.clamp-alpha"];
        let rest = [
            BLEND_IF,
            BRUSH,
            FILL,
            LIVE_MASK,
            MASK_FILTER,
            TRANSFORM,
            REPEAT,
            SELECTION,
            "raster.depth.u16",
            "raster.depth.f32",
            "debug.ops",
        ];
        blends.chain(ops).chain(rest).map(String::from).collect()
    }

    fn check_declared(&self, graph: &Graph) -> Result<(), PortError> {
        if graph.layers.iter().any(|l| l.blend == BlendMode::Divide) && !self.has(Fault::HidesWhatItLacks) {
            return Err(PortError::Unsupported("the Divide blend mode".into()));
        }
        Ok(())
    }

    fn apply(&self, doc: &mut Doc, deltas: &[GraphDelta]) -> Result<Vec<Rect>, PortError> {
        let next = doc.graph.applied(deltas).and_then(|g| self.check_declared(&g).map(|()| g));
        let next = match next {
            Ok(g) => g,
            Err(e) => {
                if self.has(Fault::KeepsHalfAnEdit) {
                    for n in 1..deltas.len() {
                        if let Ok(g) = doc.graph.applied(&deltas[..n]) {
                            doc.image = None;
                            doc.graph = g;
                            break;
                        }
                    }
                }
                return Err(e);
            }
        };
        let old = std::mem::replace(&mut doc.graph, next);
        if !self.has(Fault::KeepsRemovedTiles) {
            doc.tiles.prune(&doc.graph);
        }
        doc.image = None;
        if self.has(Fault::DirtyWithoutOldPlace)
            && let [GraphDelta::Set(layer)] = deltas
            && old.layer(layer.id).is_some_and(|l| l.content != layer.content)
            && let Content::Pixels { offset, .. } = layer.content
        {
            return Ok(tile_rect((doc.spec.width, doc.spec.height), offset, (0, 0), 0).into_iter().collect());
        }
        // Always right, never clever.
        Ok(vec![[0, 0, doc.spec.width, doc.spec.height]])
    }

    fn write_tile(&self, doc: &mut Doc, layer: LayerId, plane: Plane, at: (i32, i32), tile: Option<&[u8]>) -> Result<Vec<Rect>, PortError> {
        check_tile_position(at.0, at.1)?;
        let offset = doc.graph.layer(layer).and_then(|l| l.offset(plane));
        let offset = offset.ok_or_else(|| PortError::InvalidRequest(format!("{layer:?} has no {plane:?} plane")))?;
        let bytes = plane.tile_bytes(doc.spec.depth);
        let tile = tile.map(|t| t.get(..bytes).ok_or_else(|| PortError::InvalidRequest("the lease is too small for a tile".into())));
        doc.tiles.write(doc.spec.depth, layer, plane, at, tile.transpose()?);
        doc.image = None;
        let only_moved = |l: &mut Layer| {
            matches!(l.content, Content::Pixels { transform: None, repeat: None, .. } | Content::Fill(_) | Content::Adjustment(_))
                && painted(l).all(|p| p.transform.is_none())
        };
        if !doc.graph.layer(layer).cloned().is_some_and(|mut l| only_moved(&mut l)) && !self.has(Fault::DirtyWithoutTransform) {
            return Ok(vec![[0, 0, doc.spec.width, doc.spec.height]]);
        }
        // Every operation in the document may spread the change: their reaches add up.
        let reach = |l: &Layer| {
            let mask: u32 = l.mask.iter().flat_map(|m| &m.steps).map(MaskStep::reach).sum();
            let mask = if self.has(Fault::DirtyWithoutMaskReach) { 0 } else { mask };
            match &l.content {
                Content::Adjustment(op) => op.reach() + mask,
                _ => mask,
            }
        };
        let reach = if self.has(Fault::DirtyWithoutReach) { 0 } else { doc.graph.layers.iter().map(reach).sum() };
        Ok(tile_rect((doc.spec.width, doc.spec.height), offset, at, reach).into_iter().collect())
    }

    fn check_not_painting(&self, doc: &Doc) -> Result<(), PortError> {
        if doc.stroke.is_some() && !self.has(Fault::EditsWhilePainting) {
            return Err(PortError::InvalidRequest("a stroke is open".into()));
        }
        Ok(())
    }

    fn begin_stroke(
        &self,
        doc: &mut Doc,
        id: u64,
        layer: LayerId,
        plane: Plane,
        setup: Setup,
        images: [Option<BrushImage>; 3],
    ) -> Result<(), PortError> {
        if doc.stroke.is_some() {
            return Err(PortError::InvalidRequest("a stroke is open".into()));
        }
        check_stroke(&doc.graph, layer, plane, &setup, images.each_ref().map(|i| i.as_ref().map(BrushImage::size)))?;
        let on = doc.graph.layer(layer).ok_or_else(no_stroke)?;
        let target = Target {
            size: (doc.spec.width, doc.spec.height),
            offset: on.offset(plane).unwrap_or_default(),
            depth: engine_depth(doc.spec.depth),
            outside: on.outside(plane),
        };
        let stroke = Stroke::new(&BrushDevice::Cpu { threads: 1 }, target, &setup, images.clone()).map_err(refused)?;
        let was = doc.tiles.encoded(doc.spec.depth, layer, plane);
        doc.stroke = Some(OpenStroke { id, stroke, layer, plane, setup, images, was, painted: BTreeSet::new() });
        Ok(())
    }

    /// Through `points`, or to the end.
    fn paint(&self, doc: &mut Doc, id: u64, points: Option<&[Point]>) -> Result<Vec<Rect>, PortError> {
        let mut open = doc.stroke.take_if(|s| s.id == id).ok_or_else(no_stroke)?;
        let was = |at| open.was.get(&at).map(|t| &t[..]);
        let done = match points {
            Some(points) => open.stroke.add(points, was),
            None => open.stroke.finish(was),
        };
        let tiles = match done {
            Ok(tiles) => tiles,
            Err(e) => {
                if matches!(e, Error::Invalid(_)) {
                    doc.stroke = Some(open);
                } else {
                    self.take_back(doc, open)?;
                }
                return Err(refused(e));
            }
        };
        let mut dirty = vec![];
        let place = doc.graph.layer(open.layer).map(|l| (l.offset(open.plane).unwrap_or_default(), l.outside(open.plane)));
        let (offset, outside) = place.unwrap_or_default();
        for (at, mut px) in tiles {
            match &doc.selection {
                Some(s) if !self.has(Fault::PaintsPastTheSelection) => match s.cover(on_canvas(offset, at)) {
                    Cover::Nothing => continue,
                    Cover::All => {}
                    Cover::Partly(cover) => {
                        let was = open.was.get(&at).map(|t| &t[..]);
                        keep_unselected(engine_depth(doc.spec.depth), was, outside, &mut px, &cover);
                    }
                },
                _ => {}
            }
            dirty.extend(self.write_tile(doc, open.layer, open.plane, at, Some(&px))?);
            open.painted.insert(at);
        }
        if self.has(Fault::DirtyWithoutTheStroke) {
            dirty.truncate(1);
        }
        let (layer, plane, painted) = (open.layer, open.plane, open.painted.clone());
        if self.has(Fault::StrokesByRequest) && points.is_some() {
            self.begin_stroke(doc, open.id, layer, plane, open.setup, open.images)?;
            doc.stroke.iter_mut().for_each(|s| s.painted = painted.clone());
        } else {
            doc.stroke = Some(open);
        }
        Ok(dirty)
    }

    fn end_stroke(&self, doc: &mut Doc, id: u64) -> Result<Reply, PortError> {
        let dirty = self.paint(doc, id, None)?;
        let painted = doc.stroke.take().ok_or_else(no_stroke)?.painted;
        let some = if self.has(Fault::HidesPaintedTiles) { 1 } else { painted.len() };
        Ok(Reply::Painted { dirty, tiles: painted.into_iter().take(some).collect() })
    }

    fn take_back(&self, doc: &mut Doc, open: OpenStroke) -> Result<Vec<Rect>, PortError> {
        let mut dirty = vec![];
        for (at, before) in open.stroke.before().filter(|(at, _)| open.painted.contains(at)) {
            if !self.has(Fault::KeepsACancelledStroke) {
                dirty.extend(self.write_tile(doc, open.layer, open.plane, at, before.as_deref())?);
            }
        }
        Ok(dirty)
    }

    fn select(&self, doc: &mut Doc, step: &SelectStep) -> Result<Reply, PortError> {
        step.validate()?;
        let size = (doc.spec.width, doc.spec.height);
        let wide = |v: [f32; 2]| v.map(f64::from);
        let by = match step {
            SelectStep::Drop => {
                doc.selection = None;
                return Ok(Reply::Selected { full: vec![], partly: vec![] });
            }
            SelectStep::Nothing => Select::Nothing,
            SelectStep::All => Select::All,
            SelectStep::Area { area, combine } => {
                let area = match area {
                    Area::Rectangle { at, size } => selection::Area::Rectangle { at: wide(*at), size: wide(*size) },
                    Area::Ellipse { at, size } => selection::Area::Ellipse { at: wide(*at), size: wide(*size) },
                    Area::Polygon(corners) => selection::Area::Polygon(corners.clone()),
                };
                let combine = combine.filter(|_| !self.has(Fault::OnlyReplacesTheSelection)).map(|c| match c {
                    Combine::Intersect => raster_engine::Combine::Intersect,
                    Combine::Add => raster_engine::Combine::Add,
                    Combine::Subtract => raster_engine::Combine::Subtract,
                    Combine::Exclude => raster_engine::Combine::Exclude,
                });
                Select::Area(area, combine)
            }
            SelectStep::Invert => Select::Invert,
            SelectStep::Feather(r) => Select::Feather(*r),
            SelectStep::Grow(r) => Select::Grow(*r),
            SelectStep::Shrink(r) => Select::Shrink(*r),
        };
        let now = doc.selection.take().unwrap_or_else(|| Selection::all(size, engine_depth(doc.spec.depth)));
        let mut next = now.changed(&by, 1);
        if let (true, SelectStep::Shrink(r)) = (self.has(Fault::ShrinksFromTheCanvas), step) {
            let r = f64::from(*r);
            let inner = selection::Area::Rectangle { at: [r, r], size: [f64::from(size.0) - 2.0 * r, f64::from(size.1) - 2.0 * r] };
            next = next.changed(&Select::Area(inner, Some(raster_engine::Combine::Intersect)), 1);
        }
        let (full, partly) = next.tiles();
        doc.selection = Some(next);
        Ok(Reply::Selected { full, partly: if self.has(Fault::HidesSoftTiles) { vec![] } else { partly } })
    }

    fn fill(&self, doc: &mut Doc, layer: LayerId, plane: Plane, paint: &FillPaint) -> Result<Reply, PortError> {
        check_fill(&doc.graph, doc.spec.depth, layer, plane, paint)?;
        let on = doc.graph.layer(layer).ok_or_else(no_stroke)?;
        let (offset, outside, depth) = (on.offset(plane).unwrap_or_default(), on.outside(plane), engine_depth(doc.spec.depth));
        let all = Selection::all((doc.spec.width, doc.spec.height), depth);
        let selection = doc.selection.clone().filter(|_| !self.has(Fault::FillsPastTheSelection)).unwrap_or(all);
        let onto = match paint.mode {
            Mode::Paint => Onto::Over,
            Mode::Behind => Onto::Behind,
            Mode::Inside => Onto::Inside,
            Mode::Erase => Onto::Erase,
        };
        let was = doc.tiles.encoded(doc.spec.depth, layer, plane);
        // Every tile that could be there, by its first pixel's place.
        let span = |offset: i32, size: u32| (0..=size.div_ceil(TILE) as i32).map(move |t| t - offset.div_euclid(TILE as i32) - 1);
        let (mut dirty, mut tiles) = (vec![], vec![]);
        for ty in span(offset[1], doc.spec.height) {
            for tx in span(offset[0], doc.spec.width) {
                let (at, before) = ((tx, ty), was.get(&(tx, ty)).map(|t| &t[..]));
                let cover = selection.cover(on_canvas(offset, at));
                if let Some(px) = filled(depth, before, outside, (paint.color, paint.opacity), onto, &cover) {
                    dirty.extend(self.write_tile(doc, layer, plane, at, Some(&px))?);
                    tiles.push(at);
                }
            }
        }
        Ok(Reply::Painted { dirty, tiles })
    }

    /// The graph a faulty engine composites instead of the one it was given.
    fn misread(&self, graph: &Graph) -> Graph {
        let mut graph = graph.clone();
        for l in &mut graph.layers {
            match self.fault {
                // Overlay is hard light with the two colours swapped.
                Some(Fault::SwappedOverlay) if l.blend == BlendMode::Overlay => l.blend = BlendMode::HardLight,
                Some(Fault::IgnoresClip) => l.clip = false,
                Some(Fault::IsolatesEveryGroup) if l.content == (Content::Group { isolated: false }) => {
                    l.content = Content::Group { isolated: true };
                }
                Some(Fault::IgnoresMaskOutside) => painted(l).for_each(|p| p.outside = 1.0),
                Some(Fault::IgnoresBlendIf) => l.blend_if.clear(),
                Some(Fault::IgnoresSampling) => {
                    if let Content::Pixels { transform: Some(t), .. } = &mut l.content {
                        t.sampling = Sampling::Nearest;
                    }
                }
                Some(Fault::AlwaysOver) => l.composite = Composite::Over,
                Some(Fault::MaskBackwards) => l.mask.iter_mut().for_each(|m| m.steps.reverse()),
                // Noise depends on the id, and nothing hangs on this one: the case has no groups.
                Some(Fault::OwnNoise) if l.blend == BlendMode::Dissolve => l.id = LayerId(l.id.0 ^ 1 << 40),
                _ => {}
            }
        }
        graph
    }

    /// Tile (tx, ty) composited as if it were the whole canvas.
    fn alone(&self, doc: &Doc, (tx, ty): (u32, u32)) -> Image {
        let (x, y) = (tx * TILE, ty * TILE);
        let spec = DocSpec { width: (doc.spec.width - x).min(TILE), height: (doc.spec.height - y).min(TILE), ..doc.spec.clone() };
        let mut graph = doc.graph.clone();
        for l in &mut graph.layers {
            let shift = |o: &mut [i32; 2]| *o = [o[0] - x as i32, o[1] - y as i32];
            if let Content::Pixels { offset, .. } = &mut l.content {
                shift(offset);
            }
            painted(l).for_each(|p| shift(&mut p.offset));
        }
        reference::composite(&spec, &graph, &doc.tiles)
    }

    fn render(&self, doc: &mut Doc, level: u8, at: (u32, u32), out: &mut [u8]) -> Result<(), PortError> {
        let size = (doc.spec.width, doc.spec.height);
        check_canvas_tile(size, level, at)?;
        let blurs = doc.graph.layers.iter().any(|l| matches!(l.content, Content::Adjustment(Op::BoxBlur { .. })));
        let tile = if self.has(Fault::BlurSeams) && blurs && level == 0 {
            self.alone(doc, at).tile(0, (0, 0))
        } else {
            let image = match &doc.image {
                Some(image) => image.clone(),
                None => {
                    let image = Arc::new(reference::composite(&doc.spec, &self.misread(&doc.graph), &doc.tiles));
                    doc.image = Some(image.clone());
                    image
                }
            };
            if self.has(Fault::PreviewsSkipPixels) && level > 0 {
                let pick = |i: u32| image.pixel((at.0 * TILE + i % TILE) << level, (at.1 * TILE + i / TILE) << level).unwrap_or_default();
                (0..TILE * TILE).map(pick).collect()
            } else {
                image.tile(level, at)
            }
        };
        // What `f32` and a driver's freedom in rounding can add up to.
        let error = match *self.active() {
            Active::Cpu => 0.0,
            _ if self.has(Fault::GpuDrifts) => 0.01,
            _ => 2e-5,
        };
        let clamp = |v: f64| if self.has(Fault::ClampsFloats) { v.clamp(0.0, 1.0) } else { v };
        let samples = tile.into_iter().flat_map(|p| {
            let (c, a) = reference::unpremultiply(p);
            [clamp(c[0] + error), clamp(c[1] + error), clamp(c[2] + error), a]
        });
        let bytes = reference::encode(doc.spec.depth, samples);
        let out = out.get_mut(..bytes.len()).ok_or_else(|| PortError::InvalidRequest("the lease is too small for a tile".into()))?;
        out.copy_from_slice(&bytes);
        if self.has(Fault::GarbagePastTheEdge) && level == 0 && (at.0 + 1) * TILE > size.0 {
            out[bytes.len() - 4 * doc.spec.depth.sample_bytes()..].fill(0x3F);
        }
        Ok(())
    }
}

fn engine_depth(depth: Depth) -> raster_engine::Depth {
    match depth {
        Depth::U8 => raster_engine::Depth::U8,
        Depth::U16 => raster_engine::Depth::U16,
        Depth::F32 => raster_engine::Depth::F32,
    }
}

/// Where the first pixel of a plane's tile is on the canvas.
fn on_canvas(offset: [i32; 2], (tx, ty): (i32, i32)) -> [i64; 2] {
    [(offset[0], tx), (offset[1], ty)].map(|(offset, t)| i64::from(offset) + i64::from(t) * i64::from(TILE))
}

fn no_selection() -> PortError {
    PortError::InvalidRequest("the document has no selection".into())
}

fn no_stroke() -> PortError {
    PortError::InvalidRequest("no such stroke is open".into())
}

fn refused(e: Error) -> PortError {
    match e {
        Error::Invalid(why) => PortError::InvalidRequest(why),
        Error::TooLong => PortError::ResourceLimit(e.to_string()),
        Error::Lost(lost) => PortError::EngineError(lost.to_string()),
    }
}

fn brush_image(image: ImageLease, ctx: &RequestCtx<'_, RasterPort>) -> Result<BrushImage, PortError> {
    let slot = pool(ctx)?.read(want(image.px, Access::Read)?)?;
    let bytes = slot.get(..image.width as usize * image.height as usize);
    let bytes = bytes.ok_or_else(|| PortError::InvalidRequest("the lease is too small for the image".into()))?;
    BrushImage::new(image.width, image.height, bytes.to_vec()).map_err(PortError::InvalidRequest)
}

fn painted(layer: &mut Layer) -> impl Iterator<Item = &mut Painted> {
    layer.mask.iter_mut().flat_map(|m| &mut m.steps).filter_map(|s| match s {
        MaskStep::Shape(Shape { source: MaskSource::Painted(p), .. }) => Some(p),
        _ => None,
    })
}

fn pool<'a>(ctx: &RequestCtx<'a, RasterPort>) -> Result<&'a AdapterPool, PortError> {
    ctx.pool.ok_or_else(|| PortError::InvalidRequest("no shared pool: the host sent none in Accept".into()))
}

fn want(lease: Lease, access: Access) -> Result<Lease, PortError> {
    if lease.access == access { Ok(lease) } else { Err(PortError::InvalidRequest(format!("{lease:?} is not a {access:?} lease"))) }
}

fn debug(op: DebugOp, active: &Mutex<Active>, ctx: &RequestCtx<'_, RasterPort>) -> Result<Reply, PortError> {
    match op {
        DebugOp::LoseDevice => {
            let mut active = active.lock().unwrap_or_else(|e| e.into_inner());
            if *active == Active::Cpu {
                return Err(PortError::Unsupported("losing a CPU".into()));
            }
            *active = Active::LostGpu;
        }
        DebugOp::CrashNow => std::process::abort(),
        DebugOp::HangWorker { ms } => std::thread::sleep(Duration::from_millis(ms.into())),
        DebugOp::WriteToReadLease { lease } => {
            pool(ctx)?.debug_write_through_read_lease(lease);
            return Err(PortError::EngineError("write through a read lease did not fault".into()));
        }
        DebugOp::Sleep { ms } => {
            let mut done = 0;
            while done < ms {
                if ctx.cancelled() {
                    return Err(PortError::Cancelled);
                }
                let step = CHUNK_MS.min(ms - done);
                std::thread::sleep(Duration::from_millis(step.into()));
                done += step;
                ctx.progress(done.into(), ms.into());
            }
        }
    }
    Ok(Reply::Done)
}

impl Handler<RasterPort> for FakeEngine {
    fn hello(&self) -> Hello {
        let version = env!("CARGO_PKG_VERSION").to_string();
        Hello {
            // Filled in by the runtime.
            wire_version: 0,
            port: RasterPort::NAME.into(),
            port_version: Version { major: if self.wrong_major { 2 } else { RasterPort::VERSION.major }, ..RasterPort::VERSION },
            adapter: "hadal-raster-fake".into(),
            adapter_version: version.clone(),
            engine: "raster-reference".into(),
            engine_version: version,
            engine_licence: "GPL-3.0-or-later".into(),
            capabilities: self.capabilities(),
            max_concurrency: 2,
            manifest_id: "hadal.adapter.raster-fake".into(),
            manifest_hash: fnv1a64(if self.wrong_major { MANIFEST_WRONG_MAJOR } else { MANIFEST }),
            // Filled in by the runtime.
            pid: 0,
        }
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, RasterPort>) -> Result<Reply, PortError> {
        let unknown = |doc: u64| PortError::InvalidRequest(format!("unknown document {doc} (closed, or the adapter restarted since)"));
        let about_a_document = !matches!(req, Request::Device(_) | Request::Debug(_));
        if about_a_document && *self.active() == Active::LostGpu && !self.has(Fault::HidesALostDevice) {
            return Ok(Reply::Device(DeviceReply::Lost { reason: "it was told to act lost".into() }));
        }
        match req {
            Request::Device(DeviceRequest::List) => Ok(Reply::Device(DeviceReply::Devices { devices: devices().into() })),
            Request::Device(DeviceRequest::Use { choice }) => self.use_device(&choice),
            Request::SetDocument { doc, spec, graph } => {
                spec.validate()?;
                graph.validate()?;
                self.check_declared(&graph)?;
                self.docs().insert(doc, Doc { spec, graph, tiles: Tiles::default(), image: None, stroke: None, selection: None });
                Ok(Reply::Done)
            }
            Request::ApplyDelta { doc, deltas } => {
                let mut docs = self.docs();
                let doc = docs.get_mut(&doc).ok_or_else(|| unknown(doc))?;
                self.check_not_painting(doc)?;
                let dirty = self.apply(doc, &deltas)?;
                Ok(Reply::Applied { dirty })
            }
            Request::WriteTile { doc, layer, plane, tx, ty, tile } => {
                let bytes = tile.map(|t| pool(ctx)?.read(want(t, Access::Read)?)).transpose()?;
                let mut docs = self.docs();
                let doc = docs.get_mut(&doc).ok_or_else(|| unknown(doc))?;
                self.check_not_painting(doc)?;
                let dirty = self.write_tile(doc, layer, plane, (tx, ty), bytes)?;
                Ok(Reply::Applied { dirty })
            }
            Request::RenderTile { doc, level, tx, ty, out } => {
                let buf = pool(ctx)?.write(want(out, Access::Write)?)?;
                let mut docs = self.docs();
                self.render(docs.get_mut(&doc).ok_or_else(|| unknown(doc))?, level, (tx, ty), buf)?;
                Ok(Reply::Rendered { out })
            }
            Request::StrokeBegin { doc, stroke, layer, plane, setup, images } => {
                let mut read = [None, None, None];
                for (to, image) in read.iter_mut().zip(images) {
                    *to = image.map(|i| brush_image(i, ctx)).transpose()?;
                }
                let mut docs = self.docs();
                self.begin_stroke(docs.get_mut(&doc).ok_or_else(|| unknown(doc))?, stroke, layer, plane, *setup, read)?;
                Ok(Reply::Done)
            }
            Request::StrokeAdd { doc, stroke, points } => {
                let mut docs = self.docs();
                let dirty = self.paint(docs.get_mut(&doc).ok_or_else(|| unknown(doc))?, stroke, Some(&points))?;
                Ok(Reply::Applied { dirty })
            }
            Request::StrokeEnd { doc, stroke } => self.end_stroke(self.docs().get_mut(&doc).ok_or_else(|| unknown(doc))?, stroke),
            Request::StrokeCancel { doc, stroke } => {
                let mut docs = self.docs();
                let doc = docs.get_mut(&doc).ok_or_else(|| unknown(doc))?;
                let open = doc.stroke.take_if(|s| s.id == stroke).ok_or_else(no_stroke)?;
                Ok(Reply::Applied { dirty: self.take_back(doc, open)? })
            }
            Request::ReadTile { doc, layer, plane, tx, ty, out } => {
                let buf = pool(ctx)?.write(want(out, Access::Write)?)?;
                let docs = self.docs();
                let doc = docs.get(&doc).ok_or_else(|| unknown(doc))?;
                if !doc.graph.has_plane(layer, plane) {
                    return Err(PortError::InvalidRequest(format!("{layer:?} has no {plane:?} plane")));
                }
                let tiles = doc.tiles.encoded(doc.spec.depth, layer, plane);
                let Some(tile) = tiles.get(&(tx, ty)) else { return Ok(Reply::Done) };
                let buf = buf.get_mut(..tile.len()).ok_or_else(|| PortError::InvalidRequest("the lease is too small for a tile".into()))?;
                buf.copy_from_slice(tile);
                Ok(Reply::Rendered { out })
            }
            Request::Select { doc, step } => {
                let mut docs = self.docs();
                let doc = docs.get_mut(&doc).ok_or_else(|| unknown(doc))?;
                self.check_not_painting(doc)?;
                self.select(doc, &step)
            }
            Request::WriteSelection { doc, tx, ty, tile } => {
                let bytes = tile.map(|t| pool(ctx)?.read(want(t, Access::Read)?)).transpose()?;
                let mut docs = self.docs();
                let doc = docs.get_mut(&doc).ok_or_else(|| unknown(doc))?;
                self.check_not_painting(doc)?;
                check_canvas_tile((doc.spec.width, doc.spec.height), 0, (tx, ty))?;
                let bytes = bytes.and_then(|b| b.get(..selection_tile_bytes(doc.spec.depth)));
                doc.selection.as_mut().ok_or_else(no_selection)?.write_tile((tx, ty), bytes, usize::MAX).expect("there is room");
                Ok(Reply::Done)
            }
            Request::ReadSelection { doc, tx, ty, out } => {
                let buf = pool(ctx)?.write(want(out, Access::Write)?)?;
                let docs = self.docs();
                let doc = docs.get(&doc).ok_or_else(|| unknown(doc))?;
                self.check_not_painting(doc)?;
                check_canvas_tile((doc.spec.width, doc.spec.height), 0, (tx, ty))?;
                let bytes = selection_tile_bytes(doc.spec.depth);
                let buf = buf.get_mut(..bytes).ok_or_else(|| PortError::InvalidRequest("the lease is too small for a tile".into()))?;
                let there = doc.selection.as_ref().ok_or_else(no_selection)?.read_tile((tx, ty), buf);
                Ok(if there { Reply::Rendered { out } } else { Reply::Done })
            }
            Request::Fill { doc, layer, plane, paint } => {
                let mut docs = self.docs();
                let doc = docs.get_mut(&doc).ok_or_else(|| unknown(doc))?;
                self.check_not_painting(doc)?;
                self.fill(doc, layer, plane, &paint)
            }
            Request::Close { doc } => {
                self.docs().remove(&doc);
                Ok(Reply::Done)
            }
            Request::Debug(op) => debug(op, &self.active, ctx),
        }
    }
}
