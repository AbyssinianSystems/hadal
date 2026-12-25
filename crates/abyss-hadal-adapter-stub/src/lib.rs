// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub engine as a [`Handler`], usable out of process (`main.rs`) and in process
//! (`Launch::InProcess`, conformance baseline). Slice 4.
//!
//! - Pixels: stub files (`HSTB` header); a malformed file is `EngineError`.
//! - Render: invert, then multiply by the tint in linear light, per tile into the write lease.
//! - Debug ops only with `--debug-ops`; `--fake-major N` reports port major N (rejection test).
//! - Devices: the CPU, with a limit on threads. `--pretend-gpu` adds a GPU that is the CPU under
//!   another name, so the device setting can be tested on a machine without one (ADR-049).
//! - The decoded pixels and state per document are a rebuildable cache (design 2.1): after a
//!   restart the host's `SetState` re-reads the source.
//! - Files only through handles the host grants (`RequestCtx::file`): the adapter opens no
//!   path itself, so it runs with no filesystem rights in its sandbox (archive issue #71).
//!
//! Do not enable debug ops in process: `CrashNow` and `HangProcess` act on the whole process,
//! which in process is the host.

mod file;
mod hang;
mod render;
#[cfg(test)]
mod tests;

use abyss_hadal_port_stub::{DebugOp, Reply, Request, Stub, StubState, TILE_BYTES, apply_delta, tile_grid};
use port_harness::adapter::{AdapterArgs, Handler, RequestCtx};
use port_harness::device::{Device, DeviceChoice, DeviceKind, DeviceReply, DeviceRequest};
use port_harness::fnv1a64;
use port_harness::grant::FileRef;
use port_harness::pool::{Access, Lease};
use port_harness::wire::Hello;
use port_harness::{PortDescriptor, PortError, Version};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The manifests shipped with the adapter and the `args` each one passes. The adapter reports
/// the hash of the one whose `args` match its own extra arguments (the harness passes no
/// manifest path), so the supervisor's comparison with the file it read holds byte for byte.
const MANIFESTS: &[(&[&str], &[u8])] = &[
    (&[], include_bytes!("../stub.toml")),
    (&["--debug-ops", "--pretend-gpu"], include_bytes!("../stub-debug.toml")),
    (&["--fake-major", "2"], include_bytes!("../stub-fake-major.toml")),
];

pub const MANIFEST_ID: &str = "hadal.adapter.stub";

/// Granularity of the cancellable sleeps (export, `DebugOp::Sleep`).
const CHUNK_MS: u32 = 50;

/// The `fnv1a64` of the bundled manifest whose `args` equal `extra`; the plain `stub.toml`
/// when none matches.
pub fn manifest_hash_for(extra: &[String]) -> u64 {
    let bytes = MANIFESTS
        .iter()
        .find(|(args, _)| args.len() == extra.len() && args.iter().zip(extra).all(|(a, b)| a == b))
        .map_or(MANIFESTS[0].1, |(_, bytes)| bytes);
    fnv1a64(bytes)
}

struct Doc {
    source: String,
    width: u32,
    height: u32,
    rgba: Arc<Vec<u8>>,
    state: StubState,
    /// For `state`. Building them costs more than rendering a small tile, so once per change.
    luts: Arc<render::Luts>,
}

impl Doc {
    fn set_state(&mut self, state: StubState) {
        self.luts = Arc::new(render::Luts::new(&state));
        self.state = state;
    }

    /// What a render needs, shared, so it runs without the documents' lock.
    fn pixels(&self) -> Pixels {
        Pixels { width: self.width, height: self.height, rgba: self.rgba.clone(), luts: self.luts.clone() }
    }
}

struct Pixels {
    width: u32,
    height: u32,
    rgba: Arc<Vec<u8>>,
    luts: Arc<render::Luts>,
}

/// Renders a worker may run beside each other.
const WORKERS: u32 = 2;

