// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `raster-engine` as a [`Handler`] for the raster port (`docs/design-raster-port.md`), usable out of
//! process (`main.rs`) and in process (tests).
//!
//! It starts on the CPU and moves to a GPU when told to (`devices.rs`): one tile per request thread. Its copy of a document does not
//! survive a restart; the host sends it again.
//!
//! Do not enable debug ops in process: `CrashNow` acts on the whole process, which in process is the
//! host.

mod convert;
mod devices;
mod documents;
mod selections;
mod strokes;

use abyss_hadal_port_raster::{
    BLEND_IF, BRUSH, BlendMode, Composite, DebugOp, Depth, FILL, ImageLease, LIVE_MASK, MASK_FILTER, REPEAT, RasterPort, Reply, Request,
    SELECTION, TRANSFORM,
};
use brush_engine::Image;
use documents::Documents;
use port_harness::adapter::{AdapterArgs, Handler, RequestCtx};
use port_harness::device::{DeviceChoice, DeviceReply, DeviceRequest};
use port_harness::pool::{Access, AdapterPool, Lease};
use port_harness::wire::Hello;
use port_harness::{PortDescriptor, PortError, Version, fnv1a64};
use raster_engine::Lost;
use selections::{is_long, now_and_then};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// The manifests that go with the adapter. It reports the hash of the one whose `args` match its own,
/// which the supervisor compares with the file it read.
pub const MANIFEST: &[u8] = include_bytes!("../raster.toml");
pub const MANIFEST_DEBUG: &[u8] = include_bytes!("../raster-debug.toml");
pub const MANIFEST_FAKE_MAJOR: &[u8] = include_bytes!("../raster-fake-major.toml");
const MANIFESTS: &[(&[&str], &[u8])] =
    &[(&[], MANIFEST), (&["--debug-ops"], MANIFEST_DEBUG), (&["--fake-major", "2"], MANIFEST_FAKE_MAJOR)];

/// Granularity of `DebugOp::Sleep`.
const CHUNK_MS: u32 = 50;

const OPS: [&str; 5] =
    ["raster.op.invert", "raster.op.levels", "raster.op.box-blur", "raster.op.slope-offset-power", "raster.op.clamp-alpha"];

pub struct RasterEngine {
    debug_ops: bool,
    fake_major: Option<u32>,
    manifest_hash: u64,
    documents: Documents,
    slots: Slots,
}

impl RasterEngine {
    /// For in-process use and tests. Reports the plain manifest's hash.
    pub fn new(debug_ops: bool, fake_major: Option<u32>) -> RasterEngine {
        RasterEngine {
            debug_ops,
            fake_major,
            manifest_hash: fnv1a64(MANIFEST),
            documents: Documents::default(),
            slots: Slots { state: Mutex::new(SlotState { busy: 0, limit: threads() }), freed: Condvar::new() },
        }
    }

    /// The manifest's extra arguments, which must be exactly those of a bundled manifest.
    pub fn from_args(args: &AdapterArgs) -> Result<RasterEngine, String> {
        let (known, manifest) = MANIFESTS
            .iter()
            .find(|(known, _)| args.extra == *known)
            .ok_or_else(|| format!("unknown arguments {:?}; use none, --debug-ops or --fake-major 2", args.extra))?;
        let engine = RasterEngine::new(known.contains(&"--debug-ops"), known.contains(&"--fake-major").then_some(2));
        Ok(RasterEngine { manifest_hash: fnv1a64(manifest), ..engine })
    }

    fn device(&self, req: DeviceRequest) -> Result<DeviceReply, PortError> {
        match req {
            DeviceRequest::List => Ok(DeviceReply::Devices { devices: devices::all(self.debug_ops).into_iter().map(|(d, _)| d).collect() }),
            DeviceRequest::Use { choice } => {
                let (device, gpu) = devices::start(&choice, self.debug_ops)?;
                let limit = choice.threads().map_or(threads(), |n| n.min(threads()));
                self.slots.set_limit(limit);
                self.documents.move_to(gpu, if choice == DeviceChoice::Auto { threads() } else { 0 });
                Ok(DeviceReply::Using { device })
            }
        }
    }

    /// Why nothing about documents can be answered, if the GPU in use is gone.
    fn lost(&self) -> Option<Reply> {
        self.documents.gpu()?.state().err().map(lost)
    }

