// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Work a command starts but does not finish: pixel loads and engine calls (ADR-012).
//!
//! A command changes the documents at once (they own the truth). Slow work that follows from it
//! comes back as [`Job`]s. Each engine lives on its own long-lived worker thread, so a call into
//! it never runs on the caller's thread, and one thread per port keeps that port's requests in
//! order. The shell sends an engine a snapshot of the documents' desired state; the worker
//! syncs, renders and sends back pixels. The GUI waits on jobs off its thread and passes each
//! [`Done`] to `Shell::finish`; headless runs wait on each job in turn, so scripts stay
//! sequential.

use crate::app::{EngineDocs, EngineHealth, Kept, NewPixels, OpenedImage, PortEngine};
use crate::docs::{DocId, DocState, Documents, Thumbnails};
use crate::journal::Folder;
use crate::painting::LiveStroke;
use crate::saved;
use abyss_hadal_remora::Listing;
use port_harness::device::{Device, DeviceChoice};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Engine requests slower than this are logged as warnings with their kind and duration. The
/// slider-drag preview budget (`design-engine-ports.md` 3.6) is the tightest one a whole sync
/// has to meet.
pub(crate) const ENGINE_BUDGET: Duration = Duration::from_millis(50);

/// One document as an engine sees it: a copy taken when the request was made.
#[derive(Debug)]
pub struct EngineDoc {
    pub(crate) id: DocId,
    pub(crate) source: PathBuf,
    pub(crate) name: String,
    pub(crate) app: &'static str,
    pub(crate) state: Box<dyn DocState>,
    /// Keeps a source Hadal owns on disk until no request needs it.
    pub(crate) folder: Option<Arc<Folder>>,
    pub(crate) stroke: Option<LiveStroke>,
}

impl Clone for EngineDoc {
    fn clone(&self) -> EngineDoc {
        EngineDoc {
            id: self.id,
            source: self.source.clone(),
            name: self.name.clone(),
            app: self.app,
            state: self.state.clone_box(),
            folder: self.folder.clone(),
            stroke: self.stroke.clone(),
        }
    }
}

impl PartialEq for EngineDoc {
    fn eq(&self, o: &EngineDoc) -> bool {
        self.id == o.id && self.source == o.source && self.app == o.app && self.stroke == o.stroke && self.state.eq_dyn(&*o.state)
    }
}

impl EngineDoc {
    pub fn id(&self) -> DocId {
        self.id
    }
    pub fn source(&self) -> &Path {
        &self.source
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The id of the app that owns this document.
    pub fn app(&self) -> &'static str {
        self.app
    }
    pub fn state(&self) -> &dyn DocState {
        &*self.state
    }
    /// The app state as its concrete type; `None` if this document holds another type.
    pub fn state_as<S: std::any::Any>(&self) -> Option<&S> {
        self.state.as_any().downcast_ref()
    }
    /// The file with what the engine of `port` last had this document keep ([`PortEngine::keep`]), if it was
    /// opened from a Hadal document that has it. It comes from the user's disk: check it.
    pub fn kept(&self, port: &str) -> Option<PathBuf> {
        self.folder.as_ref().map(|f| f.kept(port)).filter(|p| p.is_file())
    }
    /// The stroke under the pointer, if it is on this document. Its state gets the same stroke when it is
    /// finished.
    pub fn stroke(&self) -> Option<&LiveStroke> {
        self.stroke.as_ref()
    }
}

/// Without the stroke under the pointer: [`Context::pump`](crate::Context) adds it.
pub(crate) fn snapshot(docs: &Documents) -> Vec<EngineDoc> {
    docs.iter()
        .map(|d| EngineDoc {
            id: d.id,
            source: d.source.clone(),
            name: d.name.clone(),
            app: d.app,
            state: d.state.clone_box(),
            folder: d.folder.clone(),
            stroke: None,
        })
        .collect()
}

/// An export waiting for its engine. `ports` are the document's app's ports still to try, in
/// order; the first is the one it is queued on.
#[derive(Clone, Debug)]
pub(crate) struct Export {
    pub(crate) doc: DocId,
    pub(crate) path: PathBuf,
    pub(crate) ports: VecDeque<&'static str>,
    /// The documents as they were when `file.export` ran: the engine syncs to this first, so
    /// the file holds the edits made before the export and none made after.
    pub(crate) docs: Vec<EngineDoc>,
}

