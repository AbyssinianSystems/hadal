// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image codec engine as a [`Handler`] (`docs/design-image-port.md`), usable out of process
//! (`main.rs`) and in process (tests, conformance baseline).
//!
//! - Decoding: PNG through `png`; JPEG, TIFF and WebP through `image`.
//! - Encoding: PNG through `png`, JPEG and TIFF through `image`, WebP through `image-webp`.
//! - Files only through handles the host grants: the adapter opens no path, so it runs with no
//!   filesystem rights in its sandbox (ADR-014).
//! - It holds whole decoded images, within [`MAX_PIXEL_BYTES`](abyss_hadal_port_image::MAX_PIXEL_BYTES)
//!   over all of them. None survives a restart.
//!
//! Do not enable debug ops in process: `CrashNow` acts on the whole process, which in process is
//! the host.

mod budget;
mod decode;
mod encode;
#[cfg(test)]
mod tests;
mod tiles;

use abyss_hadal_port_image::{DebugOp, Depth, ImagePort, Reply, Request, tile_grid};
use budget::Budget;
use decode::Decoded;
use encode::Canvas;
use port_harness::adapter::{AdapterArgs, Handler, RequestCtx};
use port_harness::pool::AdapterPool;
use port_harness::wire::Hello;
use port_harness::{PortDescriptor, PortError, Version, fnv1a64};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The manifests shipped with the adapter and the `args` each one passes. The adapter reports
/// the hash of the one whose `args` match its own, which the supervisor compares with the file
/// it read.
const MANIFESTS: &[(&[&str], &[u8])] = &[
    (&[], include_bytes!("../image.toml")),
    (&["--debug-ops"], include_bytes!("../image-debug.toml")),
    (&["--fake-major", "2"], include_bytes!("../image-fake-major.toml")),
];

/// Granularity of `DebugOp::Sleep`.
const CHUNK_MS: u32 = 50;

pub struct ImageEngine {
    debug_ops: bool,
    fake_major: Option<u32>,
    manifest_hash: u64,
    budget: Budget,
    images: Mutex<HashMap<u64, Arc<Decoded>>>,
    encodes: Mutex<HashMap<u64, Canvas>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Entries are inserted and removed whole, so a poisoned lock is still usable.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// An id no other adapter process gave out, so one kept across a restart is unknown to the new
/// adapter instead of naming another image.
fn next_id() -> u64 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    u64::from(std::process::id()) << 32 | u64::from(NEXT.fetch_add(1, Ordering::Relaxed))
}

impl ImageEngine {
    /// For in-process use and tests. Reports the plain `image.toml`'s hash.
    pub fn new(debug_ops: bool, fake_major: Option<u32>) -> ImageEngine {
        ImageEngine {
            debug_ops,
            fake_major,
            manifest_hash: fnv1a64(MANIFESTS[0].1),
            budget: Budget::default(),
            images: Mutex::default(),
            encodes: Mutex::default(),
        }
    }

    /// The manifest's extra arguments, which must be exactly those of a bundled manifest.
    pub fn from_args(args: &AdapterArgs) -> Result<ImageEngine, String> {
        let (known, manifest) = MANIFESTS
            .iter()
            .find(|(known, _)| args.extra == *known)
            .ok_or_else(|| format!("unknown arguments {:?}; use none, --debug-ops or --fake-major 2", args.extra))?;
        let engine = ImageEngine::new(known.contains(&"--debug-ops"), known.contains(&"--fake-major").then_some(2));
        Ok(ImageEngine { manifest_hash: fnv1a64(manifest), ..engine })
    }

    fn debug(&self, op: DebugOp, ctx: &RequestCtx<'_, ImagePort>) -> Result<Reply, PortError> {
        if !self.debug_ops {
            return Err(PortError::Unsupported("debug ops (start the adapter with --debug-ops)".into()));
        }
        match op {
            DebugOp::CrashNow => std::process::abort(),
            DebugOp::HangWorker { ms } => std::thread::sleep(Duration::from_millis(u64::from(ms))),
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
                    std::thread::sleep(Duration::from_millis(u64::from(step)));
                    done += step;
                    ctx.progress(u64::from(done), u64::from(ms));
                }
            }
        }
        Ok(Reply::Done)
    }
}

