// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The port's functional cases. They run on adapters started through [`RasterClient`], out of
//! process one per device for all cases that leave it running.

use crate::pictures::{COVER, SIZE, Shown, all_tiles, err, flat, mask_tile, noise, pixel_tile, pixels, smooth};
use crate::{selections, strokes};
use abyss_hadal_port_raster::{
    BLEND_IF, BRUSH, Band, BlendMode, BlendRange, Channel, ColorSpace, Combine, Composite, Content, DebugOp, Depth, DocSpec, FILL, Graph,
    GraphDelta, LIVE_MASK, Layer, LayerId, MASK_FILTER, MAX_LEVEL, MAX_PIXELS, Mask, MaskInput, MaskSource, MaskStep, Op, Painted, Plane,
    REPEAT, RasterClient, RasterPort, Reply, Request, SELECTION, Sampling, Shape, TILE, TRANSFORM, Transform,
};
use brush_model::Setup;
use port_harness::conformance::{CASE_TIMEOUT, Case, CaseKind, Env, Outcome, SHUTDOWN_GRACE, Transport};
use port_harness::device::{Device, DeviceChoice, DeviceReply, DeviceRequest};
use port_harness::pool::Lease;
use port_harness::supervisor::CallOptions;
use port_harness::{BoxFuture, PortError};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::runtime::{Handle, RuntimeFlavor};

type Done<'a> = BoxFuture<'a, Result<(), String>>;
type Body = Box<dyn for<'a> Fn(&'a RasterClient) -> Done<'a> + Send + Sync>;

struct Functional {
    name: String,
    requires: Vec<&'static str>,
    /// How many times the case itself brings the adapter down, per run.
    crashes: u32,
    /// Runs once on every device the adapter lists. The others choose their devices themselves.
    each_device: bool,
    shared: Arc<Shared>,
    body: Body,
}

/// What the cases of one suite share, because on Windows an adapter takes half a second to start and
/// about as long to open a software GPU. So a suite is for one launcher.
///
/// Only out of process, where a start costs the most, does a case run on an adapter that others have
/// used. In process each gets a fresh one, so a fault shows both if it needs a first document and if it
/// needs an earlier one.
#[derive(Default)]
struct Shared {
    listed: Mutex<Vec<(Transport, Vec<Device>)>>,
    /// Adapters that passed their last case, each with the device it uses. A case takes one out while it
    /// runs, and only puts it back if it passes.
    idle: Mutex<Vec<(Transport, String, RasterClient)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// The devices of the adapter under test. Every adapter started later has to list the same.
    async fn devices(&self, env: &Env<RasterPort>) -> Result<Vec<Device>, String> {
        let known = lock(&self.listed).iter().find(|(t, _)| *t == env.transport).map(|(_, d)| d.clone());
        if let Some(devices) = known {
            return Ok(devices);
        }
        let rc = start(env).await?;
        let devices = rc.devices().await;
        rc.client.shutdown(SHUTDOWN_GRACE).await;
        let devices = devices.map_err(err("list devices"))?;
        lock(&self.listed).push((env.transport, devices.clone()));
        Ok(devices)
    }

    fn take(&self, transport: Transport, device: &Device) -> Option<RasterClient> {
        let mut idle = lock(&self.idle);
        let i = idle.iter().position(|(t, id, _)| (*t, id) == (transport, &device.id))?;
        Some(idle.swap_remove(i).2)
    }

    fn put(&self, transport: Transport, device: &Device, rc: RasterClient) {
        lock(&self.idle).push((transport, device.id.clone(), rc));
    }
}

impl Drop for Shared {
    /// Without this the test could end before the adapters have, and leave their temporary directories.
    fn drop(&mut self) {
        let idle = std::mem::take(&mut *lock(&self.idle));
        let Ok(runtime) = Handle::try_current() else { return };
        // On a runtime with one thread nothing else runs while this waits.
        if idle.is_empty() || runtime.runtime_flavor() == RuntimeFlavor::CurrentThread {
            return;
        }
        tokio::task::block_in_place(|| {
            runtime.block_on(async {
                for (_, _, rc) in &idle {
                    rc.client.shutdown(SHUTDOWN_GRACE).await;
                }
            });
        });
    }
}

async fn start(env: &Env<RasterPort>) -> Result<RasterClient, String> {
    RasterClient::start((env.launch)()).await.map_err(err("start"))
}

/// A fresh adapter on `device`, which has to list the devices in `listed`. Or a device missing from the
/// shared list would go untested in every case.
async fn start_on(env: &Env<RasterPort>, device: &Device, listed: &[Device]) -> Result<RasterClient, String> {
    let rc = start(env).await?;
    let ready = async {
        let now = rc.devices().await.map_err(err("list devices"))?;
        if now != listed {
            return Err(format!("one adapter lists {listed:?}, the next {now:?}"));
        }
        rc.use_device(choose(device)).await.map_err(err("use the device")).map(|_| ())
    };
    match ready.await {
        Ok(()) => Ok(rc),
        Err(e) => {
            rc.client.shutdown(SHUTDOWN_GRACE).await;
            Err(e)
        }
    }
}

impl Case<RasterPort> for Functional {
    fn name(&self) -> &str {
        &self.name
    }
    fn kind(&self) -> CaseKind {
        CaseKind::Functional
    }
    fn requires(&self) -> &[&str] {
        &self.requires
    }
    fn process_only(&self) -> bool {
        self.crashes > 0
    }
    /// Every device gets a run.
    fn timeout(&self) -> Duration {
        CASE_TIMEOUT * 4
    }
    fn run<'a>(&'a self, env: &'a Env<RasterPort>) -> BoxFuture<'a, Outcome> {
        Box::pin(async move { Outcome::from_result(self.run_all(env).await) })
    }
}

impl Functional {
    async fn run_all(&self, env: &Env<RasterPort>) -> Result<(), String> {
        if !self.each_device {
            let rc = start(env).await?;
            let r = self.run_with(&rc, false).await;
            rc.client.shutdown(SHUTDOWN_GRACE).await;
            return r;
        }
        let devices = self.shared.devices(env).await?;
        for device in &devices {
            self.run_on(env, device, &devices).await.map_err(|e| format!("on {}: {e}", device.name))?;
        }
        Ok(())
    }

    async fn run_on(&self, env: &Env<RasterPort>, device: &Device, listed: &[Device]) -> Result<(), String> {
        // A case that brings the adapter down gets its own.
        let share = self.crashes == 0 && env.transport == Transport::Process;
        let idle = if share { self.shared.take(env.transport, device) } else { None };
        let rc = match idle {
            Some(rc) => rc,
            None => start_on(env, device, listed).await?,
        };
        let r = self.run_with(&rc, true).await;
        if r.is_ok() && share {
            self.shared.put(env.transport, device, rc);
        } else {
            rc.client.shutdown(SHUTDOWN_GRACE).await;
        }
        r
    }

    /// `stay`: the adapter must not have left its device.
    async fn run_with(&self, rc: &RasterClient, stay: bool) -> Result<(), String> {
        (self.body)(rc).await?;
        let restarts = rc.client.restarts();
        if restarts != self.crashes {
            return Err(format!("the case cost {restarts} adapter restart(s), expected {}", self.crashes));
        }
        // Or a GPU that fails would pass on the CPU's work. Crashing twice is a reason to leave it.
        match rc.device().and_then(|d| d.fell_back) {
            Some(why) if stay && self.crashes == 0 => Err(format!("the device failed: {why}")),
            _ => Ok(()),
        }
    }
}

/// The choice that names `device`.
fn choose(device: &Device) -> DeviceChoice {
    let id = device.id.clone();
    if device.kind.is_gpu() { DeviceChoice::Gpu { id } } else { DeviceChoice::Cpu { id: Some(id), threads: None } }
}

const MULTIPLY: &str = "raster.blend.multiply";
const INVERT: &str = "raster.op.invert";
const LEVELS: &str = "raster.op.levels";
const BLUR: &str = "raster.op.box-blur";
const SLOPE: &str = "raster.op.slope-offset-power";
const CLAMP_ALPHA: &str = "raster.op.clamp-alpha";