enum Work {
    Sync {
        docs: Vec<EngineDoc>,
        /// Also list the engine's devices.
        list: bool,
    },
    Export(Export),
}

impl Work {
    fn kind(&self) -> &'static str {
        match self {
            Work::Sync { .. } => "sync",
            Work::Export(_) => "export",
        }
    }
}

enum Request {
    /// The device setting, when it is new to this engine.
    Device(DeviceChoice),
    Work {
        work: Work,
        reply: mpsc::Sender<Done>,
    },
    /// Asks what serves the port ([`PortEngine::version`]), outside any command.
    Version(mpsc::Sender<Result<String, String>>),
    /// [`PortEngine::keep`].
    Keep(DocId, mpsc::Sender<Option<Kept>>),
    /// [`PortEngine::warm_up`]. Nobody waits for it.
    WarmUp,
}

/// A finished [`Job`]. Hand it to `Shell::finish` on the thread that owns the shell. Cheap to
/// clone: pixels are shared.
#[derive(Clone)]
pub struct Done(pub(crate) Finished);

#[derive(Clone)]
pub(crate) enum Finished {
    Load {
        name: String,
        source: PathBuf,
        result: Result<OpenedImage, String>,
    },
    Engine(Box<EngineDone>),
    /// The file a new document starts from, written to `source`.
    Create {
        app: &'static str,
        name: String,
        source: PathBuf,
        folder: Arc<Folder>,
        result: Result<(), String>,
    },
    /// A Hadal document read from `path`.
    Open {
        path: PathBuf,
        result: Result<Arc<saved::Opened>, String>,
    },
    /// A document written to its Hadal document.
    Save {
        save: Arc<saved::Save>,
        result: Result<(), String>,
    },
    /// A folder read for the asset browser, and which request it answers.
    Scan {
        wanted: u64,
        result: Result<Arc<Listing>, String>,
    },
}

#[derive(Clone)]
pub(crate) struct EngineDone {
    pub(crate) port: &'static str,
    pub(crate) pixels: Vec<NewPixels>,
    pub(crate) thumbnails: Vec<(DocId, Thumbnails)>,
    pub(crate) refused: Vec<DocId>,
    pub(crate) refused_stroke: Option<u64>,
    /// What to tell the user.
    pub(crate) notices: Vec<String>,
    /// The sync's result. An export only runs if its sync succeeded.
    pub(crate) synced: Result<(), String>,
    pub(crate) export: Option<(Export, Result<u64, String>)>,
    /// What the engine can run on, if the shell asked.
    pub(crate) devices: Option<Result<Vec<Device>, String>>,
}

impl std::fmt::Debug for Done {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Finished::Load { source, result, .. } => {
                write!(f, "Done(load {}: {})", source.display(), if result.is_ok() { "ok" } else { "failed" })
            }
            Finished::Create { name, result, .. } => write!(f, "Done(create {name}: {})", if result.is_ok() { "ok" } else { "failed" }),
            Finished::Open { path, result } => {
                write!(f, "Done(open {}: {})", path.display(), if result.is_ok() { "ok" } else { "failed" })
            }
            Finished::Save { save, result } => {
                write!(f, "Done(save {}: {})", save.path.display(), if result.is_ok() { "ok" } else { "failed" })
            }
            Finished::Scan { result, .. } => write!(f, "Done(folder: {})", if result.is_ok() { "ok" } else { "failed" }),
            Finished::Engine(e) => write!(
                f,
                "Done({} engine: {} pixels, {} refused, {})",
                e.port,
                e.pixels.len(),
                e.refused.len(),
                if e.synced.is_ok() { "ok" } else { "failed" }
            ),
        }
    }
}

/// Slow work a command started. [`Job::run`] blocks until it is done: call it off the UI thread
/// (the GUI does), or in turn (headless runs do).
pub struct Job {
    /// What is running, for a status line: "Loading two.png", "Waiting for stub engine".
    pub label: String,
    kind: JobKind,
}

