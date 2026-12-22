// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image codec port's host side, shared by the shell and every app that opens image files
//! (`docs/design-image-port.md`, ADR-005).
//!
//! [`ImageHost`] is the shell's [`ImageOpener`]: `file.open` uses it for image files no app
//! claims. The adapter starts with the first image and stays up. If its supervisor gives up, the
//! next open starts a new one; nothing needs restoring, because the host keeps no image open.
//!
//! The viewport takes sRGB RGBA8, so [`ImageHost::open`] converts from the file's depth. It does
//! no colour management: the file's colour data ([`ImageInfo::colour`]) waits for the colour
//! pipeline, and until then integer samples count as sRGB and float ones as linear sRGB light.

mod convert;

use abyss_hadal_core::{EngineHealth, EngineState, ImageOpener};
use abyss_hadal_port_image::{ImageClient, ImageInfo, ImagePort, OpenImage};
use gpu_canvas::{Pyramid, TILE_BYTES};
use port_harness::PortDescriptor;
use port_harness::manifest::LoadedManifest;
use port_harness::supervisor::{AdapterState, Launch};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

const _: () = assert!(abyss_hadal_port_image::TILE == gpu_canvas::TILE);

type MakeLaunch = dyn Fn() -> Result<Launch<ImagePort>, String> + Send + Sync;

struct Running {
    rt: tokio::runtime::Runtime,
    client: ImageClient,
}

#[derive(Default)]
struct Engine {
    running: Option<Running>,
    /// Restarts by adapters already replaced.
    restarts_before: u32,
    /// Why the adapter last went down for good or could not start.
    last_loss: Option<String>,
}

pub struct ImageHost {
    launch: Box<MakeLaunch>,
    /// Held for a whole open: one image at a time, so two large ones cannot run the adapter out
    /// of its pixel budget.
    engine: Mutex<Engine>,
    /// As of the last open. Its own lock, so the window can read it during one.
    health: Mutex<EngineHealth>,
}

impl std::fmt::Debug for ImageHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageHost").field("health", &self.health()).finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // `Engine` changes in single steps, so what a panicked open left behind is still valid.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ImageHost {
    /// `launch` is asked for the adapter on each start; an `Err` is why there is none.
    pub fn new(launch: impl Fn() -> Result<Launch<ImagePort>, String> + Send + Sync + 'static) -> ImageHost {
        ImageHost { launch: Box::new(launch), engine: Mutex::default(), health: Mutex::default() }
    }

    /// Out of process, from this manifest (the binary sits next to it).
    pub fn from_manifest(manifest: PathBuf) -> ImageHost {
        ImageHost::new(move || Ok(Launch::Process(Box::new(LoadedManifest::load(&manifest)?))))
    }

    /// Opens an image file for the viewport: upright, sRGB RGBA8, tiled. Also returns what the
    /// file is, with its colour data. Blocks; do not call it from inside a tokio runtime.
    pub fn open(&self, path: &Path) -> Result<(ImageInfo, Pyramid), String> {
        let mut engine = lock(&self.engine);
        engine.drop_if_ended();
        let result = engine.open(&self.launch, path);
        *lock(&self.health) = engine.health();
        result
    }
}

impl ImageOpener for ImageHost {
    fn port(&self) -> &'static str {
        ImagePort::NAME
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["png", "jpg", "jpeg", "tif", "tiff", "webp"]
    }

    fn open(&self, path: &Path) -> Result<Pyramid, String> {
        ImageHost::open(self, path).map(|(_, pyramid)| pyramid)
    }

    fn busy(&self) -> bool {
        matches!(self.engine.try_lock(), Err(std::sync::TryLockError::WouldBlock))
    }

    fn health(&self) -> EngineHealth {
        lock(&self.health).clone()
    }
}

/// Threads that read and convert tiles, and so the most pool slots in use at once.
fn threads() -> u32 {
    std::thread::available_parallelism().map_or(4, |n| n.get() as u32)
}