pub(crate) fn functional() -> Vec<Box<dyn Case<RasterPort>>> {
    let shared = Arc::<Shared>::default();
    let mut cases: Vec<Functional> = vec![];
    let mut add = |name: &str, requires: &[&'static str], body: Body| {
        cases.push(Functional {
            name: name.into(),
            requires: requires.to_vec(),
            crashes: 0,
            each_device: true,
            shared: shared.clone(),
            body,
        });
    };
    for mode in BlendMode::ALL {
        let requires: Vec<_> = mode.capability().into_iter().collect();
        add(&format!("blend {mode:?}"), &requires, Box::new(move |rc| Box::pin(blend(rc, mode))));
    }
    for op in Composite::ALL {
        let requires: Vec<_> = op.capability().into_iter().chain([MULTIPLY]).collect();
        add(&format!("composite {op:?}"), &requires, Box::new(move |rc| Box::pin(composite(rc, op))));
    }
    add("one layer comes back as written", &[], Box::new(|rc| Box::pin(one_layer(rc, Depth::U8))));
    add("U16 documents", &["raster.depth.u16"], Box::new(|rc| Box::pin(one_layer(rc, Depth::U16))));
    add("F32 documents", &["raster.depth.f32"], Box::new(|rc| Box::pin(one_layer(rc, Depth::F32))));
    add("F32 colours outside 0 to 1", &["raster.depth.f32", MULTIPLY, "raster.blend.screen"], Box::new(|rc| Box::pin(wide_floats(rc))));
    add("F32 samples that are not numbers", &["raster.depth.f32"], Box::new(|rc| Box::pin(not_numbers(rc))));
    add("layers off the grid and off the canvas", &[], Box::new(|rc| Box::pin(offsets(rc))));
    add("transformed layers", &[TRANSFORM, "raster.depth.f32"], Box::new(|rc| Box::pin(transforms(rc))));
    add("transformed layers that shrink", &[TRANSFORM], Box::new(|rc| Box::pin(shrinking(rc))));
    add("transformed masks", &[TRANSFORM], Box::new(|rc| Box::pin(transformed_masks(rc))));
    add("edits of transformed layers", &[TRANSFORM], Box::new(|rc| Box::pin(transformed_edits(rc))));
    add("layers that repeat", &[REPEAT, TRANSFORM], Box::new(|rc| Box::pin(repeats(rc))));
    add("masks", &[], Box::new(|rc| Box::pin(masks(rc))));
    add("groups, isolated and pass through", &[MULTIPLY], Box::new(|rc| Box::pin(groups(rc))));
    add("clipping", &[MULTIPLY, INVERT], Box::new(|rc| Box::pin(clipping(rc))));
    add("invert adjustment", &[INVERT, MULTIPLY], Box::new(|rc| Box::pin(invert(rc))));
    add("levels adjustment", &[LEVELS], Box::new(|rc| Box::pin(levels(rc))));
    add("slope, offset and power", &[SLOPE, "raster.depth.f32"], Box::new(|rc| Box::pin(slope_offset_power(rc))));
    add("alpha is clamped", &[CLAMP_ALPHA], Box::new(|rc| Box::pin(clamp_alpha(rc))));
    add("fill layers", &["raster.depth.f32"], Box::new(|rc| Box::pin(fills(rc))));
    add("blend if", &[BLEND_IF, INVERT], Box::new(|rc| Box::pin(blend_if(rc))));
    add("combined masks", &[], Box::new(|rc| Box::pin(combined_masks(rc))));
    add("live masks", &[LIVE_MASK, INVERT], Box::new(|rc| Box::pin(live_masks(rc))));
    add("filters on masks", &[MASK_FILTER, INVERT, BLUR, LEVELS], Box::new(|rc| Box::pin(filtered_masks(rc))));
    add("edits under masks that spread", &[LIVE_MASK, MASK_FILTER, BLUR], Box::new(|rc| Box::pin(edits_under_masks(rc))));
    add("a blur crosses tiles and stops at its group", &[BLUR], Box::new(|rc| Box::pin(blur(rc))));
    add("edits report what they change", &[], Box::new(|rc| Box::pin(edits(rc))));
    add("edits under blurs report the spread", &[BLUR], Box::new(|rc| Box::pin(edits_under_blur(rc))));
    add("refused edits change nothing", &[], Box::new(|rc| Box::pin(refused_edits(rc))));
    add("bad requests are refused", &[], Box::new(|rc| Box::pin(bad_requests(rc))));
    add("what is not declared is Unsupported", &[], Box::new(|rc| Box::pin(undeclared(rc))));
    add("previews", &[], Box::new(|rc| Box::pin(previews(rc))));
    add("documents are separate", &[], Box::new(|rc| Box::pin(separate_documents(rc))));
    add("colour spaces are taken", &[], Box::new(|rc| Box::pin(color_spaces(rc))));
    add("a dab lands where it should", &[BRUSH], Box::new(|rc| Box::pin(strokes::a_dab(rc, Depth::U8))));
    add("a dab in U16", &[BRUSH, "raster.depth.u16"], Box::new(|rc| Box::pin(strokes::a_dab(rc, Depth::U16))));
    add("a dab in F32", &[BRUSH, "raster.depth.f32"], Box::new(|rc| Box::pin(strokes::a_dab(rc, Depth::F32))));
    add("strokes do not depend on how their points come", &[BRUSH], Box::new(|rc| Box::pin(strokes::in_pieces(rc))));
    add("strokes report what they change", &[BRUSH], Box::new(|rc| Box::pin(strokes::changes(rc))));
    add("strokes can be taken back", &[BRUSH], Box::new(|rc| Box::pin(strokes::taken_back(rc))));
    add("strokes erase, paint behind, use images and work on masks", &[BRUSH], Box::new(|rc| Box::pin(strokes::ways(rc))));
    add("strokes in the wet pick up colour", &[BRUSH], Box::new(|rc| Box::pin(strokes::wet(rc))));
    add("an open stroke keeps edits out", &[BRUSH], Box::new(|rc| Box::pin(strokes::refusals(rc))));
    add("areas select what they cover", &[SELECTION], Box::new(|rc| Box::pin(selections::areas(rc, Depth::U8))));
    add("areas in U16", &[SELECTION, "raster.depth.u16"], Box::new(|rc| Box::pin(selections::areas(rc, Depth::U16))));
    add("areas in F32", &[SELECTION, "raster.depth.f32"], Box::new(|rc| Box::pin(selections::areas(rc, Depth::F32))));
    add("areas join the selection", &[SELECTION], Box::new(|rc| Box::pin(selections::joins(rc))));
    add("selections soften, grow and shrink", &[SELECTION], Box::new(|rc| Box::pin(selections::edges(rc, Depth::U8))));
    add("soft selections in F32", &[SELECTION, "raster.depth.f32"], Box::new(|rc| Box::pin(selections::edges(rc, Depth::F32))));
    add("strokes stay inside the selection", &[SELECTION, BRUSH], Box::new(|rc| Box::pin(selections::strokes_inside(rc, Depth::U8))));
    let wide = [SELECTION, BRUSH, "raster.depth.f32"];
    add("strokes inside the selection in F32", &wide, Box::new(|rc| Box::pin(selections::strokes_inside(rc, Depth::F32))));
    add("fills", &[FILL], Box::new(|rc| Box::pin(selections::fills(rc, Depth::U8, None))));
    let star = || Some(selections::star());
    add("fills stay inside the selection", &[FILL, SELECTION], Box::new(move |rc| Box::pin(selections::fills(rc, Depth::U8, star()))));
    let deep = [FILL, SELECTION, "raster.depth.u16"];
    add("fills in U16", &deep, Box::new(move |rc| Box::pin(selections::fills(rc, Depth::U16, star()))));
    add("an earlier selection is put back", &[FILL, SELECTION], Box::new(|rc| Box::pin(selections::put_back(rc))));
    add("bad selections and fills are refused", &[FILL, SELECTION, BRUSH], Box::new(|rc| Box::pin(selections::refusals(rc))));
    cases.push(Functional {
        name: "selections survive a crash".into(),
        requires: vec![FILL, SELECTION, BRUSH, "debug.ops"],
        crashes: 2,
        each_device: true,
        shared: shared.clone(),
        body: Box::new(|rc| Box::pin(selections::crash(rc))),
    });
    cases.push(Functional {
        name: "a stroke inside a selection survives a crash".into(),
        requires: vec![SELECTION, BRUSH, "debug.ops"],
        crashes: 1,
        each_device: true,
        shared: shared.clone(),
        body: Box::new(|rc| Box::pin(selections::crash_in_stroke(rc))),
    });
    cases.push(Functional {
        name: "strokes survive a crash".into(),
        requires: vec![BRUSH, "debug.ops"],
        crashes: 2,
        each_device: true,
        shared: shared.clone(),
        body: Box::new(|rc| Box::pin(strokes::crash(rc))),
    });
    cases.push(Functional {
        name: "documents survive a crash".into(),
        requires: vec!["debug.ops"],
        crashes: 2,
        each_device: true,
        shared: shared.clone(),
        body: Box::new(|rc| Box::pin(crash(rc))),
    });
    cases.push(Functional {
        name: "devices are listed and chosen".into(),
        requires: vec![],
        crashes: 0,
        each_device: false,
        shared: shared.clone(),
        body: Box::new(|rc| Box::pin(choose_devices(rc))),
    });
    cases.push(Functional {
        name: "a lost GPU is reported and the CPU takes over".into(),
        requires: vec!["debug.ops"],
        crashes: 0,
        each_device: false,
        shared: shared.clone(),
        body: Box::new(|rc| Box::pin(lose_devices(rc))),
    });
    cases.into_iter().map(|c| Box::new(c) as Box<dyn Case<_>>).collect()
}