/// Writes the file a new document starts from.
type Make = Box<dyn FnOnce(&Path) -> Result<(), String> + Send>;

enum JobKind {
    Load { name: String, source: PathBuf, build: Box<dyn FnOnce() -> Result<OpenedImage, String> + Send> },
    Engine { port: &'static str, reply: mpsc::Receiver<Done> },
    Scan { folder: PathBuf, wanted: u64 },
    Create { app: &'static str, name: String, source: PathBuf, folder: Arc<Folder>, make: Make },
    Open { path: PathBuf, folder: Arc<Folder> },
    Save(Arc<saved::Save>),
    Ready(Done),
}

impl Job {
    pub(crate) fn load(name: String, source: PathBuf, build: Box<dyn FnOnce() -> Result<OpenedImage, String> + Send>) -> Job {
        Job { label: format!("Loading {name}"), kind: JobKind::Load { name, source, build } }
    }

    pub(crate) fn scan(folder: PathBuf, wanted: u64) -> Job {
        Job { label: format!("Reading {}", folder.display()), kind: JobKind::Scan { folder, wanted } }
    }

    pub(crate) fn create(app: &'static str, name: String, source: PathBuf, folder: Arc<Folder>, make: Make) -> Job {
        Job { label: format!("Creating {name}"), kind: JobKind::Create { app, name, source, folder, make } }
    }

    pub(crate) fn open(path: PathBuf, folder: Arc<Folder>) -> Job {
        Job { label: format!("Loading {}", path.display()), kind: JobKind::Open { path, folder } }
    }

    pub(crate) fn save(save: Arc<saved::Save>) -> Job {
        Job { label: format!("Saving {}", save.path.display()), kind: JobKind::Save(save) }
    }

    /// Whether this job adds a document when it finishes (a load), rather than waiting on an engine.
    pub fn is_load(&self) -> bool {
        matches!(self.kind, JobKind::Load { .. } | JobKind::Create { .. } | JobKind::Open { .. })
    }

    /// Whether this job writes a Hadal document.
    pub fn is_save(&self) -> bool {
        matches!(self.kind, JobKind::Save(_))
    }

    /// Does or waits for the work. Blocks.
    pub fn run(self) -> Done {
        match self.kind {
            JobKind::Load { name, source, build } => {
                let result = build();
                Done(Finished::Load { name, source, result })
            }
            JobKind::Engine { port, reply } => reply.recv().unwrap_or_else(|_| stopped(port, None)),
            JobKind::Scan { folder, wanted } => {
                Done(Finished::Scan { wanted, result: abyss_hadal_remora::scan(&folder, false).map(Arc::new) })
            }
            JobKind::Create { app, name, source, folder, make } => {
                let result = make(&source);
                Done(Finished::Create { app, name, source, folder, result })
            }
            JobKind::Open { path, folder } => {
                let result = saved::read(&path, folder).map(Arc::new);
                Done(Finished::Open { path, result })
            }
            JobKind::Save(save) => {
                let result = save.write();
                Done(Finished::Save { save, result })
            }
            JobKind::Ready(d) => d,
        }
    }
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Job({})", self.label)
    }
}

/// The result for a request whose engine thread is gone (it panicked).
fn stopped(port: &'static str, export: Option<Export>) -> Done {
    let why = format!("{port} engine stopped (its thread panicked); restart Hadal");
    Done(Finished::Engine(Box::new(EngineDone {
        port,
        pixels: vec![],
        thumbnails: vec![],
        refused: vec![],
        refused_stroke: None,
        notices: vec![],
        synced: Err(why.clone()),
        export: export.map(|e| (e, Err(why))),
        devices: None,
    })))
}

/// One port's engine, running on its worker thread, and the shell's queue in front of it.
pub(crate) struct EngineSlot {
    port: &'static str,
    tx: Option<mpsc::Sender<Request>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// As the engine reported it after its last request.
    health: Arc<Mutex<EngineHealth>>,
    /// A request is with the worker. At most one is: later work waits here, so a burst of
    /// edits coalesces into one sync of the latest state.
    pub(crate) busy: bool,
    /// The documents as last sent. `None` until the first sync.
    pub(crate) sent: Option<Vec<EngineDoc>>,
    /// The last request failed. The next command retries it even if the documents did not
    /// change (as every command synced before ADR-012); finishing a job does not, so a broken
    /// engine cannot loop.
    pub(crate) failed: bool,
    pub(crate) exports: VecDeque<Export>,
    pub(crate) has_devices: bool,
    /// The `generation` of the device setting last sent.
    sent_device: Option<u64>,
    /// The device list is wanted with the next sync.
    pub(crate) list_devices: bool,
}

impl EngineSlot {
    pub(crate) fn start(engine: Box<dyn PortEngine>) -> EngineSlot {
        let port = engine.port();
        let has_devices = engine.has_devices();
        let (tx, rx) = mpsc::channel::<Request>();
        let health = Arc::new(Mutex::new(engine.health()));
        let h = health.clone();
        // One thread per engine, alive as long as the slot: requests to an engine run in order.
        // (Adapters no longer depend on it on Linux: port-harness forks them from its own
        // spawner thread, #59.)
        let thread = std::thread::Builder::new()
            .name(format!("hadal-engine-{port}"))
            .spawn(move || worker(engine, rx, h))
            .expect("cannot start an engine thread");
        EngineSlot {
            port,
            tx: Some(tx),
            thread: Some(thread),
            health,
            busy: false,
            sent: None,
            failed: false,
            exports: VecDeque::new(),
            has_devices,
            sent_device: None,
            list_devices: false,
        }
    }