fn pool<'a>(ctx: &RequestCtx<'a, ImagePort>) -> Result<&'a AdapterPool, PortError> {
    ctx.pool.ok_or_else(|| PortError::InvalidRequest("no shared pool: the host sent none in Accept".into()))
}

fn unknown(what: &str, id: u64) -> PortError {
    PortError::InvalidRequest(format!("unknown {what} {id} (ended, or the adapter restarted since)"))
}

fn check_tile((width, height): (u32, u32), depth: Depth, tx: u32, ty: u32, len: usize) -> Result<(), PortError> {
    let (cols, rows) = tile_grid(width, height);
    if tx >= cols || ty >= rows {
        return Err(PortError::InvalidRequest(format!("tile ({tx}, {ty}) is outside the {cols} x {rows} grid")));
    }
    if len < depth.tile_bytes() {
        return Err(PortError::InvalidRequest(format!("the lease has {len} bytes, a tile needs {}", depth.tile_bytes())));
    }
    Ok(())
}

impl Handler<ImagePort> for ImageEngine {
    fn hello(&self) -> Hello {
        let mut capabilities: Vec<String> = ["png", "jpeg", "tiff", "webp"]
            .iter()
            .flat_map(|f| [format!("image.decode.{f}"), format!("image.encode.{f}")])
            .chain(["image.depth.u16".into(), "image.depth.f32".into()])
            .collect();
        if self.debug_ops {
            capabilities.push("debug.ops".into());
        }
        Hello {
            // Filled in by the runtime.
            wire_version: 0,
            port: ImagePort::NAME.into(),
            port_version: Version { major: self.fake_major.unwrap_or(ImagePort::VERSION.major), ..ImagePort::VERSION },
            adapter: "hadal-adapter-image".into(),
            adapter_version: env!("CARGO_PKG_VERSION").into(),
            engine: "image".into(),
            engine_version: "0.25".into(),
            engine_licence: "MIT AND (MIT OR Apache-2.0)".into(),
            capabilities,
            max_concurrency: 2,
            manifest_id: "hadal.adapter.image".into(),
            manifest_hash: self.manifest_hash,
            // Filled in by the runtime.
            pid: 0,
        }
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, ImagePort>) -> Result<Reply, PortError> {
        match req {
            Request::Open { name: _, file } => {
                let decoded = decode::decode(std::io::BufReader::new(ctx.file(file)?), &self.budget)?;
                let (image, info) = (next_id(), decoded.info.clone());
                lock(&self.images).insert(image, Arc::new(decoded));
                Ok(Reply::Opened { image, info })
            }
            Request::Probe { file } => Ok(Reply::Probed { info: decode::probe(std::io::BufReader::new(ctx.file(file)?))? }),
            Request::ReadTile { image, tx, ty, out } => {
                let d = lock(&self.images).get(&image).cloned().ok_or_else(|| unknown("image", image))?;
                let buf = pool(ctx)?.write(out)?;
                check_tile((d.info.width, d.info.height), d.info.depth, tx, ty, buf.len())?;
                tiles::read(&d, tx, ty, &mut buf[..d.info.depth.tile_bytes()]);
                Ok(Reply::TileRead { out })
            }
            Request::Close { image } => {
                lock(&self.images).remove(&image);
                Ok(Reply::Done)
            }
            Request::BeginEncode { spec } => {
                let canvas = Canvas::new(spec, &self.budget)?;
                let encode = next_id();
                lock(&self.encodes).insert(encode, canvas);
                Ok(Reply::EncodeStarted { encode })
            }
            Request::WriteTile { encode, tx, ty, tile } => {
                let mut encodes = lock(&self.encodes);
                let canvas = encodes.get_mut(&encode).ok_or_else(|| unknown("encode", encode))?;
                let buf = pool(ctx)?.read(tile)?;
                check_tile(canvas.size(), canvas.depth(), tx, ty, buf.len())?;
                canvas.write_tile(tx, ty, buf);
                Ok(Reply::Done)
            }
            Request::FinishEncode { encode, file } => {
                let canvas = lock(&self.encodes).remove(&encode).ok_or_else(|| unknown("encode", encode))?;
                Ok(Reply::Encoded { bytes: canvas.finish(ctx.file(file)?)? })
            }
            Request::AbortEncode { encode } => {
                lock(&self.encodes).remove(&encode);
                Ok(Reply::Done)
            }
            Request::Debug(op) => self.debug(op, ctx),
        }
    }
}