pub(crate) fn spec(depth: Depth) -> DocSpec {
    DocSpec { width: SIZE.0, height: SIZE.1, depth, color_space: ColorSpace::Srgb }
}

fn within(parent: u64, layer: Layer) -> Layer {
    Layer { parent: Some(LayerId(parent)), ..layer }
}

fn group(id: u64, isolated: bool) -> Layer {
    Layer::new(LayerId(id), Content::Group { isolated })
}

fn adjust(id: u64, op: Op) -> Layer {
    Layer::new(LayerId(id), Content::Adjustment(op))
}

pub(crate) fn mask(outside: f32) -> Option<Mask> {
    Some(Mask::plain([0, 0], outside))
}

fn steps(steps: Vec<MaskStep>) -> Option<Mask> {
    Some(Mask { enabled: true, steps })
}

fn shape(combine: Combine, source: MaskSource) -> MaskStep {
    MaskStep::Shape(Shape { source, invert: false, combine })
}

fn painted(combine: Combine, id: u32, outside: f32) -> MaskStep {
    shape(combine, MaskSource::Painted(Painted { id, offset: [0, 0], transform: None, outside }))
}

/// A mask with every value in it, changing fast.
fn stripes(x: i32, y: i32) -> f64 {
    f64::from((x * 5 + y * 3).rem_euclid(256)) / 255.0
}

/// For the harness's robustness cases: a rendered document's tiles, still in the pool.
pub(crate) async fn commit_tiles(rc: &RasterClient) -> Result<Vec<Lease>, PortError> {
    let mut doc = rc.create(spec(Depth::U8), Graph { layers: vec![pixels(1)] }).await?;
    let tiles = COVER.iter().map(|&at| (at, Some(pixel_tile(Depth::U8, at, &noise(1))))).collect();
    rc.write_tiles(&mut doc, LayerId(1), Plane::Pixels, tiles).await?;
    let mut leases = vec![];
    for at in all_tiles(SIZE, 0) {
        leases.push(rc.render_to_slot(&mut doc, 0, at).await?);
    }
    Ok(leases)
}

async fn blend(rc: &RasterClient, mode: BlendMode) -> Result<(), String> {
    let top = Layer { blend: mode, ..pixels(2) };
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), top]).await?;
    s.paint(1, noise(1)).await?;
    s.paint(2, noise(2)).await?;
    s.check("full opacity").await?;
    s.set(2, |l| l.opacity = 0.6).await?;
    s.check("opacity 0.6").await
}

async fn composite(rc: &RasterClient, op: Composite) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), Layer { composite: op, ..pixels(2) }]).await?;
    s.paint(1, noise(80)).await?;
    // Only half the canvas: some operators also change what is below where the layer has nothing.
    s.paint_at(2, &[(0, 0), (1, 1)], noise(81)).await?;
    s.check("full opacity").await?;
    s.set(2, |l| {
        l.opacity = 0.6;
        l.mask = mask(0.5);
        l.blend = BlendMode::Multiply;
    })
    .await?;
    s.paint_mask(2, &[(0, 0)], stripes).await?;
    s.check("with opacity, a mask and a blend mode").await?;
    s.set(2, |l| l.content = Content::pixels([100, 60])).await?;
    s.check("moved").await?;
    s.apply(vec![GraphDelta::Remove(LayerId(2))]).await?;
    s.check("removed").await
}

async fn one_layer(rc: &RasterClient, depth: Depth) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(depth), vec![pixels(1), pixels(2)]).await?;
    s.check("without tiles").await?;
    s.paint(1, noise(3)).await?;
    s.check("one layer").await?;
    s.paint(2, noise(4)).await?;
    s.set(2, |l| {
        l.mask = mask(0.5);
        l.opacity = 0.7;
    })
    .await?;
    s.paint_mask(2, &COVER[..2], stripes).await?;
    s.check("a masked layer on top").await
}

async fn wide_floats(rc: &RasterClient) -> Result<(), String> {
    let wide = |seed| {
        let n = noise(seed);
        move |x, y| {
            let [r, g, b, a] = n(x, y);
            [r * 6.0 - 1.0, g * 6.0 - 1.0, b * 6.0 - 1.0, a]
        }
    };
    let mut s = Shown::open(rc, spec(Depth::F32), vec![pixels(1), pixels(2)]).await?;
    s.paint(1, wide(5)).await?;
    s.paint(2, wide(6)).await?;
    s.check("Normal keeps them").await?;
    s.set(2, |l| l.blend = BlendMode::Multiply).await?;
    s.check("Multiply keeps them").await?;
    s.set(2, |l| l.blend = BlendMode::Screen).await?;
    s.check("Screen clamps them").await
}

async fn not_numbers(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::F32), vec![pixels(1), Layer { mask: mask(1.0), ..pixels(2) }]).await?;
    s.paint(1, noise(7)).await?;
    let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0, -3.0, 5.0];
    let pick = move |x: i32, y: i32, c: i32| bad[(x + 2 * y + 3 * c).rem_euclid(6) as usize];
    s.paint(2, move |x, y| std::array::from_fn(|c| pick(x, y, c as i32))).await?;
    s.paint_mask(2, &COVER, move |x, y| pick(x, y / 6, 0)).await?;
    s.check("colour, alpha and mask").await
}

async fn offsets(rc: &RasterClient) -> Result<(), String> {
    let at = |offset| Layer { content: Content::pixels(offset), ..pixels(2) };
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), at([-37, 101])]).await?;
    s.paint(1, noise(8)).await?;
    // With a hole at (0, 0), tiles before the origin, and one that is never on the canvas.
    s.paint_at(2, &[(-1, 0), (0, -1), (1, 0), (0, 1), (9, 9)], noise(9)).await?;
    s.check("moved, with a hole").await?;
    for offset in [[256, -256], [1, 269], [299, 0], [-4_000_000, 4_000_000], [130, 40]] {
        s.apply(vec![GraphDelta::Set(at(offset))]).await?;
        s.check(&format!("moved to {offset:?}")).await?;
    }
    Ok(())
}

fn placed(matrix: Matrix, sampling: Sampling) -> Content {
    Content::Pixels { offset: [0, 0], transform: Some(Transform { matrix, sampling }), repeat: None }
}

/// Turned by `degrees` and scaled, then moved.
fn turned(degrees: f64, scale: f64, [x, y]: [f64; 2]) -> Matrix {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [[cos * scale, -sin * scale, x], [sin * scale, cos * scale, y], [0.0, 0.0, 1.0]]
}

type Matrix = [[f64; 3]; 3];

/// Without shrinking by half or more, where engines are free in how they average.
async fn transforms(rc: &RasterClient) -> Result<(), String> {
    let quarter = [[0.0, -1.0, 280.0], [1.0, 0.0, -20.0], [0.0, 0.0, 1.0]];
    let double = [[2.0, 0.0, -90.0], [0.0, 2.0, 30.0], [0.0, 0.0, 1.0]];
    let mirrored = [[-1.0, 0.0, 250.0], [0.0, 1.0, 9.0], [0.0, 0.0, 1.0]];
    let general = [
        ("turned", turned(33.0, 1.2, [140.3, 20.0])),
        ("a little smaller", turned(-8.0, 0.7, [30.0, 60.6])),
        ("slanted and stretched", [[1.7, 0.4, 5.5], [0.0, 0.8, 12.25], [0.0, 0.0, 1.0]]),
        ("in perspective", [[1.3, 0.2, 10.0], [0.1, 1.4, 8.0], [0.0008, 0.0005, 1.0]]),
        ("many times larger", turned(12.0, 31.0, [-900.0, -1200.0])),
    ];
    for depth in [Depth::U8, Depth::F32] {
        let mut s = Shown::open(rc, spec(depth), vec![pixels(1), pixels(2)]).await?;
        s.paint(1, noise(100)).await?;
        // With a hole, and tiles before the origin.
        s.paint_at(2, &[(-1, 0), (0, 0), (0, 1), (1, 1)], noise(101)).await?;
        for (what, matrix) in [("a quarter turn", quarter), ("twice the size", double), ("mirrored", mirrored)] {
            for sampling in Sampling::ALL {
                s.set(2, |l| l.content = placed(matrix, sampling)).await?;
                s.check(&format!("{depth:?}: {what}, {sampling:?}")).await?;
            }
        }
        for (what, matrix) in general {
            // On random pixels a rounding error can pick the neighbour of the nearest one.
            for sampling in [Sampling::Linear, Sampling::Cubic] {
                s.set(2, |l| l.content = placed(matrix, sampling)).await?;
                s.check(&format!("{depth:?}: {what}, {sampling:?}")).await?;
            }
        }
        let transform = Some(Transform { matrix: general[0].1, sampling: Sampling::Cubic });
        s.set(2, |l| l.content = Content::Pixels { offset: [-60, 45], transform, repeat: None }).await?;
        s.check(&format!("{depth:?}: turned, then moved")).await?;
    }
    Ok(())
}

