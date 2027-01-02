// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host side of an engine, as an app writes it ([`PortEngine`]), and the thread it runs on.

use crate::doc::{DocId, LiveStroke, Outline, Thumbnails};
use crate::export::ExportTo;
use crate::link::Synced;
use gpu_canvas::Pyramid;
use port_harness::device::{Device, DeviceChoice, DeviceStatus};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Engine requests slower than this are logged as warnings with their kind and duration. The
/// slider-drag preview budget (`design-engine-ports.md` 3.6) is the tightest one a whole sync
/// has to meet.
const ENGINE_BUDGET: Duration = Duration::from_millis(50);

/// One document as an engine sees it: as it was when the request was made.
#[derive(Clone, Debug)]
pub struct EngineDoc<D> {
    pub(crate) id: DocId,
    pub(crate) source: PathBuf,
    pub(crate) name: String,
    pub(crate) state: Arc<D>,
    pub(crate) kept: Option<PathBuf>,
    pub(crate) stroke: Option<LiveStroke>,
}

impl<D> EngineDoc<D> {
    pub fn id(&self) -> DocId {
        self.id
    }
    pub fn source(&self) -> &Path {
        &self.source
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn state(&self) -> &D {
        &self.state
    }
    /// The file with what this engine last had the document keep ([`PortEngine::keep`]), if it was
    /// opened from a Hadal document that has it. It comes from the user's disk: check it.
    pub fn kept(&self) -> Option<&Path> {
        self.kept.as_deref()
    }
    /// The stroke under the pointer, if it is on this document. Its state gets the same stroke when it is
    /// finished.
    pub fn stroke(&self) -> Option<&LiveStroke> {
        self.stroke.as_ref()
    }
}

/// The host half of one port: keeps an engine in step with the documents' desired state
/// (`design-engine-ports.md` 2.1, 2.2) and exports through it.
///
/// The engine runs on its own worker thread, never the caller's (ADR-012). After a command
/// changes the documents, the engine gets a copy of them and [`sync`] is called there, so
/// undo, redo and recipes need no engine code of their own. Requests to one engine arrive one at
/// a time, in order; while one runs, later changes coalesce into one sync of the latest state.
///
/// [`sync`]: PortEngine::sync
pub trait PortEngine<D>: Send {
    /// The port's name, as its descriptor gives it. The shell keys engines by it.
    fn port(&self) -> &'static str;

    /// Brings the engine to the documents' desired state: open new documents, apply changed
    /// state, close removed ones, and hand back pixels. May block: it runs on the engine's thread.
    fn sync(&mut self, docs: &mut EngineDocs<D>) -> Result<(), String>;

    /// Writes document `doc` to the file `to` names. The shell syncs first, to the documents as they were
    /// when the export ran. Returns the bytes written, or an error naming why this engine cannot
    /// export it. What the file cannot hold is either refused or converted, and then `to` hears of it
    /// ([`ExportTo::say`]).
    fn export(&mut self, doc: DocId, to: &mut ExportTo) -> Result<u64, String>;

    /// What a saved document should hold so that this engine need not work it out again when the document
    /// is opened, such as painted tiles. It is a cache: the edits stay the truth, and a document without
    /// it opens too. The engine finds it again at [`EngineDoc::kept`], possibly in another build or on
    /// another device, so it has to say which edits it belongs to. Return what is there, for the last
    /// synced state; do not start the engine for it.
    fn keep(&mut self, _doc: DocId) -> Option<Kept> {
        None
    }

    /// The adapter and engine behind this port, with their versions, as the adapter's handshake
    /// gave them. Starts the engine if it is not running, since only a started one can say. Tide
    /// puts this in its cache keys (ADR-028): two engines whose output may differ must not
    /// report the same text. May block: it runs on the engine's thread.
    fn version(&mut self) -> Result<String, String> {
        self.health().version.ok_or_else(|| format!("the {} engine reports no version", self.port()))
    }