    fn debug(&self, op: DebugOp, ctx: &RequestCtx<'_, RasterPort>) -> Result<Reply, PortError> {
        if !self.debug_ops {
            return Err(PortError::Unsupported("debug ops (start the adapter with --debug-ops)".into()));
        }
        match op {
            DebugOp::LoseDevice => match self.documents.gpu() {
                Some(gpu) => gpu.lose(),
                None => return Err(PortError::Unsupported("losing a CPU".into())),
            },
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
}

/// Hardware threads, which is also how many requests run at once.
fn threads() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(u32::MAX))
}

fn lost(Lost(reason): Lost) -> Reply {
    Reply::Device(DeviceReply::Lost { reason })
}

/// Keeps the threads that compute within the user's limit: requests past it wait.
struct Slots {
    state: Mutex<SlotState>,
    freed: Condvar,
}

struct SlotState {
    busy: u32,
    limit: u32,
}

/// Threads taken, given back when dropped.
struct Slot<'a>(&'a Slots, u32);

impl Slots {
    fn lock(&self) -> MutexGuard<'_, SlotState> {
        // Two numbers, so a poisoned lock is still usable.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_limit(&self, limit: u32) {
        self.lock().limit = limit;
        self.freed.notify_all();
    }

    fn take(&self) -> Slot<'_> {
        let mut state = self.freed.wait_while(self.lock(), |s| s.busy >= s.limit).unwrap_or_else(|e| e.into_inner());
        state.busy += 1;
        Slot(self, 1)
    }

    /// Every thread that is free, at least one.
    fn take_free(&self) -> Slot<'_> {
        self.take_free_but(0)
    }

    /// The same, but leaves `others` of them if it can.
    fn take_free_but(&self, others: u32) -> Slot<'_> {
        let mut state = self.freed.wait_while(self.lock(), |s| s.busy >= s.limit).unwrap_or_else(|e| e.into_inner());
        let free = (state.limit - state.busy).saturating_sub(others).max(1);
        state.busy += free;
        Slot(self, free)
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.lock().busy -= self.1;
        self.0.freed.notify_all();
    }
}

fn pool<'a>(ctx: &RequestCtx<'a, RasterPort>) -> Result<&'a AdapterPool, PortError> {
    ctx.pool.ok_or_else(|| PortError::InvalidRequest("no shared pool: the host sent none in Accept".into()))
}

fn want(lease: Lease, access: Access) -> Result<Lease, PortError> {
    if lease.access == access { Ok(lease) } else { Err(PortError::InvalidRequest(format!("{lease:?} is not a {access:?} lease"))) }
}

fn brush_image(image: ImageLease, ctx: &RequestCtx<'_, RasterPort>) -> Result<Image, PortError> {
    let slot = pool(ctx)?.read(want(image.px, Access::Read)?)?;
    let bytes = usize::try_from(u64::from(image.width) * u64::from(image.height)).ok().and_then(|n| slot.get(..n));
    let bytes = bytes.ok_or_else(|| PortError::InvalidRequest("the lease is too small for the image".into()))?;
    Image::new(image.width, image.height, bytes.to_vec()).map_err(PortError::InvalidRequest)
}

