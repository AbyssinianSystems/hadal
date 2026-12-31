// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image codec port's host side, shared by the shell and every app that opens image files
//! (`docs/design-image-port.md`, ADR-005).
//!
//! [`ImageHost`] is the shell's [`ImageOpener`]: `file.open` uses it for image files no app
//! claims. The adapter starts with the first image and stays up. If its supervisor gives up, the
//! next open starts a new one; nothing needs restoring, because the host keeps no image open.
//!
//! The viewport takes sRGB RGBA8, so [`ImageHost::open`] converts from the file's depth and
//! colour space (ADR-043). The file's colour data comes back untouched in [`ImageInfo::colour`].
//! An app that edits the pixels takes them as the file has them and writes them back, through [`Images`]
//! (ADR-062).

mod colour;

pub use abyss_hadal_app::ImageData;
use abyss_hadal_app::{EngineHealth, EngineState, Fill, Images};
use abyss_hadal_core::{ImageOpener, OpenedImage};
use abyss_hadal_port_image::{EncodeSpec, ImageClient, ImageInfo, ImagePort, OpenImage};
use colour::Picked;
use colour_convert::ToSrgb;
use cpu_pool::{Pool, Priority};
use gpu_canvas::{Pyramid, TILE_BYTES};
use port_harness::manifest::LoadedManifest;
use port_harness::pool::Lease;
use port_harness::runtime::SharedRuntime;
use port_harness::supervisor::{AdapterState, Launch};
use port_harness::{PortDescriptor, PortError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::task::Poll;
use std::time::Duration;

const _: () = assert!(abyss_hadal_port_image::TILE == gpu_canvas::TILE);

type MakeLaunch = dyn Fn() -> Result<Launch<ImagePort>, String> + Send + Sync;

struct Running {
    rt: SharedRuntime,
    client: ImageClient,
}

#[derive(Default)]
struct Engine {
    running: Option<Arc<Running>>,
    /// Restarts by adapters already replaced.
    restarts_before: u32,
    /// Why the adapter last went down for good or could not start.
    last_loss: Option<String>,
}

pub struct ImageHost {
    launch: Box<MakeLaunch>,
    /// Held for a whole open or write: one image at a time, so two large ones cannot run the adapter out
<<<<<<< HEAD
    /// of its pixel budget. [`ImageHost::size`] does not take it. If its file does not answer before the
    /// deadline, as on a stalled network share, the adapter restarts, and what holds the turn fails too.
=======
    /// of its pixel budget.
>>>>>>> origin/main
    turn: Mutex<()>,
    /// Held only to start the adapter or to look at it.
    engine: Mutex<Engine>,
    /// As of the last request. Its own lock, so the window can read it during one.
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
        ImageHost { launch: Box::new(launch), turn: Mutex::default(), engine: Mutex::default(), health: Mutex::default() }
    }

    /// Out of process, from this manifest (the binary sits next to it).
    pub fn from_manifest(manifest: PathBuf) -> ImageHost {
        ImageHost::new(move || Ok(Launch::Process(Box::new(LoadedManifest::load(&manifest)?))))
    }

    /// Opens an image file for the viewport: upright, sRGB RGBA8, tiled. Also returns what the
    /// file is, with its colour data. Colour data that cannot be used does not stop the open: the
    /// image's notice says so. Blocks; do not call it from inside a tokio runtime.
    pub fn open(&self, path: &Path) -> Result<(ImageInfo, OpenedImage), String> {
        let image = self.load(path, |tile, to_srgb| {
            let mut px = vec![0; TILE_BYTES];
            to_srgb.convert(&tile, &mut px);
            px.into()
        })?;
        let pyramid = Pyramid::from_shared_tiles(image.info.width, image.info.height, image.tiles);
        Ok((image.info, OpenedImage { pyramid: pyramid.into(), notice: image.notice }))
    }

    /// Reads an image file for editing: upright and tiled, but at its own depth and in its own
    /// colours. Blocks, as [`ImageHost::open`] does.
    pub fn read(&self, path: &Path) -> Result<ImageData, String> {
        self.load(path, |tile, _| tile.into())
    }

    /// The size of an image file as [`ImageHost::read`] gives it, from the file's header. Blocks, but
    /// not for an image that is being read or written: only until the adapter has started, if it is not up,
    /// and has read the header.
    pub fn size(&self, path: &Path) -> Result<(u32, u32), String> {
        let running = self.running()?;
        let info = running.rt.block_on(running.client.probe(path)).map_err(|e| e.to_string())?;
        Ok((info.width, info.height))
    }

    /// Writes an image file and returns its size in bytes. `fill(tx, ty, tile)` supplies the tiles row
    /// by row: RGBA at the spec's depth, with straight alpha, zeroed before the call. Nothing is
    /// converted, so a format that cannot hold the spec is refused. A failure leaves the file that was
    /// there. Blocks, as [`ImageHost::open`] does; `fill` must not use this host.
    pub fn write(
        &self,
        path: &Path,
        spec: EncodeSpec,
        mut fill: impl FnMut(u32, u32, &mut [u8]) -> Result<(), String>,
    ) -> Result<u64, String> {
        self.with(|Running { rt, client }| {
            let fill = |tx, ty, tile: &mut [u8]| fill(tx, ty, tile).map_err(PortError::EngineError);
            rt.block_on(client.encode(path, spec, fill)).map_err(|e| e.to_string())
        })
    }

    /// The adapter and engine behind the port, with their versions, for an app whose exports depend on
    /// them (ADR-028). Starts the adapter if it is not running.
    pub fn version(&self) -> Result<String, String> {
        self.running()?;
        self.health().version.ok_or_else(|| "the image adapter gave no version".into())
    }

    /// Reads a file, with each tile passed through `f`.
    fn load(&self, path: &Path, f: impl Fn(Vec<u8>, &ToSrgb) -> Arc<[u8]> + Sync) -> Result<ImageData, String> {
        self.with(|r| r.load(path, f))
    }

    /// Runs `f` with the adapter once no other image is open.
    fn with<T>(&self, f: impl FnOnce(&Running) -> Result<T, String>) -> Result<T, String> {
        let _turn = lock(&self.turn);
        let result = self.running().and_then(|r| f(&r));
        *lock(&self.health) = lock(&self.engine).health();
        result
    }

    /// The adapter, which starts if it has to.
    fn running(&self) -> Result<Arc<Running>, String> {
        let mut engine = lock(&self.engine);
        engine.drop_if_ended();
        let running = engine.running(&self.launch).cloned();
        *lock(&self.health) = engine.health();
        running
    }
}