/// The device in use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Active {
    #[default]
    Cpu,
    /// One thread: renders take turns.
    OneThread,
    Gpu,
    LostGpu,
}

pub struct StubEngine {
    pub debug_ops: bool,
    pub fake_major: Option<u32>,
    pretend_gpu: bool,
    active: Mutex<Active>,
    turn: Mutex<()>,
    manifest_hash: u64,
    docs: Mutex<HashMap<u64, Doc>>,
    next_doc: AtomicU64,
}

impl StubEngine {
    /// For in-process use and tests. `manifest_hash` is the plain `stub.toml`'s.
    pub fn new(debug_ops: bool, fake_major: Option<u32>) -> StubEngine {
        StubEngine {
            debug_ops,
            fake_major,
            pretend_gpu: false,
            active: Mutex::default(),
            turn: Mutex::default(),
            manifest_hash: manifest_hash_for(&[]),
            docs: Mutex::default(),
            next_doc: AtomicU64::new(1),
        }
    }

    /// With a GPU in its device list, which renders like the CPU.
    pub fn with_pretend_gpu(self) -> StubEngine {
        StubEngine { pretend_gpu: true, ..self }
    }

    /// Reads `--debug-ops`, `--pretend-gpu` and `--fake-major N` from the manifest's extra arguments. An unknown
    /// or malformed argument is an error, so a manifest typo stops the adapter (usage exit)
    /// instead of running it with defaults.
    pub fn from_args(args: &AdapterArgs) -> Result<StubEngine, String> {
        const USAGE: &str = "arguments: [--debug-ops] [--pretend-gpu] [--fake-major N]";
        let mut debug_ops = false;
        let mut pretend_gpu = false;
        let mut fake_major = None;
        let mut it = args.extra.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--debug-ops" => debug_ops = true,
                "--pretend-gpu" => pretend_gpu = true,
                "--fake-major" => match it.next().map(|n| n.parse::<u32>()) {
                    Some(Ok(n)) => fake_major = Some(n),
                    _ => return Err(format!("--fake-major needs a number; {USAGE}")),
                },
                other => return Err(format!("unknown argument {other:?}; {USAGE}")),
            }
        }
        Ok(StubEngine { manifest_hash: manifest_hash_for(&args.extra), pretend_gpu, ..StubEngine::new(debug_ops, fake_major) })
    }

    fn docs(&self) -> MutexGuard<'_, HashMap<u64, Doc>> {
        // A panic in another worker cannot leave a half-written entry (inserts are whole), so a
        // poisoned lock is still usable.
        self.docs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn active(&self) -> MutexGuard<'_, Active> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The fastest first.
    fn devices(&self) -> Vec<Device> {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
        let cpu = Device { id: Device::cpu_id(0), name: "CPU".into(), kind: DeviceKind::Cpu, driver: String::new(), threads };
        let gpu = || Device {
            id: Device::gpu_id(0, 0, 0),
            name: "Pretend GPU".into(),
            kind: DeviceKind::OtherGpu,
            driver: "none".into(),
            threads: 0,
        };
        self.pretend_gpu.then(gpu).into_iter().chain([cpu]).collect()
    }

    fn use_device(&self, choice: &DeviceChoice) -> Result<Device, PortError> {
        let devices = self.devices();
        let device = choice.find(&devices)?.unwrap_or(&devices[0]).clone();
        *self.active() = match choice.threads() {
            _ if device.kind.is_gpu() => Active::Gpu,
            Some(1) => Active::OneThread,
            _ => Active::Cpu,
        };
        self.docs().clear();
        Ok(device)
    }

    /// Decodes the granted file `r`; `path` names it in messages only.
    fn load(ctx: &dyn Ctx, r: FileRef, path: &str) -> Result<file::Image, PortError> {
        use std::io::Read as _;
        let mut f = ctx.file(r)?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes).map_err(|e| PortError::EngineError(format!("cannot read {path}: {e}")))?;
        file::parse(bytes).map_err(|e| match e {
            file::ParseError::Malformed(m) => PortError::EngineError(format!("{path}: {m}")),
            file::ParseError::TooLarge(m) => PortError::ResourceLimit(format!("{path}: {m}")),
        })
    }

    fn insert(&self, doc: u64, source: String, image: file::Image, state: StubState) {
        let file::Image { width, height, rgba } = image;
        self.docs().insert(doc, Doc { source, width, height, rgba: Arc::new(rgba), luts: Arc::new(render::Luts::new(&state)), state });
        // Doc ids restored after a restart must not be handed out again by `Open`.
        self.next_doc.fetch_max(doc + 1, Ordering::Relaxed);
    }

    fn pixels(&self, doc: u64) -> Result<Pixels, PortError> {
        self.docs().get(&doc).map(Doc::pixels).ok_or_else(|| unknown_doc(doc))
    }

    /// The request logic, against [`Ctx`] so tests can drive it without the harness runtime.
    fn run(&self, req: Request, ctx: &dyn Ctx) -> Result<Reply, PortError> {
        let active = *self.active();
        if active == Active::LostGpu && !matches!(req, Request::Device(_) | Request::Debug(_)) {
            return Ok(Reply::Device(DeviceReply::Lost { reason: "it was told to act lost".into() }));
        }
        let _turn = (active == Active::OneThread && matches!(req, Request::RenderTile { .. }))
            .then(|| self.turn.lock().unwrap_or_else(|e| e.into_inner()));
        match req {
            Request::Device(DeviceRequest::List) => Ok(Reply::Device(DeviceReply::Devices { devices: self.devices() })),
            Request::Device(DeviceRequest::Use { choice }) => Ok(Reply::Device(DeviceReply::Using { device: self.use_device(&choice)? })),
            Request::Open { source, file } => {
                let image = Self::load(ctx, file, &source)?;
                let (width, height) = (image.width, image.height);
                let doc = self.next_doc.fetch_add(1, Ordering::Relaxed);
                self.insert(doc, source, image, StubState::default());
                Ok(Reply::Opened { doc, width, height })
            }
            Request::SetState { doc, source, file, state } => {
                {
                    let mut docs = self.docs();
                    if let Some(d) = docs.get_mut(&doc).filter(|d| d.source == source) {
                        d.set_state(state);
                        return Ok(Reply::Done);
                    }
                }
                // Unknown doc (adapter restarted) or a different source: rebuild the cache.
                let image = Self::load(ctx, file, &source)?;
                self.insert(doc, source, image, state);
                Ok(Reply::Done)
            }
            Request::ApplyDelta { doc, delta } => {
                let mut docs = self.docs();
                let d = docs.get_mut(&doc).ok_or_else(|| unknown_doc(doc))?;
                let mut state = d.state.clone();
                apply_delta(&mut state, &delta);
                d.set_state(state);
                // Both edits are per-pixel maps over the whole image, also when the state already
                // holds this delta (see `Reply::Applied`).
                Ok(Reply::Applied { dirty: vec![[0, 0, d.width, d.height]] })
            }
            Request::RenderTile { doc, tx, ty, out } => {
                if out.access != Access::Write {
                    return Err(PortError::InvalidRequest(format!("render target {out:?} is not a write lease")));
                }
                let Pixels { width, height, rgba, luts } = self.pixels(doc)?;
                let (cols, rows) = tile_grid(width, height);
                if tx >= cols || ty >= rows {
                    return Err(PortError::InvalidRequest(format!("tile ({tx}, {ty}) outside the {cols}x{rows} grid of doc {doc}")));
                }
                ctx.with_write(out, &mut |buf| {
                    if (buf.len() as u64) < TILE_BYTES {
                        return Err(PortError::InvalidRequest(format!("lease {out:?} is {} bytes, a tile needs {TILE_BYTES}", buf.len())));
                    }
                    render::render_tile(&rgba, width, height, &luts, tx, ty, buf);
                    Ok(())
                })?;
                Ok(Reply::Rendered { out })
            }
            Request::Export { doc, file, sleep_ms } => {
                let Pixels { width, height, rgba, luts } = self.pixels(doc)?;
                // One scale for the whole export: a unit per millisecond slept, then one per
                // block written. The write reports too: on a slow disk a large image takes
                // longer than the watchdog allows between two reports (issue #280).
                let slept = sleep_ms as u64;
                let total = slept + render::write_blocks(rgba.len());
                sleep_in_chunks(ctx, sleep_ms, total)?;
                if ctx.cancelled() {
                    return Err(PortError::Cancelled);
                }
                // A fresh temp file the host commits after this reply; on a retry it may hold a
                // partial first attempt, so start from empty.
                let mut out = ctx.file(file)?;
                let write = |out: &mut std::fs::File| -> std::io::Result<()> {
                    use std::io::Write as _;
                    out.set_len(0)?;
                    std::io::Seek::rewind(out)?;
                    out.write_all(&file::header(width, height))?;
                    render::write_image(&rgba, &luts, out, |blocks| ctx.progress(slept + blocks, total))?;
                    out.flush()
                };
                write(&mut out).map_err(|e| PortError::EngineError(format!("cannot write the export: {e}")))?;
                Ok(Reply::Exported { bytes: (file::HEADER_LEN + rgba.len()) as u64 })
            }
            Request::Close { doc } => {
                self.docs().remove(&doc);
                Ok(Reply::Done)
            }
            Request::Debug(op) => {
                if !self.debug_ops {
                    return Err(PortError::Unsupported("debug ops (start the adapter with --debug-ops)".into()));
                }
                match op {
                    DebugOp::CrashNow => std::process::abort(),
                    DebugOp::HangWorker { ms } => {
                        std::thread::sleep(Duration::from_millis(ms as u64));
                        Ok(Reply::Done)
                    }
                    DebugOp::HangProcess => hang::suspend_process(),
                    DebugOp::WriteToReadLease { lease } => {
                        ctx.write_through_read_lease(lease)?;
                        Err(PortError::EngineError("write through a read lease did not fault".into()))
                    }
                    DebugOp::Sleep { ms } => {
                        sleep_in_chunks(ctx, ms, ms as u64)?;
                        Ok(Reply::Done)
                    }
                    DebugOp::LoseDevice => {
                        let mut active = self.active();
                        if *active != Active::Gpu {
                            return Err(PortError::Unsupported("no GPU is in use".into()));
                        }
                        *active = Active::LostGpu;
                        Ok(Reply::Done)
                    }
                    DebugOp::Probe { path, port } => Ok(Reply::Probe { results: probe(&path, port) }),
                }
            }
        }
    }
}