impl Handler<RasterPort> for RasterEngine {
    fn hello(&self) -> Hello {
        let version = env!("CARGO_PKG_VERSION").to_string();
        let modes = BlendMode::ALL.iter().filter_map(|m| m.capability()).chain(Composite::ALL.iter().filter_map(|c| c.capability()));
        let depths = [Depth::U16, Depth::F32].into_iter().filter_map(Depth::capability);
        let debug = self.debug_ops.then_some("debug.ops");
        Hello {
            // Filled in by the runtime.
            wire_version: 0,
            port: RasterPort::NAME.into(),
            port_version: Version { major: self.fake_major.unwrap_or(RasterPort::VERSION.major), ..RasterPort::VERSION },
            adapter: "hadal-adapter-raster".into(),
            adapter_version: version.clone(),
            engine: "raster-engine".into(),
            engine_version: version,
            engine_licence: "GPL-3.0-or-later".into(),
            capabilities: modes
                .chain(OPS)
                .chain([BLEND_IF, BRUSH, FILL, LIVE_MASK, MASK_FILTER, TRANSFORM, REPEAT, SELECTION])
                .chain(depths)
                .chain(debug)
                .map(String::from)
                .collect(),
            max_concurrency: threads(),
            manifest_id: "hadal.adapter.raster".into(),
            manifest_hash: self.manifest_hash,
            // Filled in by the runtime.
            pid: 0,
        }
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, RasterPort>) -> Result<Reply, PortError> {
        if !matches!(req, Request::Device(_) | Request::Debug(_))
            && let Some(reply) = self.lost()
        {
            return Ok(reply);
        }
        match req {
            Request::Device(req) => self.device(req).map(Reply::Device),
            Request::SetDocument { doc, spec, graph } => self.documents.open(doc, spec, graph).map(|()| Reply::Done),
            Request::ApplyDelta { doc, deltas } => self.documents.apply(doc, &deltas).map(|dirty| Reply::Applied { dirty }),
            Request::WriteTile { doc, layer, plane, tx, ty, tile } => {
                let tile = tile.map(|t| pool(ctx)?.read(want(t, Access::Read)?)).transpose()?;
                self.documents.write_tile(doc, layer, plane, (tx, ty), tile).map(|dirty| Reply::Applied { dirty })
            }
            Request::RenderTile { doc, level, tx, ty, out } => {
                let buf = pool(ctx)?.write(want(out, Access::Write)?)?;
                let _slot = self.slots.take();
                if ctx.cancelled() {
                    return Err(PortError::Cancelled);
                }
                Ok(self.documents.render_tile(doc, level, (tx, ty), buf)?.map_or_else(lost, |()| Reply::Rendered { out }))
            }
            Request::StrokeBegin { doc, stroke, layer, plane, setup, images } => {
                let mut read = [None, None, None];
                for (to, image) in read.iter_mut().zip(images) {
                    *to = image.map(|i| brush_image(i, ctx)).transpose()?;
                }
                Ok(self.documents.begin_stroke((doc, stroke), layer, plane, &setup, read)?.map_or_else(lost, |()| Reply::Done))
            }
            Request::StrokeAdd { doc, stroke, points } => {
                let slot = self.slots.take_free();
                let done = self.documents.add_to_stroke((doc, stroke), &points, slot.1 as usize)?;
                Ok(done.map_or_else(lost, |dirty| Reply::Applied { dirty }))
            }
            Request::StrokeEnd { doc, stroke } => {
                let slot = self.slots.take_free();
                let done = self.documents.end_stroke((doc, stroke), slot.1 as usize)?;
                Ok(done.map_or_else(lost, |(dirty, tiles)| Reply::Painted { dirty, tiles }))
            }
            Request::StrokeCancel { doc, stroke } => self.documents.cancel_stroke((doc, stroke)).map(|dirty| Reply::Applied { dirty }),
            Request::ReadTile { doc, layer, plane, tx, ty, out } => {
                let buf = pool(ctx)?.write(want(out, Access::Write)?)?;
                let there = self.documents.read_tile(doc, layer, plane, (tx, ty), buf)?;
                Ok(if there { Reply::Rendered { out } } else { Reply::Done })
            }
            Request::Select { doc, step } => {
                let slot = self.slots.take_free_but(is_long(&step).into());
                let going = now_and_then(|| ctx.progress(0, 0));
                self.documents.select(doc, &step, slot.1 as usize, &going).map(|(full, partly)| Reply::Selected { full, partly })
            }
            Request::WriteSelection { doc, tx, ty, tile } => {
                let tile = tile.map(|t| pool(ctx)?.read(want(t, Access::Read)?)).transpose()?;
                self.documents.write_selection(doc, (tx, ty), tile).map(|()| Reply::Done)
            }
            Request::ReadSelection { doc, tx, ty, out } => {
                let buf = pool(ctx)?.write(want(out, Access::Write)?)?;
                let there = self.documents.read_selection(doc, (tx, ty), buf)?;
                Ok(if there { Reply::Rendered { out } } else { Reply::Done })
            }
            Request::Fill { doc, layer, plane, paint } => {
                let slot = self.slots.take_free();
                let going = now_and_then(|| ctx.progress(0, 0));
                let (dirty, tiles) = self.documents.fill(doc, layer, plane, &paint, slot.1 as usize, &going)?;
                Ok(Reply::Painted { dirty, tiles })
            }
            Request::Close { doc } => {
                self.documents.close(doc);
                Ok(Reply::Done)
            }
            Request::Debug(op) => self.debug(op, ctx),
        }
    }
}