/// The extensions of the files the port reads.
const FILE_TYPES: &[&str] = &["png", "jpg", "jpeg", "tif", "tiff", "webp"];

/// What an app gets of it.
impl Images for ImageHost {
    fn file_types(&self) -> &'static [&'static str] {
        FILE_TYPES
    }

    fn read(&self, path: &Path) -> Result<ImageData, String> {
        ImageHost::read(self, path)
    }

    fn size(&self, path: &Path) -> Result<(u32, u32), String> {
        ImageHost::size(self, path)
    }

    fn write(&self, path: &Path, spec: EncodeSpec, fill: &mut Fill<'_>) -> Result<u64, String> {
        ImageHost::write(self, path, spec, fill)
    }

    fn version(&self) -> Result<String, String> {
        ImageHost::version(self)
    }
}

impl ImageOpener for ImageHost {
    fn port(&self) -> &'static str {
        ImagePort::NAME
    }

    fn file_types(&self) -> &'static [&'static str] {
        FILE_TYPES
    }

    fn open(&self, path: &Path) -> Result<OpenedImage, String> {
        ImageHost::open(self, path).map(|(_, image)| image)
    }

    fn busy(&self) -> bool {
        matches!(self.turn.try_lock(), Err(std::sync::TryLockError::WouldBlock))
    }

    fn health(&self) -> EngineHealth {
        lock(&self.health).clone()
    }
}

/// Tiles asked for at once: enough to give every worker one or two to convert.
fn wave() -> usize {
    Pool::shared().workers() * 2
}

impl Engine {
    fn start(launch: &MakeLaunch) -> Result<Running, String> {
        let launch = launch().map_err(|e| format!("no image engine: {e}"))?;
        let rt = SharedRuntime::get().map_err(|e| format!("image engine runtime: {e}"))?;
        // One wave of tiles converting while the next is read.
        let slots = 2 * wave() as u32;
        let client = rt.block_on(ImageClient::start(launch, slots)).map_err(|e| format!("image engine: {e}"))?;
        Ok(Running { rt, client })
    }