    /// Gets ready what the first document would otherwise wait for: starts the engine, compiles its
    /// shaders. The window asks for it once, after its first frame; nothing else does, so a run without a
    /// window pays only for what it uses. Leave it out for an engine that is ready at once. A failure is
    /// only logged, and the first request that needs the engine tries again. May block: it runs on the
    /// engine's thread, and requests made meanwhile wait.
    fn warm_up(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Whether the engine can run on more than one device, and so follows the device setting
    /// (ADR-049). The settings page says of the others that they ignore it.
    fn has_devices(&self) -> bool {
        false
    }

    /// The device setting, before the first request and again each time the user chooses. Keep it
    /// and apply it with the next request that needs the engine; do not start the engine for it. A
    /// device the engine cannot use is not an error: use the next best and say why in
    /// [`EngineHealth::device`], as `port_harness::device_client::DeviceClient::follow` does.
    fn set_device(&mut self, _choice: &DeviceChoice) {}

    /// What the engine can run on. Starts it if it is not running. May block: it runs on the
    /// engine's thread. Only asked if [`PortEngine::has_devices`].
    fn devices(&mut self) -> Result<Vec<Device>, String> {
        Ok(vec![])
    }

    /// The engine's condition now. The shell reads it after each request and shows it
    /// (`app.engine_status`, the status bar).
    fn health(&self) -> EngineHealth {
        EngineHealth { state: EngineState::Up, ..EngineHealth::default() }
    }
}

/// What an engine keeps in a saved document ([`PortEngine::keep`]): the parts of one file, in order.
/// Pixels can be shared here instead of copied.
#[derive(Clone, Default)]
pub struct Kept(pub Vec<Arc<[u8]>>);

/// Whether an engine can take work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EngineState {
    /// Not used yet: engines start on first use, or in [`PortEngine::warm_up`].
    #[default]
    NotStarted,
    Up,
    /// It stopped and did not come back by itself. Its next request starts it again.
    Down,
}

/// An engine's condition, as it last reported it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineHealth {
    pub state: EngineState,
    /// The adapter's process id, when it runs out of process.
    pub pid: Option<u32>,
    /// Restarts so far, over the whole session.
    pub restarts: u32,
    /// Why the engine last went down or could not start. Kept after it recovers.
    pub last_loss: Option<String>,
    /// What is running: adapter and engine, with versions.
    pub version: Option<String>,
    /// The device in use, for a running engine that has a choice.
    pub device: Option<DeviceStatus>,
}

/// Pixels an engine hands back for one document.
#[derive(Clone)]
pub struct NewPixels {
    pub doc: DocId,
    pub pyramid: Arc<Pyramid>,
    /// The image the document already shows, edited, rather than another one.
    pub edited: bool,
}

/// What an engine may do during [`PortEngine::sync`]: read a copy of the documents, give them
/// pixels, and refuse one it cannot open. Pixels and refusals reach the real documents when the
/// shell applies the finished request.
pub struct EngineDocs<D> {
    docs: Vec<EngineDoc<D>>,
    pixels: Vec<NewPixels>,
    thumbnails: Vec<(DocId, Thumbnails)>,
    outlines: Vec<(DocId, Outline)>,
    refused: Vec<DocId>,
    refused_stroke: Option<u64>,
    notices: Vec<String>,
}

impl<D> EngineDocs<D> {
    pub fn iter(&self) -> std::slice::Iter<'_, EngineDoc<D>> {
        self.docs.iter()
    }

    pub fn get(&self, id: DocId) -> Option<&EngineDoc<D>> {
        self.docs.iter().find(|d| d.id == id)
    }

    /// Gives `id` a new image. The canvas uploads all of it.
    pub fn set_pixels(&mut self, id: DocId, pyramid: Pyramid) {
        self.pixels.retain(|p| p.doc != id);
        self.pixels.push(NewPixels { doc: id, pyramid: Arc::new(pyramid), edited: false });
    }

    /// Gives `id` an edit of the image it has: the canvas uploads only the changed tiles and
    /// keeps the rest (ADR-029). `pyramid` must descend from the one this engine last gave for
    /// `id`, through [`Pyramid::snapshot`] and writes (`replace_tiles`, `write_rgba8`): the
    /// writes record what changed.
    pub fn edit_pixels(&mut self, id: DocId, pyramid: Pyramid) {
        // Over an image from this same sync it is still a new image to the document.
        let edited = !self.pixels.iter().any(|p| p.doc == id && !p.edited);
        self.pixels.retain(|p| p.doc != id);
        self.pixels.push(NewPixels { doc: id, pyramid: Arc::new(pyramid), edited });
    }

    /// Gives `id` the small pictures of its layers and masks, for the Layers panel. They replace all it had,
    /// so pass the unchanged ones too: a clone is cheap. Without a call it keeps those it has.
    pub fn set_thumbnails(&mut self, id: DocId, thumbnails: Thumbnails) {
        self.thumbnails.retain(|(doc, _)| *doc != id);
        self.thumbnails.push((id, thumbnails));
    }

    /// Gives `id` the outline of its selection, for the canvas. Without a call it keeps the one it has, so pass an
    /// empty one when the selection is gone. Passing the same one again (a clone) costs nothing.
    pub fn set_outline(&mut self, id: DocId, outline: Outline) {
        self.outlines.retain(|(doc, _)| *doc != id);
        self.outlines.push((id, outline));
    }

    /// Tells the user something about a document, for example that its colours could not be read: a full
    /// sentence for the status line. It shows if the sync succeeds.
    pub fn say(&mut self, notice: impl Into<String>) {
        self.notices.push(notice.into());
    }

    /// Gives up the [`LiveStroke`](crate::LiveStroke) `id`, which the engine will not paint, for example
    /// because it is too long. Return the reason as the sync's error. A stroke that was lost with the
    /// adapter is not refused: the next sync has it again.
    pub fn refuse_stroke(&mut self, id: u64) {
        self.refused_stroke = Some(id);
    }

    /// Closes a document the engine could not open, so it never shows as open.
    pub fn refuse(&mut self, id: DocId) {
        self.docs.retain(|d| d.id != id);
        self.pixels.retain(|p| p.doc != id);
        self.thumbnails.retain(|(doc, _)| *doc != id);
        self.outlines.retain(|(doc, _)| *doc != id);
        self.refused.push(id);
    }
}