async fn shrinking(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, DocSpec { width: 100, ..spec(Depth::U8) }, vec![pixels(1), pixels(2)]).await?;
    s.paint(1, smooth(0.1)).await?;
    // Larger than the canvas at every scale here, so that no edge shows.
    let around: Vec<_> = (-6..6).flat_map(|ty| (-6..6).map(move |tx| (tx, ty))).collect();
    // A quarter as steep as usual, so that it is as steep as usual at a quarter of its size.
    s.paint_at(2, &around, |x, y| smooth(0.3)(x.div_euclid(4), y.div_euclid(4))).await?;
    for (what, matrix) in [
        ("a quarter", turned(20.0, 0.25, [150.0, 130.0])),
        ("much lower", [[0.9, 0.1, 150.0], [0.0, 0.2, 130.0], [0.0, 0.0, 1.0]]),
        ("in perspective", [[0.6, 0.0, 150.0], [0.0, 0.5, 130.0], [0.0004, 0.0003, 1.0]]),
        ("larger, for the previews", turned(50.0, 1.5, [150.0, 130.0])),
    ] {
        for sampling in Sampling::ALL {
            s.set(2, |l| l.content = placed(matrix, sampling)).await?;
            s.check_roughly(&format!("{what}, {sampling:?}")).await?;
            for level in [2, 4] {
                s.check_preview(level).await.map_err(|e| format!("{what}, {sampling:?}: {e}"))?;
            }
        }
    }
    // An engine that picks pixels instead of averaging them shows black or white.
    s.paint_at(2, &around, |x, y| if (x + y) % 2 == 0 { [0.0, 0.0, 0.0, 1.0] } else { [1.0; 4] }).await?;
    for sampling in [Sampling::Linear, Sampling::Cubic] {
        s.set(2, |l| l.content = placed(turned(0.0, 0.25, [150.0, 130.0]), sampling)).await?;
        let tiles = s.rc.render(&mut s.doc, 0, &[(0, 0)]).await.map_err(err("render"))?;
        let colours = tiles.iter().flat_map(|(_, t)| t.chunks(TILE as usize * 4)).flat_map(|row| row[..100 * 4].chunks(4));
        if let Some(p) = colours.into_iter().find(|p| p[..3].iter().any(|v| v.abs_diff(128) > 8)) {
            return Err(format!("a fine pattern at a quarter, {sampling:?}: it is not grey but {p:?}"));
        }
    }
    Ok(())
}

async fn transformed_masks(rc: &RasterClient) -> Result<(), String> {
    let step = |matrix: Matrix, sampling, outside| {
        let transform = Some(Transform { matrix, sampling });
        steps(vec![shape(Combine::Intersect, MaskSource::Painted(Painted { id: 0, offset: [12, -7], transform, outside }))])
    };
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), Layer { mask: mask(0.4), ..pixels(2) }]).await?;
    s.paint(1, noise(102)).await?;
    s.paint(2, noise(103)).await?;
    s.paint_mask(2, &[(0, 0)], stripes).await?;
    for sampling in [Sampling::Linear, Sampling::Cubic] {
        for (what, matrix) in
            [("turned", turned(-40.0, 1.1, [20.0, 150.0])), ("in perspective", [[1.1, 0.1, 9.0], [0.0, 1.2, 8.0], [0.0009, 0.0, 1.0]])]
        {
            s.set(2, |l| l.mask = step(matrix, sampling, 0.4)).await?;
            s.check(&format!("{what}, {sampling:?}")).await?;
        }
    }
    s.set(2, |l| l.content = placed(turned(30.0, 1.0, [100.0, 0.0]), Sampling::Linear)).await?;
    s.check("with its layer, each in its own way").await
}

async fn transformed_edits(rc: &RasterClient) -> Result<(), String> {
    let small = |x, y| placed(turned(45.0, 0.3, [x, y]), Sampling::Linear);
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), Layer { content: small(200.0, 40.0), ..pixels(2) }]).await?;
    s.paint(1, flat([0.2, 0.2, 0.2, 1.0])).await?;
    s.check_roughly("before").await?;
    let large = |x, y| placed(turned(200.0, 1.4, [x, y]), Sampling::Cubic);
    s.set(2, |l| l.content = large(290.0, 250.0)).await?;
    s.check("empty").await?;
    // It ends up at the other side of the canvas.
    s.paint_at(2, &[(0, 0)], flat([1.0, 0.5, 0.0, 1.0])).await?;
    s.check("a tile").await?;
    s.set(2, |l| l.content = large(120.0, 100.0)).await?;
    s.check("transformed again: also where it was").await?;
    s.write(2, Plane::Pixels, vec![((0, 0), None)]).await?;
    s.check("the tile cleared").await?;
    let turned_mask = Painted {
        id: 0,
        offset: [0, 0],
        transform: Some(Transform { matrix: turned(180.0, 1.0, [300.0, 270.0]), sampling: Sampling::Linear }),
        outside: 0.0,
    };
    s.set(1, |l| l.mask = steps(vec![shape(Combine::Intersect, MaskSource::Painted(turned_mask))])).await?;
    s.check("a mask without tiles").await?;
    s.paint_mask(1, &[(0, 0)], |_, _| 1.0).await?;
    s.check("a tile of the mask").await
}

async fn repeats(rc: &RasterClient) -> Result<(), String> {
    let every = |repeat, transform| Content::Pixels { offset: [-37, 11], transform, repeat: Some(repeat) };
    let mut s = Shown::open(rc, DocSpec { width: 100, ..spec(Depth::U8) }, vec![pixels(1), pixels(2)]).await?;
    s.paint(1, noise(104)).await?;
    s.paint_at(2, &[(-1, -1), (0, 0), (1, 0)], noise(105)).await?;
    let turn = Transform { matrix: turned(25.0, 1.3, [70.0, 8.5]), sampling: Sampling::Linear };
    for repeat in [[1, 1], [7, 90], [256, 100], [280, 300], [2000, 3]] {
        for transform in [None, Some(turn)] {
            s.set(2, |l| l.content = every(repeat, transform)).await?;
            s.check(&format!("every {repeat:?} pixels, {}", if transform.is_some() { "turned" } else { "as it is" })).await?;
        }
    }
    s.set(2, |l| l.content = every([100, 60], None)).await?;
    s.check("before it is painted").await?;
    s.paint_at(2, &[(0, 0)], noise(106)).await?;
    s.check("painted: it changes everywhere").await?;
    // Small copies of a pattern keep its average, also when its size does not halve well.
    s.paint_at(2, &[(0, 0)], |x, y| if (x + y) % 2 == 0 { [0.1, 0.2, 0.9, 1.0] } else { [0.5, 0.4, 0.3, 1.0] }).await?;
    for repeat in [[8, 8], [14, 6], [30, 50]] {
        for sampling in [Sampling::Linear, Sampling::Cubic] {
            let transform = Some(Transform { matrix: turned(10.0, 0.2, [0.0, 0.0]), sampling });
            s.set(2, |l| l.content = every(repeat, transform)).await?;
            s.check_roughly(&format!("every {repeat:?} pixels, a fifth, {sampling:?}")).await?;
        }
    }
    Ok(())
}

async fn masks(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), Layer { mask: mask(0.0), ..pixels(2) }]).await?;
    s.paint(1, noise(10)).await?;
    s.paint(2, noise(11)).await?;
    s.check("an empty mask that hides").await?;
    s.set(2, |l| l.mask = mask(0.25)).await?;
    s.paint_mask(2, &[(0, 0)], stripes).await?;
    s.check("one tile, the rest from outside").await?;
    s.set(2, |l| l.mask = Some(Mask::plain([33, -70], 0.25))).await?;
    s.check("a mask moves on its own").await?;
    s.set(2, |l| l.mask.as_mut().unwrap().enabled = false).await?;
    s.check("switched off").await?;
    s.set(2, |l| l.mask.as_mut().unwrap().enabled = true).await?;
    s.check("switched on again, with its tiles").await?;
    s.write(2, Plane::Mask(0), vec![((0, 0), None)]).await?;
    s.check("its tile cleared").await?;
    s.paint_mask(2, &[(0, 0)], stripes).await?;
    s.set(2, |l| l.mask = None).await?;
    s.set(2, |l| l.mask = mask(0.5)).await?;
    s.check("a new mask starts without the old one's tiles").await
}