    pub(crate) fn health(&self) -> EngineHealth {
        self.health.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// What serves this port, starting the engine if needed. Blocks until it answers.
    /// On `device`, so the health it leaves names the device the engine would use.
    pub(crate) fn version(&self, device: &DeviceChoice) -> Result<String, String> {
        let (reply, answer) = mpsc::channel();
        let gone = || format!("{} engine stopped (its thread panicked)", self.port);
        let tx = self.tx.as_ref().ok_or_else(gone)?;
        if self.has_devices && self.sent_device.is_none() {
            tx.send(Request::Device(device.clone())).map_err(|_| gone())?;
        }
        tx.send(Request::Version(reply)).map_err(|_| gone())?;
        answer.recv().map_err(|_| gone())?
    }

    /// Asks for what the engine wants saved with a document, as it has it once the requests before this
    /// one are done. Returns at once.
    pub(crate) fn keep(&self, doc: DocId) -> mpsc::Receiver<Option<Kept>> {
        let (reply, answer) = mpsc::channel();
        // Without a worker there is no answer, and nothing is kept.
        let _ = self.tx.as_ref().map(|tx| tx.send(Request::Keep(doc, reply)));
        answer
    }

    /// Has the engine get ready before it is needed, on `device` (the setting, with its generation).
    /// Returns at once.
    pub(crate) fn warm_up(&mut self, device: (u64, &DeviceChoice)) {
        // A worker that is gone is reported by the first request that needs it.
        let Some(tx) = &self.tx else { return };
        if self.has_devices && self.sent_device != Some(device.0) {
            // Noted as sent: a second time would start the device again.
            self.sent_device = Some(device.0);
            let _ = tx.send(Request::Device(device.1.clone()));
        }
        let _ = tx.send(Request::WarmUp);
    }

    /// Starts the next request this slot owes, if it is idle: queued exports first (each
    /// carries its own snapshot, taken earlier), then a sync if `docs` differ from what the
    /// engine was last sent, if the device setting (`device`, with its generation) is new to it,
    /// if its device list is wanted, or if the last request failed and a command just ran
    /// (`retry`).
    pub(crate) fn pump(&mut self, docs: &[EngineDoc], device: (u64, &DeviceChoice), retry: bool) -> Option<Job> {
        if self.busy {
            return None;
        }
        let new_device = self.has_devices && self.sent_device != Some(device.0);
        let list = self.list_devices && self.has_devices;
        let work = if let Some(e) = self.exports.pop_front() {
            self.sent = Some(e.docs.clone());
            Work::Export(e)
        } else if self.sent.as_deref() != Some(docs) || new_device || list || (retry && self.failed) {
            self.sent = Some(docs.to_vec());
            self.list_devices = false;
            Work::Sync { docs: docs.to_vec(), list }
        } else {
            return None;
        };
        let label = match &work {
            Work::Sync { .. } => format!("Waiting for {} engine", self.port),
            Work::Export(e) => format!("Exporting {} ({} engine)", e.path.display(), self.port),
        };
        if new_device {
            self.sent_device = Some(device.0);
            // A worker that is gone is reported by the request below.
            let _ = self.tx.as_ref().map(|tx| tx.send(Request::Device(device.1.clone())));
        }
        let (reply, rx) = mpsc::channel();
        self.busy = true;
        let export = match &work {
            Work::Export(e) => Some(e.clone()),
            Work::Sync { .. } => None,
        };
        let sent = self.tx.as_ref().is_some_and(|tx| tx.send(Request::Work { work, reply }).is_ok());
        let kind = if sent { JobKind::Engine { port: self.port, reply: rx } } else { JobKind::Ready(stopped(self.port, export)) };
        Some(Job { label, kind })
    }
}

impl Drop for EngineSlot {
    /// Closes the queue and waits for the worker to drop its engine, so the adapter has shut
    /// down when the shell is gone.
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn worker(mut engine: Box<dyn PortEngine>, rx: mpsc::Receiver<Request>, health: Arc<Mutex<EngineHealth>>) {
    let port = engine.port();
    let publish = |engine: &dyn PortEngine| *health.lock().unwrap_or_else(|e| e.into_inner()) = engine.health();
    while let Ok(request) = rx.recv() {
        let (work, reply) = match request {
            Request::Work { work, reply } => (work, reply),
            Request::Device(choice) => {
                engine.set_device(&choice);
                continue;
            }
            Request::Version(reply) => {
                let version = engine.version();
                publish(&*engine);
                let _ = reply.send(version);
                continue;
            }
            Request::Keep(doc, reply) => {
                let _ = reply.send(engine.keep(doc));
                continue;
            }
            Request::WarmUp => {
                let started = Instant::now();
                match engine.warm_up() {
                    Ok(()) => {
                        tracing::debug!(port, ms = started.elapsed().as_secs_f64() * 1000.0, "engine warmed up");
                        publish(&*engine);
                    }
                    // Its health stays as it was: nobody has asked for this engine yet.
                    Err(why) => tracing::warn!(port, "the engine did not warm up: {why}"),
                }
                continue;
            }
        };
        let kind = work.kind();
        let started = Instant::now();
        let done = match work {
            Work::Sync { docs, list } => {
                let mut done = sync(&mut *engine, docs, None);
                done.devices = list.then(|| engine.devices());
                done
            }
            Work::Export(e) => {
                let docs = e.docs.clone();
                sync(&mut *engine, docs, Some(e))
            }
        };
        let took = started.elapsed();
        if took > ENGINE_BUDGET {
            tracing::warn!(port, request = kind, ms = took.as_secs_f64() * 1000.0, "engine request over budget");
        } else {
            tracing::debug!(port, request = kind, ms = took.as_secs_f64() * 1000.0, "engine request");
        }
        publish(&*engine);
        // The shell may be gone (window closed mid-request); nothing to tell then.
        let _ = reply.send(Done(Finished::Engine(Box::new(done))));
    }
}

fn sync(engine: &mut dyn PortEngine, docs: Vec<EngineDoc>, export: Option<Export>) -> EngineDone {
    let mut ed = EngineDocs { docs, pixels: vec![], thumbnails: vec![], refused: vec![], refused_stroke: None, notices: vec![] };
    let synced = engine.sync(&mut ed);
    let export = export.map(|e| {
        let r = match &synced {
            Ok(()) => engine.export(e.doc, &e.path),
            Err(why) => Err(why.clone()),
        };
        (e, r)
    });
    let EngineDocs { pixels, thumbnails, refused, refused_stroke, notices, .. } = ed;
    EngineDone { port: engine.port(), pixels, thumbnails, refused, refused_stroke, notices, synced, export, devices: None }
}