impl Handler<Stub> for StubEngine {
    fn hello(&self) -> Hello {
        let version = env!("CARGO_PKG_VERSION").to_string();
        let mut capabilities = vec!["stub.render".to_string(), "stub.export".to_string()];
        if self.debug_ops {
            capabilities.push("debug.ops".into());
        }
        let port_version = match self.fake_major {
            Some(major) => Version { major, ..Stub::VERSION },
            None => Stub::VERSION,
        };
        Hello {
            // Filled in by the runtime.
            wire_version: 0,
            port: Stub::NAME.into(),
            port_version,
            adapter: "hadal-adapter-stub".into(),
            adapter_version: version.clone(),
            engine: "stub".into(),
            engine_version: version,
            engine_licence: "GPL-3.0-or-later".into(),
            capabilities,
            max_concurrency: WORKERS,
            manifest_id: MANIFEST_ID.into(),
            manifest_hash: self.manifest_hash,
            // Filled in by the runtime.
            pid: 0,
        }
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, Stub>) -> Result<Reply, PortError> {
        self.run(req, ctx)
    }
}

/// What the request logic needs from the runtime. Implemented by the harness's `RequestCtx`
/// and by a fake in the tests.
trait Ctx {
    fn cancelled(&self) -> bool;
    fn progress(&self, done: u64, total: u64);
    /// Runs `f` on the writable bytes of a write lease.
    fn with_write(&self, lease: Lease, f: &mut dyn FnMut(&mut [u8]) -> Result<(), PortError>) -> Result<(), PortError>;
    fn write_through_read_lease(&self, lease: Lease) -> Result<(), PortError>;
    /// A file the host granted with this request.
    fn file(&self, r: FileRef) -> Result<std::fs::File, PortError>;
}