async fn groups(rc: &RasterClient) -> Result<(), String> {
    let inner = Layer { blend: BlendMode::Multiply, ..pixels(3) };
    // The group stands after one child and before the other: only its place among siblings counts.
    let layers = vec![pixels(1), within(9, pixels(2)), group(9, true), within(9, inner), pixels(4)];
    let mut s = Shown::open(rc, spec(Depth::U8), layers).await?;
    for id in 1..=3 {
        s.paint(id, noise(11 + id as u32)).await?;
    }
    s.paint_at(4, &[(1, 1)], noise(16)).await?;
    s.check("isolated").await?;
    s.set(9, |l| {
        l.opacity = 0.6;
        l.mask = mask(0.3);
    })
    .await?;
    s.paint_mask(9, &[(0, 0)], stripes).await?;
    s.check("isolated, with opacity and a mask").await?;
    s.set(9, |l| l.content = Content::Group { isolated: false }).await?;
    s.check("pass through, with opacity and a mask").await?;
    // Only layer 3's Multiply tells the two apart here: it now meets layer 1.
    s.set(2, |l| l.visible = false).await?;
    s.check("pass through, straight onto the layers below").await?;
    s.set(9, |l| {
        l.content = Content::Group { isolated: true };
        l.blend = BlendMode::Multiply;
    })
    .await?;
    s.check("an isolated group with a blend mode").await?;
    s.apply(vec![GraphDelta::Place { layer: within(9, group(8, true)), before: None }]).await?;
    s.apply(vec![GraphDelta::Place { layer: within(8, pixels(4)), before: None }]).await?;
    s.check("a layer moved into a nested group keeps its tiles").await?;
    s.set(9, |l| l.visible = false).await?;
    s.check("a hidden group hides everything in it").await
}

async fn clipping(rc: &RasterClient) -> Result<(), String> {
    let clipped = |l: Layer| Layer { clip: true, ..l };
    let top = Layer { opacity: 0.8, blend: BlendMode::Multiply, ..pixels(3) };
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), pixels(2), clipped(top), pixels(5)]).await?;
    for id in 1..=3 {
        s.paint(id, noise(20 + id as u32)).await?;
    }
    s.check("a clipped layer").await?;
    s.set(2, |l| {
        l.mask = mask(0.0);
        l.opacity = 0.5;
    })
    .await?;
    s.paint_mask(2, &COVER[..2], stripes).await?;
    s.check("the base's mask and opacity count for both").await?;
    let invert = Layer { mask: mask(0.7), ..clipped(adjust(4, Op::Invert)) };
    s.apply(vec![GraphDelta::Place { layer: invert, before: Some(LayerId(5)) }]).await?;
    s.check("a clipped adjustment on top of it").await?;
    s.set(3, |l| l.visible = false).await?;
    s.check("a hidden clipped layer").await?;
    s.set(2, |l| l.blend = BlendMode::Multiply).await?;
    s.check("the base's blend mode").await?;
    s.set(2, |l| l.visible = false).await?;
    s.check("a hidden base hides what is clipped to it").await?;
    s.apply(vec![
        GraphDelta::Set(group(2, true)),
        GraphDelta::Place { layer: within(2, pixels(6)), before: None },
        GraphDelta::Set(clipped(pixels(3))),
    ])
    .await?;
    s.paint_at(6, &[(0, 0), (1, 1)], noise(26)).await?;
    s.check("clipped to a group").await
}

async fn invert(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), adjust(2, Op::Invert), pixels(3)]).await?;
    s.paint(1, noise(30)).await?;
    s.paint_at(3, &[(0, 1)], noise(31)).await?;
    s.check("on everything below").await?;
    s.set(2, |l| {
        l.opacity = 0.7;
        l.mask = mask(1.0);
    })
    .await?;
    s.paint_mask(2, &[(0, 0)], stripes).await?;
    s.check("with opacity and a mask").await?;
    s.set(2, |l| l.blend = BlendMode::Multiply).await?;
    s.check("with a blend mode").await?;
    s.apply(vec![
        GraphDelta::Place { layer: group(9, true), before: Some(LayerId(3)) },
        GraphDelta::Set(within(9, adjust(2, Op::Invert))),
        GraphDelta::Place { layer: within(9, pixels(4)), before: Some(LayerId(2)) },
    ])
    .await?;
    s.paint_at(4, &[(0, 0)], noise(32)).await?;
    s.check("inside an isolated group").await?;
    s.set(9, |l| l.content = Content::Group { isolated: false }).await?;
    s.check("inside a pass through group").await
}

async fn levels(rc: &RasterClient) -> Result<(), String> {
    let op = |in_black, in_white, gamma, out_black, out_white| Op::Levels { in_black, in_white, gamma, out_black, out_white };
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), adjust(2, op(0.0, 1.0, 1.0, 0.0, 1.0))]).await?;
    s.paint(1, noise(33)).await?;
    s.check("neutral").await?;
    for (what, op) in [
        ("input range", op(0.2, 0.7, 1.0, 0.0, 1.0)),
        ("gamma", op(0.0, 1.0, 2.2, 0.0, 1.0)),
        ("everything, output reversed", op(0.1, 0.9, 0.6, 0.8, 0.1)),
    ] {
        s.set(2, |l| l.content = Content::Adjustment(op)).await?;
        s.check(what).await?;
    }
    Ok(())
}

async fn slope_offset_power(rc: &RasterClient) -> Result<(), String> {
    let op = |slope, offset, power| Op::SlopeOffsetPower { slope, offset, power };
    let twist = op([1.4, 0.3, 1.0], [-0.1, 0.2, 0.0], [1.0, 0.5, 2.4]);
    for depth in [Depth::U8, Depth::F32] {
        let mut s = Shown::open(rc, spec(depth), vec![pixels(1), adjust(2, twist)]).await?;
        s.paint(1, noise(82)).await?;
        s.check(&format!("{depth:?}: a value per channel")).await?;
        // Leaves the range and comes back: only F32 has kept what was outside.
        s.set(2, |l| l.content = Content::Adjustment(op([2.0; 3], [-0.5; 3], [1.0; 3]))).await?;
        s.apply(vec![GraphDelta::Place { layer: adjust(3, op([0.5; 3], [0.25; 3], [1.0; 3])), before: None }]).await?;
        s.check(&format!("{depth:?}: out of range and back")).await?;
    }
    Ok(())
}

async fn clamp_alpha(rc: &RasterClient) -> Result<(), String> {
    let layers = vec![pixels(1), group(9, true), within(9, pixels(2)), within(9, adjust(3, Op::ClampAlpha { low: 0.2, high: 0.7 }))];
    let mut s = Shown::open(rc, spec(Depth::U8), layers).await?;
    s.paint(1, noise(83)).await?;
    s.paint_at(2, &[(0, 0)], noise(84)).await?;
    s.check("a filter on a group changes its alpha").await?;
    s.set(3, |l| *l = Layer { clip: true, ..l.clone() }).await?;
    s.check("clipped, it changes nothing").await
}

async fn fills(rc: &RasterClient) -> Result<(), String> {
    let fill = |id, c| Layer::new(LayerId(id), Content::Fill(c));
    for depth in [Depth::U8, Depth::F32] {
        let mut s = Shown::open(rc, spec(depth), vec![pixels(1), fill(2, [0.2, 1.5, 0.6, 0.5])]).await?;
        s.paint(1, noise(85)).await?;
        s.check(&format!("{depth:?}: over a picture")).await?;
        s.set(2, |l| l.mask = mask(0.0)).await?;
        s.paint_mask(2, &[(1, 0)], stripes).await?;
        s.apply(vec![GraphDelta::Place { layer: Layer { clip: true, ..pixels(3) }, before: None }]).await?;
        s.paint(3, noise(86)).await?;
        s.check(&format!("{depth:?}: masked, with a layer clipped to it")).await?;
    }
    Ok(())
}

const SOFT: Band = Band { rise: [0.2, 0.45], fall: [0.6, 0.9] };
/// Hard ends that no `U8` value sits on.
const HARD: Band = Band { rise: [0.301, 0.301], fall: [0.799, 0.799] };