impl Engine {
    fn start(launch: &MakeLaunch) -> Result<Running, String> {
        let launch = launch().map_err(|e| format!("no image engine: {e}"))?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("hadal-image")
            .enable_all()
            .build()
            .map_err(|e| format!("image engine runtime: {e}"))?;
        let client = rt.block_on(ImageClient::start(launch, threads())).map_err(|e| format!("image engine: {e}"))?;
        Ok(Running { rt, client })
    }

    fn open(&mut self, launch: &MakeLaunch, path: &Path) -> Result<(ImageInfo, Pyramid), String> {
        if self.running.is_none() {
            self.running = Some(Engine::start(launch).inspect_err(|e| self.last_loss = Some(e.clone()))?);
        }
        let Running { rt, client } = self.running.as_ref().expect("just started");
        let image = rt.block_on(client.open(path)).map_err(|e| e.to_string())?;
        let info = image.info.clone();
        let pyramid = read_pyramid(rt, client, &image);
        if let Err(e) = rt.block_on(client.close(image)) {
            // The adapter may keep the pixels; nothing else will retry.
            tracing::warn!("the image engine could not close an image: {e}");
        }
        Ok((info, pyramid?))
    }

    /// Lets go of an adapter whose supervisor has ended (restarts exhausted), so the next use
    /// starts a new one with a fresh restart budget.
    fn drop_if_ended(&mut self) {
        let Some(why) = self.running.as_ref().and_then(ended) else { return };
        let r = self.running.take().expect("checked above");
        tracing::warn!(port = ImagePort::NAME, "replacing the image adapter: {why}");
        self.restarts_before += r.client.client.restarts();
        self.last_loss = Some(why);
        r.rt.shutdown_timeout(Duration::from_secs(1));
    }

    fn health(&self) -> EngineHealth {
        let Some(r) = &self.running else {
            let state = if self.last_loss.is_some() { EngineState::Down } else { EngineState::NotStarted };
            return EngineHealth { state, restarts: self.restarts_before, last_loss: self.last_loss.clone(), ..EngineHealth::default() };
        };
        let c = &r.client.client;
        let ended = ended(r);
        EngineHealth {
            state: if ended.is_some() { EngineState::Down } else { EngineState::Up },
            pid: c.pid(),
            restarts: self.restarts_before + c.restarts(),
            last_loss: ended.or_else(|| self.last_loss.clone()),
            version: c.hello().map(|h| format!("{} {} (engine {} {})", h.adapter, h.adapter_version, h.engine, h.engine_version)),
        }
    }
}

/// Why the adapter is gone for good, if it is.
fn ended(r: &Running) -> Option<String> {
    let c = &r.client.client;
    let stopped = matches!(*c.state().borrow(), AdapterState::Unavailable | AdapterState::Stopped);
    c.ended().or_else(|| stopped.then(|| "image adapter stopped".to_string()))
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.rt.block_on(r.client.client.shutdown(Duration::from_secs(1)));
            r.rt.shutdown_timeout(Duration::from_secs(1));
        }
    }
}

/// Reads every tile, several at once. The first failure stops the rest.
fn read_pyramid(rt: &tokio::runtime::Runtime, client: &ImageClient, image: &OpenImage) -> Result<Pyramid, String> {
    let failed = OnceLock::new();
    let depth = image.info.depth;
    let pyramid = Pyramid::from_tiles(image.info.width, image.info.height, |tx, ty| {
        let mut out = vec![0; TILE_BYTES].into_boxed_slice();
        if failed.get().is_none() {
            match rt.block_on(client.read_tile(image, tx, ty)).and_then(|lease| client.take(lease, depth)) {
                Ok(tile) => convert::to_srgb8(depth, &tile, &mut out),
                // Only the first reason is kept.
                Err(e) => drop(failed.set(e.to_string())),
            }
        }
        out
    });
    failed.into_inner().map_or(Ok(pyramid), Err)
}