impl Ctx for RequestCtx<'_, Stub> {
    fn cancelled(&self) -> bool {
        RequestCtx::cancelled(self)
    }

    fn progress(&self, done: u64, total: u64) {
        RequestCtx::progress(self, done, total)
    }

    fn with_write(&self, lease: Lease, f: &mut dyn FnMut(&mut [u8]) -> Result<(), PortError>) -> Result<(), PortError> {
        f(self.pool.ok_or_else(no_pool)?.write(lease)?)
    }

    fn write_through_read_lease(&self, lease: Lease) -> Result<(), PortError> {
        self.pool.ok_or_else(no_pool)?.debug_write_through_read_lease(lease);
        Ok(())
    }

    fn file(&self, r: FileRef) -> Result<std::fs::File, PortError> {
        RequestCtx::file(self, r)
    }
}

/// The sandbox probe (`DebugOp::Probe`): each step reports whether the OS allowed it.
fn probe(path: &str, port: u16) -> Vec<(String, bool)> {
    let read = std::fs::read(path).is_ok();
    let write_beside = std::fs::write(format!("{path}.probe"), b"x").is_ok();
    let write_temp = std::fs::write(std::env::temp_dir().join("probe"), b"x").is_ok();
    // The caller listens on `port`: a connection is proof the network was reachable. Any
    // failure (refused by the sandbox, or dropped by Windows loopback isolation) counts as
    // stopped. A loopback connect that is allowed completes at once; the short timeout keeps
    // the probe inside the request deadline (2 s) when Windows silently drops it.
    let tcp = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).is_ok();
    #[cfg(windows)]
    let exec = std::process::Command::new(r"C:\Windows\System32\cmd.exe").args(["/d", "/c", "exit 0"]).status();
    #[cfg(not(windows))]
    let exec = std::process::Command::new("/bin/sh").args(["-c", "true"]).status();
    vec![
        ("read".into(), read),
        ("write beside".into(), write_beside),
        ("write temp".into(), write_temp),
        ("tcp".into(), tcp),
        ("exec".into(), exec.is_ok_and(|s| s.success())),
    ]
}