async fn blend_if(rc: &RasterClient) -> Result<(), String> {
    let range = |of, channel, band| BlendRange { of, channel, band };
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), pixels(2)]).await?;
    s.paint(1, noise(87)).await?;
    s.paint(2, noise(88)).await?;
    for (what, ranges) in [
        ("the layer's brightness", vec![range(MaskInput::Own, Channel::Brightness, SOFT)]),
        ("brightness below", vec![range(MaskInput::Below, Channel::Brightness, SOFT)]),
        ("hard ends", vec![range(MaskInput::Below, Channel::Green, HARD)]),
        ("ends on a value", vec![range(MaskInput::Own, Channel::Red, Band { rise: [51.0 / 255.0; 2], fall: [204.0 / 255.0; 2] })]),
        ("two at once", vec![range(MaskInput::Own, Channel::Red, SOFT), range(MaskInput::Below, Channel::Blue, SOFT)]),
    ] {
        s.set(2, |l| l.blend_if = ranges).await?;
        s.check(what).await?;
    }
    let both = vec![range(MaskInput::Own, Channel::Brightness, SOFT), range(MaskInput::Below, Channel::Green, SOFT)];
    s.set(2, |l| (l.clip, l.blend_if) = (true, both.clone())).await?;
    s.check("on a clipped layer").await?;
    s.set(2, |l| *l = Layer { blend_if: both.clone(), ..adjust(2, Op::Invert) }).await?;
    s.check("on an adjustment").await?;
    s.set(2, |l| l.clip = true).await?;
    s.check("on a clipped adjustment").await
}

async fn combined_masks(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), pixels(2)]).await?;
    s.paint(1, noise(89)).await?;
    s.paint(2, noise(90)).await?;
    s.set(2, |l| l.mask = steps(vec![])).await?;
    s.check("no steps: it shows everywhere").await?;
    let (first, second) = (painted(Combine::Intersect, 4, 0.2), |c| painted(c, 7, 0.6));
    s.set(2, |l| l.mask = steps(vec![first, second(Combine::Intersect)])).await?;
    s.paint_shape(2, 4, &[(0, 0), (1, 1)], stripes).await?;
    s.paint_shape(2, 7, &[(0, 0), (1, 0)], |x, y| stripes(y, x + 40)).await?;
    for combine in [Combine::Intersect, Combine::Add, Combine::Subtract, Combine::Exclude] {
        s.set(2, |l| l.mask = steps(vec![first, second(combine)])).await?;
        s.check(&format!("{combine:?}")).await?;
    }
    let MaskStep::Shape(last) = second(Combine::Add) else { unreachable!("a shape") };
    s.set(2, |l| l.mask = steps(vec![first, MaskStep::Shape(Shape { invert: true, ..last })])).await?;
    s.check("inverted").await?;
    s.set(2, |l| l.mask = steps(vec![second(Combine::Subtract), first])).await?;
    s.check("the other way round, each with its tiles").await?;
    s.set(2, |l| l.mask = steps(vec![first])).await?;
    s.set(2, |l| l.mask = steps(vec![first, second(Combine::Intersect)])).await?;
    s.check("one taken out and put back starts empty").await
}

async fn live_masks(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), pixels(2)]).await?;
    s.paint(1, noise(91)).await?;
    s.paint(2, noise(92)).await?;
    let edges = Band { rise: [0.05, 0.3], fall: [1.0; 2] };
    for of in [MaskInput::Below, MaskInput::Own] {
        for source in [
            MaskSource::Brightness { of, band: SOFT },
            MaskSource::Hue { of, center: 0.95, width: 0.2, softness: 0.1 },
            MaskSource::Detail { of, radius: 3, band: edges },
            MaskSource::Detail { of, radius: 270, band: edges },
        ] {
            s.set(2, |l| l.mask = steps(vec![shape(Combine::Intersect, source)])).await?;
            s.check(&format!("{source:?}")).await?;
        }
    }
    let bright = |of| shape(Combine::Intersect, MaskSource::Brightness { of, band: SOFT });
    let hue = |of| shape(Combine::Subtract, MaskSource::Hue { of, center: 0.3, width: 0.3, softness: 0.05 });
    let both = steps(vec![bright(MaskInput::Below), hue(MaskInput::Own)]);
    s.apply(vec![GraphDelta::Place { layer: Layer { clip: true, mask: both.clone(), ..pixels(3) }, before: None }]).await?;
    s.paint(3, noise(93)).await?;
    s.check("on a clipped layer and on its base").await?;
    s.set(3, |l| *l = Layer { mask: both.clone(), ..adjust(3, Op::Invert) }).await?;
    s.check("on an adjustment").await?;
    s.set(3, |l| l.clip = true).await?;
    s.check("on a clipped adjustment").await?;
    let pass = Layer { mask: steps(vec![bright(MaskInput::Below)]), ..group(9, false) };
    s.apply(vec![GraphDelta::Place { layer: pass, before: None }]).await?;
    s.apply(vec![GraphDelta::Place { layer: within(9, pixels(4)), before: None }]).await?;
    s.paint(4, noise(94)).await?;
    s.check("on a pass through group").await
}

async fn filtered_masks(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), Layer { mask: mask(0.8), ..pixels(2) }]).await?;
    s.paint(1, noise(95)).await?;
    s.paint(2, noise(96)).await?;
    s.paint_mask(2, &[(0, 0)], |x, y| f64::from(u8::from((x / 40 + y / 30) % 2 == 0))).await?;
    let first = painted(Combine::Intersect, 0, 0.8);
    let levels = Op::Levels { in_black: 0.3, in_white: 0.6, gamma: 1.0, out_black: 0.1, out_white: 0.9 };
    for (what, filters) in [
        ("inverted", vec![Op::Invert]),
        ("blurred", vec![Op::BoxBlur { radius: 11 }]),
        ("blurred twice, then tightened", vec![Op::BoxBlur { radius: 11 }, Op::BoxBlur { radius: 200 }, levels]),
    ] {
        let all = [first].into_iter().chain(filters.into_iter().map(MaskStep::Filter)).collect();
        s.set(2, |l| l.mask = steps(all)).await?;
        s.check(what).await?;
    }
    Ok(())
}

async fn edits_under_masks(rc: &RasterClient) -> Result<(), String> {
    let edges = |of| shape(Combine::Add, MaskSource::Detail { of, radius: 6, band: Band { rise: [0.0, 0.2], fall: [1.0; 2] } });
    let soft = MaskStep::Filter(Op::BoxBlur { radius: 9 });
    let live = steps(vec![painted(Combine::Intersect, 0, 0.0), edges(MaskInput::Below), soft]);
    let layers = vec![pixels(1), Layer { mask: live, ..pixels(2) }];
    let mut s = Shown::open(rc, spec(Depth::U8), layers).await?;
    s.paint(1, flat([0.2, 0.2, 0.2, 1.0])).await?;
    s.paint(2, flat([0.9, 0.5, 0.1, 1.0])).await?;
    s.check("before").await?;
    s.paint_at(1, &[(0, 0)], flat([1.0, 0.9, 0.8, 1.0])).await?;
    s.check("a tile below").await?;
    s.paint_mask(2, &[(1, 1)], |_, _| 1.0).await?;
    s.check("a tile of the mask").await?;
    s.set(1, |l| l.content = Content::pixels([0, -250])).await?;
    s.check("a layer moved below").await
}

async fn blur(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), adjust(2, Op::BoxBlur { radius: 9 })]).await?;
    s.paint(1, noise(34)).await?;
    s.check("radius 9").await?;
    s.set(2, |l| l.content = Content::Adjustment(Op::BoxBlur { radius: 280 })).await?;
    s.check("wider than a tile").await?;
    s.apply(vec![
        GraphDelta::Place { layer: group(9, true), before: None },
        GraphDelta::Place { layer: within(9, pixels(3)), before: None },
        GraphDelta::Place { layer: within(9, adjust(2, Op::BoxBlur { radius: 5 })), before: None },
    ])
    .await?;
    // Ends inside the canvas, so the blur also softens alpha.
    s.paint_at(3, &[(0, 0)], flat([0.9, 0.4, 0.1, 1.0])).await?;
    s.check("only its own group").await
}

/// Each edit is checked against what a host shows that only renders the reported area again.
async fn edits(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.check("empty").await?;
    s.paint(1, noise(40)).await?;
    s.check("painted").await?;
    s.paint_at(1, &[(1, 0)], noise(41)).await?;
    s.check("one tile painted over").await?;
    s.write(1, Plane::Pixels, vec![((0, 0), None)]).await?;
    s.check("one tile cleared").await?;
    s.apply(vec![GraphDelta::Place { layer: pixels(2), before: Some(LayerId(1)) }]).await?;
    s.paint_at(2, &[(0, 0)], noise(42)).await?;
    s.check("a layer added below").await?;
    s.set(2, |l| l.content = Content::pixels([280, 0])).await?;
    s.check("moved: also where it was").await?;
    s.set(2, |l| l.content = Content::pixels([20, 5])).await?;
    s.apply(vec![GraphDelta::Place { layer: s.doc.graph().layers[0].clone(), before: None }]).await?;
    s.check("raised to the top").await?;
    s.set(2, |l| l.opacity = 0.2).await?;
    s.check("opacity").await?;
    s.set(2, |l| l.visible = false).await?;
    s.check("hidden").await?;
    s.paint_at(2, &[(0, 0)], noise(43)).await?;
    s.set(2, |l| l.visible = true).await?;
    s.check("painted while hidden").await?;
    s.apply(vec![GraphDelta::Remove(LayerId(2))]).await?;
    s.check("removed").await?;
    s.apply(vec![GraphDelta::Place { layer: pixels(2), before: None }]).await?;
    s.check("added again: it starts empty").await?;
    s.apply(vec![]).await?;
    s.check("no edit at all").await
}