/// A request on its way to an engine's thread, with the states it is about.
pub(crate) enum Work<D> {
    Device(DeviceChoice),
    Sync { docs: Vec<EngineDoc<D>>, list: bool, reply: Sender<Synced> },
    Export { docs: Vec<EngineDoc<D>>, doc: DocId, to: ExportTo, reply: Sender<Synced> },
    Version(Sender<Result<String, String>>),
    Keep(DocId, Sender<Option<Kept>>),
    WarmUp(Sender<()>),
}

/// An engine on its worker thread. Dropping it waits until the engine has done what it was asked and has
/// shut its adapter down.
pub(crate) struct Worker<D> {
    tx: Option<Sender<Work<D>>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// As the engine reported it after its last request.
    health: Arc<Mutex<EngineHealth>>,
}

impl<D: Send + Sync + 'static> Worker<D> {
    pub(crate) fn start(engine: Box<dyn PortEngine<D>>) -> Worker<D> {
        let (tx, rx) = mpsc::channel();
        let health = Arc::new(Mutex::new(engine.health()));
        let h = health.clone();
        // One thread per engine, so that its requests run in order. (Adapters no longer depend on it on
        // Linux: port-harness forks them from its own spawner thread, #59.)
        let thread = std::thread::Builder::new()
            .name(format!("hadal-engine-{}", engine.port()))
            .spawn(move || work(engine, rx, h))
            .expect("cannot start an engine thread");
        Worker { tx: Some(tx), thread: Some(thread), health }
    }

    /// If the thread is gone, the request is dropped, and whoever waits for it hears that.
    pub(crate) fn send(&self, work: Work<D>) {
        let _ = self.tx.as_ref().map(|tx| tx.send(work));
    }

    pub(crate) fn health(&self) -> EngineHealth {
        self.health.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl<D> Drop for Worker<D> {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn work<D>(mut engine: Box<dyn PortEngine<D>>, rx: mpsc::Receiver<Work<D>>, health: Arc<Mutex<EngineHealth>>) {
    let port = engine.port();
    let publish = |engine: &dyn PortEngine<D>| *health.lock().unwrap_or_else(|e| e.into_inner()) = engine.health();
    while let Ok(work) = rx.recv() {
        let started = Instant::now();
        let ms = || started.elapsed().as_secs_f64() * 1000.0;
        let (request, done, reply) = match work {
            Work::Sync { docs, list, reply } => {
                let mut done = sync(&mut *engine, docs);
                done.devices = list.then(|| engine.devices());
                ("sync", done, reply)
            }
            Work::Export { docs, doc, mut to, reply } => {
                let mut done = sync(&mut *engine, docs);
                done.export = Some(done.synced.clone().and_then(|()| engine.export(doc, &mut to)));
                done.notices.append(&mut to.notices);
                ("export", done, reply)
            }
            Work::Device(choice) => {
                engine.set_device(&choice);
                continue;
            }
            Work::Version(reply) => {
                let version = engine.version();
                publish(&*engine);
                let _ = reply.send(version);
                continue;
            }
            Work::Keep(doc, reply) => {
                let _ = reply.send(engine.keep(doc));
                continue;
            }
            Work::WarmUp(reply) => {
                match engine.warm_up() {
                    Ok(()) => {
                        tracing::debug!(port, ms = ms(), "engine warmed up");
                        publish(&*engine);
                    }
                    // Its health stays as it was: nobody has asked for this engine yet.
                    Err(why) => tracing::warn!(port, "the engine did not warm up: {why}"),
                }
                let _ = reply.send(());
                continue;
            }
        };
        if started.elapsed() > ENGINE_BUDGET {
            tracing::warn!(port, request, ms = ms(), "engine request over budget");
        } else {
            tracing::debug!(port, request, ms = ms(), "engine request");
        }
        publish(&*engine);
        // Hadal may be gone (window closed mid-request); nothing to tell then.
        let _ = reply.send(done);
    }
}

fn sync<D>(engine: &mut dyn PortEngine<D>, docs: Vec<EngineDoc<D>>) -> Synced {
    let mut docs =
        EngineDocs { docs, pixels: vec![], thumbnails: vec![], outlines: vec![], refused: vec![], refused_stroke: None, notices: vec![] };
    let synced = engine.sync(&mut docs);
    let EngineDocs { pixels, thumbnails, outlines, refused, refused_stroke, notices, .. } = docs;
    Synced { pixels, thumbnails, outlines, refused, refused_stroke, notices, synced, export: None, devices: None }
}