fn no_pool() -> PortError {
    PortError::InvalidRequest("no shared pool: the host sent none in Accept".into())
}

fn unknown_doc(doc: u64) -> PortError {
    PortError::InvalidRequest(format!("unknown doc {doc} (not opened, closed, or not restored after a restart)"))
}

/// Sleeps `ms` in [`CHUNK_MS`] steps, reporting the milliseconds slept out of `total` and
/// stopping with `Cancelled` as soon as the host cancels.
fn sleep_in_chunks(ctx: &dyn Ctx, ms: u32, total: u64) -> Result<(), PortError> {
    let mut done = 0;
    while done < ms {
        if ctx.cancelled() {
            return Err(PortError::Cancelled);
        }
        let step = CHUNK_MS.min(ms - done);
        std::thread::sleep(Duration::from_millis(step as u64));
        done += step;
        ctx.progress(done as u64, total);
    }
    Ok(())
}

/// Writes a stub file (for fixtures and tests). `InvalidInput` if `rgba` is not
/// `width*height*4` bytes.
pub fn write_stub_file(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    let want = file::pixel_bytes(width, height);
    if rgba.len() as u128 != want {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} pixel bytes for a {width}x{height} stub file (needs {want})", rgba.len()),
        ));
    }
    std::fs::write(path, file::encode(width, height, rgba))
}