async fn edits_under_blur(rc: &RasterClient) -> Result<(), String> {
    let blur = |id, radius| adjust(id, Op::BoxBlur { radius });
    let layers = vec![pixels(1), blur(2, 6), within(9, pixels(3)), within(9, blur(4, 7)), group(9, false), blur(5, 8)];
    let mut s = Shown::open(rc, spec(Depth::U8), layers).await?;
    s.paint(1, flat([0.2, 0.2, 0.2, 1.0])).await?;
    s.check("before").await?;
    s.paint_at(1, &[(0, 0)], flat([1.0, 0.9, 0.8, 1.0])).await?;
    s.check("one tile, under three blurs").await?;
    s.paint_at(3, &[(1, 1)], flat([0.0, 1.0, 0.0, 1.0])).await?;
    s.check("one tile in the group").await?;
    s.set(3, |l| l.content = Content::pixels([0, -256])).await?;
    s.check("a layer moved in the group").await
}

fn expect<T: std::fmt::Debug>(what: &str, kind: &str, got: Result<T, PortError>, ok: fn(&PortError) -> bool) -> Result<(), String> {
    match got {
        Err(e) if ok(&e) => Ok(()),
        other => Err(format!("{what} returned {other:?}, expected {kind}")),
    }
}

pub(crate) fn expect_invalid<T: std::fmt::Debug>(what: &str, got: Result<T, PortError>) -> Result<(), String> {
    expect(what, "InvalidRequest", got, |e| matches!(e, PortError::InvalidRequest(_)))
}

/// Past [`RasterClient`], which would refuse bad requests itself.
pub(crate) async fn raw(rc: &RasterClient, req: Request) -> Result<Reply, PortError> {
    rc.client.call(req, CallOptions::default()).await
}

async fn refused_edits(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), Layer { clip: true, ..pixels(2) }]).await?;
    s.paint(1, noise(50)).await?;
    s.paint(2, noise(51)).await?;
    s.check("before").await?;
    let hide = GraphDelta::Set(Layer { visible: false, ..pixels(1) });
    for (what, bad) in [
        ("a layer that does not exist", GraphDelta::Set(pixels(77))),
        ("a place before nothing", GraphDelta::Place { layer: pixels(3), before: Some(LayerId(77)) }),
        ("a parent that does not exist", GraphDelta::Place { layer: within(77, pixels(3)), before: None }),
        ("a parent that is no group", GraphDelta::Place { layer: within(1, pixels(3)), before: None }),
        ("a group in itself", GraphDelta::Place { layer: within(3, group(3, true)), before: None }),
        ("removing the base of a clipped layer", GraphDelta::Remove(LayerId(1))),
        ("opacity over 1", GraphDelta::Set(Layer { opacity: 1.5, ..pixels(1) })),
        ("opacity that is no number", GraphDelta::Set(Layer { opacity: f32::NAN, ..pixels(1) })),
        ("a transform that flattens", GraphDelta::Set(Layer { content: placed([[1.0; 3]; 3], Sampling::Linear), ..pixels(1) })),
        ("an offset out of range", GraphDelta::Set(Layer { content: Content::pixels([i32::MIN, 0]), ..pixels(1) })),
    ] {
        let deltas = vec![hide.clone(), bad];
        expect_invalid(what, raw(rc, Request::ApplyDelta { doc: s.doc.id(), deltas }).await)?;
        s.forget_all();
        s.check(&format!("after {what}")).await?;
    }
    Ok(())
}

async fn bad_requests(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.paint(1, noise(52)).await?;
    let doc = s.doc.id();
    let clear = |doc, layer, plane, tx| Request::WriteTile { doc, layer: LayerId(layer), plane, tx, ty: 0, tile: None };
    expect_invalid("a tile for no document", raw(rc, clear(u64::MAX, 1, Plane::Pixels, 0)).await)?;
    expect_invalid("a tile for no layer", raw(rc, clear(doc, 77, Plane::Pixels, 0)).await)?;
    expect_invalid("a tile for no mask", raw(rc, clear(doc, 1, Plane::Mask(0), 0)).await)?;
    expect_invalid("a tile too far out", raw(rc, clear(doc, 1, Plane::Pixels, i32::MIN)).await)?;
    let deltas = vec![];
    expect_invalid("an edit of no document", raw(rc, Request::ApplyDelta { doc: u64::MAX, deltas }).await)?;

    let out = rc.pool.alloc_write().map_err(err("alloc"))?;
    let render = |doc, level, tx, out| Request::RenderTile { doc, level, tx, ty: 0, out };
    expect_invalid("a tile outside the grid", raw(rc, render(doc, 0, 2, out)).await)?;
    expect_invalid("a tile outside a preview's grid", raw(rc, render(doc, 1, 1, out)).await)?;
    expect_invalid("a level that does not exist", raw(rc, render(doc, MAX_LEVEL + 1, 0, out)).await)?;
    expect_invalid("a render of no document", raw(rc, render(u64::MAX, 0, 0, out)).await)?;
    let sealed = rc.pool.seal(out).map_err(err("seal"))?;
    expect_invalid("a render into a read lease", raw(rc, render(doc, 0, 0, sealed)).await)?;
    rc.pool.release(sealed).map_err(err("release"))?;

    let open = |spec: DocSpec| Request::SetDocument { doc: u64::MAX, spec, graph: Graph::default() };
    expect_invalid("a canvas without pixels", raw(rc, open(DocSpec { width: 0, ..spec(Depth::U8) })).await)?;
    let side = MAX_PIXELS.isqrt() as u32 + 1;
    let huge = raw(rc, open(DocSpec { width: side, height: side, ..spec(Depth::U8) })).await;
    expect("a canvas over the limit", "ResourceLimit", huge, |e| matches!(e, PortError::ResourceLimit(_)))?;
    s.check("still serving").await
}

async fn undeclared(rc: &RasterClient) -> Result<(), String> {
    let declared = rc.client.hello().ok_or("no handshake")?.capabilities;
    let lacks = |capability: &str| !declared.iter().any(|d| d == capability);
    let mut refused = vec![];
    for mode in BlendMode::ALL {
        if mode.capability().is_some_and(lacks) {
            refused.push((format!("{mode:?}"), Depth::U8, Layer { blend: mode, ..pixels(1) }));
        }
    }
    for composite in Composite::ALL {
        if composite.capability().is_some_and(lacks) {
            refused.push((format!("{composite:?}"), Depth::U8, Layer { composite, ..pixels(1) }));
        }
    }
    let ranged = vec![BlendRange { of: MaskInput::Own, channel: Channel::Red, band: Band::ALL }];
    let live = shape(Combine::Add, MaskSource::Brightness { of: MaskInput::Own, band: Band::ALL });
    for (capability, layer) in [
        (TRANSFORM, Layer { content: placed(turned(1.0, 1.0, [0.0; 2]), Sampling::Linear), ..pixels(1) }),
        (REPEAT, Layer { content: Content::Pixels { offset: [0, 0], transform: None, repeat: Some([9, 9]) }, ..pixels(1) }),
        (BLEND_IF, Layer { blend_if: ranged, ..pixels(1) }),
        (LIVE_MASK, Layer { mask: steps(vec![live]), ..pixels(1) }),
        (MASK_FILTER, Layer { mask: steps(vec![MaskStep::Filter(Op::Invert)]), ..pixels(1) }),
    ] {
        if lacks(capability) {
            refused.push((capability.into(), Depth::U8, layer));
        }
    }
    for op in [
        Op::Invert,
        Op::Levels { in_black: 0.0, in_white: 1.0, gamma: 1.0, out_black: 0.0, out_white: 1.0 },
        Op::BoxBlur { radius: 1 },
        Op::SlopeOffsetPower { slope: [1.0; 3], offset: [0.0; 3], power: [1.0; 3] },
        Op::ClampAlpha { low: 0.0, high: 1.0 },
    ] {
        if lacks(op.capability()) {
            refused.push((format!("{op:?}"), Depth::U8, adjust(1, op)));
        }
    }
    for depth in [Depth::U16, Depth::F32] {
        if depth.capability().is_some_and(lacks) {
            refused.push((format!("{depth:?}"), depth, pixels(1)));
        }
    }
    let doc = rc.create(spec(Depth::U8), Graph { layers: vec![pixels(1)] }).await.map_err(err("create"))?;
    if lacks(BRUSH) {
        let begin = strokes::begin(doc.id(), LayerId(1), Plane::Pixels, Setup::default());
        expect(BRUSH, "Unsupported", raw(rc, begin).await, |e| matches!(e, PortError::Unsupported(_)))?;
    }
    let unsupported = |e: &PortError| matches!(e, PortError::Unsupported(_));
    for (what, depth, layer) in refused {
        let graph = Graph { layers: vec![layer.clone()] };
        expect(&what, "Unsupported", raw(rc, Request::SetDocument { doc: u64::MAX, spec: spec(depth), graph }).await, unsupported)?;
        if depth == Depth::U8 {
            let deltas = vec![GraphDelta::Set(layer)];
            expect(&what, "Unsupported", raw(rc, Request::ApplyDelta { doc: doc.id(), deltas }).await, unsupported)?;
        }
    }
    rc.close(doc).await.map_err(err("close"))
}