    fn running(&mut self, launch: &MakeLaunch) -> Result<&Arc<Running>, String> {
        if self.running.is_none() {
            self.running = Some(Engine::start(launch).inspect_err(|e| self.last_loss = Some(e.clone()))?.into());
        }
        Ok(self.running.as_ref().expect("just started"))
    }

    /// Lets go of an adapter whose supervisor has ended (restarts exhausted), so the next use
    /// starts a new one with a fresh restart budget.
    fn drop_if_ended(&mut self) {
        let Some(why) = self.running.as_deref().and_then(ended) else { return };
        let r = self.running.take().expect("checked above");
        tracing::warn!(port = ImagePort::NAME, "replacing the image adapter: {why}");
        self.restarts_before += r.client.client.restarts();
        self.last_loss = Some(why);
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
            device: None,
        }
    }
}

impl Running {
    fn load(&self, path: &Path, f: impl Fn(Vec<u8>, &ToSrgb) -> Arc<[u8]> + Sync) -> Result<ImageData, String> {
        let Running { rt, client } = self;
        let image = rt.block_on(client.open(path)).map_err(|e| e.to_string())?;
        let info = image.info.clone();
        let Picked { to_srgb, used, notice } = colour::pick(&info);
        let tiles = read_tiles(rt, client, &image, |tile| f(tile, &to_srgb));
        if let Err(e) = rt.block_on(client.close(image)) {
            // The adapter may keep the pixels; nothing else will retry.
            tracing::warn!("the image engine could not close an image: {e}");
        }
        Ok(ImageData { info, tiles: tiles?, colour: used, to_srgb, notice })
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
        }
    }
}

/// Reads every tile, a wave at a time, and passes each wave through `f` on the CPU pool while the next one
/// is read. The reads wait on the adapter, so they stay off the pool: its workers also serve the
/// frame being drawn, and must never wait for another process. The first failure stops the rest.
fn read_tiles(
    rt: &SharedRuntime,
    client: &ImageClient,
    image: &OpenImage,
    f: impl Fn(Vec<u8>) -> Arc<[u8]> + Sync,
) -> Result<Vec<Arc<[u8]>>, String> {
    let (width, height, depth) = (image.info.width, image.info.height, image.info.depth);
    let all: Vec<(u32, u32)> = abyss_hadal_port_image::tiles(width, height).collect();
    let out: Vec<OnceLock<Arc<[u8]>>> = all.iter().map(|_| OnceLock::new()).collect();
    let failed = OnceLock::new();
    std::thread::scope(|s| {
        // No buffer: the reader holds one wave until this side has finished with the last.
        let (waves, ready) = mpsc::sync_channel(0);
        let failed = &failed;
        s.spawn(move || {
            for part in all.chunks(wave()) {
                let read = rt.block_on(join_all(part.iter().map(|&(tx, ty)| client.read_tile(image, tx, ty))));
                if waves.send(read).is_err() || failed.get().is_some() {
                    break;
                }
            }
        });
        let mut next = 0;
        for read in ready {
            let tiles = read.into_iter().zip(&out[next..]);
            next += wave();
            // Every wave that was read is taken, also after a failure: that frees its slots.
            Pool::shared().for_each(Priority::Normal, tiles, |(lease, out): (Result<Lease, PortError>, _)| {
                match lease.and_then(|lease| client.take(lease, depth)) {
                    Ok(tile) => drop(out.set(f(tile))),
                    // Only the first reason is kept.
                    Err(e) => drop(failed.set(e.to_string())),
                }
            });
        }
    });
    match failed.into_inner() {
        Some(e) => Err(e),
        None => Ok(out.into_iter().map(|t| t.into_inner().expect("every tile was read")).collect()),
    }
}

/// Runs the futures together and returns their results in order.
async fn join_all<F: Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut running: Vec<_> = futures.map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        let mut waiting = false;
        for (f, result) in running.iter_mut().filter(|(_, result)| result.is_none()) {
            match f.as_mut().poll(cx) {
                Poll::Ready(r) => *result = Some(r),
                Poll::Pending => waiting = true,
            }
        }
        if waiting { Poll::Pending } else { Poll::Ready(()) }
    })
    .await;
    running.into_iter().map(|(_, result)| result.expect("finished above")).collect()
}