async fn previews(rc: &RasterClient) -> Result<(), String> {
    // Large enough that level 1 still has more than one tile.
    let size = DocSpec { width: 700, height: 530, ..spec(Depth::U8) };
    let cover: Vec<_> = (0..3).flat_map(|ty| (0..3).map(move |tx| (tx, ty))).collect();
    let mut s = Shown::open(rc, size, vec![pixels(1), Layer { opacity: 0.5, ..pixels(2) }]).await?;
    s.paint_at(1, &cover, smooth(0.0)).await?;
    s.paint_at(2, &cover, smooth(0.4)).await?;
    for level in [1, 2, 3] {
        s.check_preview(level).await?;
    }
    s.set(2, |l| l.opacity = 1.0).await?;
    s.check_preview(1).await.map_err(|e| format!("after an edit: {e}"))?;
    // Every other pixel black: a preview that skips pixels is all black or all white.
    s.paint_at(2, &cover, |x, y| if (x + y) % 2 == 0 { [0.0, 0.0, 0.0, 1.0] } else { [1.0; 4] }).await?;
    for level in [1, 4, MAX_LEVEL] {
        s.check_preview(level).await.map_err(|e| format!("a fine pattern: {e}"))?;
    }
    Ok(())
}

async fn separate_documents(rc: &RasterClient) -> Result<(), String> {
    let mut a = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    let mut b = Shown::open(rc, DocSpec { width: 40, height: 600, ..spec(Depth::U8) }, vec![pixels(1)]).await?;
    a.paint(1, noise(60)).await?;
    b.paint_at(1, &[(0, 0), (0, 1), (0, 2)], noise(61)).await?;
    a.check("the first").await?;
    b.check("the second").await?;
    a.set(1, |l| l.opacity = 0.5).await?;
    b.forget_all();
    b.check("the second, after an edit of the first").await?;
    let id = a.doc.id();
    rc.close(a.doc.clone()).await.map_err(err("close"))?;
    expect_invalid("an edit of a closed document", raw(rc, Request::ApplyDelta { doc: id, deltas: vec![] }).await)?;
    raw(rc, Request::Close { doc: id }).await.map_err(err("close twice"))?;
    b.forget_all();
    b.check("the second, after the first was closed").await
}

async fn color_spaces(rc: &RasterClient) -> Result<(), String> {
    // A header and nothing else: the port promises no more than that it is looked at.
    let mut icc = vec![0; 132];
    icc[..4].copy_from_slice(&132u32.to_be_bytes());
    icc[36..40].copy_from_slice(b"acsp");
    for color_space in [
        ColorSpace::LinearSrgb,
        ColorSpace::Icc(icc),
        ColorSpace::Cicp([9, 16, 0, 1]),
        ColorSpace::Gamma { gama: 45470, chrm: Some([31270, 32900, 64000, 33000, 21000, 71000, 15000, 6000]) },
    ] {
        let what = format!("{color_space:?}").chars().take(12).collect::<String>();
        let mut s = Shown::open(rc, DocSpec { color_space, ..spec(Depth::U8) }, vec![pixels(1), pixels(2)]).await?;
        s.paint(1, noise(62)).await?;
        s.paint(2, noise(63)).await?;
        s.check(&format!("{what}: blended as stored")).await?;
    }
    Ok(())
}

pub(crate) async fn crash_now(rc: &RasterClient) -> Result<(), String> {
    match raw(rc, Request::Debug(DebugOp::CrashNow)).await {
        Err(PortError::AdapterLost(_)) => Ok(()),
        other => Err(format!("a crash returned {other:?}, expected AdapterLost")),
    }
}

async fn crash(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), Layer { mask: mask(0.4), ..pixels(2) }]).await?;
    s.paint(1, noise(64)).await?;
    s.paint(2, noise(65)).await?;
    let half = mask_tile(Depth::U8, (0, 0), &stripes);
    s.write(2, Plane::Mask(0), vec![((0, 0), Some(half))]).await?;
    crash_now(rc).await?;
    s.check("rendered by the new adapter").await?;
    crash_now(rc).await?;
    s.set(2, |l| l.opacity = 0.5).await?;
    s.check("edited in the new adapter").await
}

async fn choose_devices(rc: &RasterClient) -> Result<(), String> {
    let devices = rc.devices().await.map_err(err("list devices"))?;
    if !devices.iter().any(|d| !d.kind.is_gpu()) {
        return Err(format!("there is no CPU in {devices:?}"));
    }
    let ids: HashSet<_> = devices.iter().map(|d| &d.id).collect();
    if ids.len() != devices.len() || devices.iter().any(|d| !d.has_valid_id() || d.name.is_empty()) {
        return Err(format!("ids must be unique and in the shared form, and names not empty: {devices:?}"));
    }
    if rc.devices().await.map_err(err("list devices again"))? != devices {
        return Err("a second list differs from the first".into());
    }
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.paint(1, noise(70)).await?;
    s.check("before any choice").await?;
    let uses = |got: &Device, want: &Device| if got == want { Ok(()) } else { Err(format!("chose {want:?}, it uses {got:?}")) };
    // Through all of them and back to the first: an open document comes along.
    for device in devices.iter().chain(&devices[..1]) {
        uses(&rc.use_device(choose(device)).await.map_err(err("use a device"))?, device)?;
        s.forget_all();
        s.check(&format!("moved to {}", device.name)).await?;
    }
    let auto = rc.use_device(DeviceChoice::Auto).await.map_err(err("automatic"))?;
    if !devices.contains(&auto) {
        return Err(format!("automatic chose {auto:?}, which is not in the list"));
    }
    s.forget_all();
    s.check("automatic").await?;
    let some_cpu = rc.use_device(DeviceChoice::Cpu { id: None, threads: Some(1) }).await.map_err(err("any CPU, one thread"))?;
    if some_cpu.kind.is_gpu() {
        return Err(format!("asked for a CPU, it uses {some_cpu:?}"));
    }
    let nowhere = Device::gpu_id(0, 0, u32::MAX);
    let no_cpu = Device::cpu_id(u32::MAX);
    for choice in [
        DeviceChoice::Gpu { id: nowhere },
        DeviceChoice::Cpu { id: Some(no_cpu), threads: None },
        DeviceChoice::Cpu { id: None, threads: Some(0) },
    ] {
        expect_invalid(&format!("{choice:?}"), raw(rc, Request::Device(DeviceRequest::Use { choice })).await)?;
    }
    s.forget_all();
    s.check("still on the last one after refused choices").await
}

async fn lose_devices(rc: &RasterClient) -> Result<(), String> {
    let devices = rc.devices().await.map_err(err("list devices"))?;
    let lose = || raw(rc, Request::Debug(DebugOp::LoseDevice));
    for gpu in devices.iter().filter(|d| d.kind.is_gpu()) {
        rc.use_device(choose(gpu)).await.map_err(err("use a GPU"))?;
        let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
        s.paint(1, noise(71)).await?;
        s.check("before").await?;
        lose().await.map_err(err("lose the device"))?;
        for _ in 0..2 {
            match raw(rc, Request::ApplyDelta { doc: s.doc.id(), deltas: vec![] }).await {
                Ok(Reply::Device(DeviceReply::Lost { .. })) => {}
                other => return Err(format!("an edit on a lost {} returned {other:?}, expected Lost", gpu.name)),
            }
        }
        s.set(1, |l| l.opacity = 0.5).await?;
        s.check("an edit after the loss").await?;
        match rc.device() {
            Some(d) if !d.device.kind.is_gpu() && d.fell_back.is_some() => {}
            other => return Err(format!("after losing {} the client reports {other:?}", gpu.name)),
        }
    }
    Ok(())
}
