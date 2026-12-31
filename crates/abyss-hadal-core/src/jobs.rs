// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Work a command starts but does not finish: pixel loads and engine calls (ADR-012).
//!
//! A command changes the documents at once (they own the truth). Slow work that follows from it
//! comes back as [`Job`]s. Each engine lives with its app, on its own long-lived worker thread
//! (`abyss-hadal-app`), so a call into it never runs on the caller's thread, and that port's requests stay
//! in order. The shell tells an engine which revision of each document it should have; the worker
//! syncs, renders and sends back pixels. The GUI waits on jobs off its thread and passes each
//! [`Done`] to `Shell::finish`; headless runs wait on each job in turn, so scripts stay
//! sequential.

use crate::app::{AppEntry, OpenedImage};
use crate::docs::{Document, Documents};
use crate::journal::Folder;
use crate::saved;
use abyss_hadal_app::{
    DocAt, DocId, EngineHealth, EngineInfo, EngineRequest, ExportOptions, HoldId, Kept, Link, LiveStroke, Revision, Synced,
};
use abyss_hadal_remora::Listing;
use port_harness::device::DeviceChoice;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

/// One document as it is sent to its app's engines.
#[derive(Clone, Debug)]
pub(crate) struct Sent {
    id: DocId,
    app: &'static str,
    revision: Revision,
    source: PathBuf,
    name: String,
    /// Keeps a source Hadal owns on disk until no request needs it.
    folder: Option<Arc<Folder>>,
    /// The stroke under the pointer.
    stroke: Option<LiveStroke>,
}

impl PartialEq for Sent {
    /// Whether an engine need not hear of it.
    fn eq(&self, o: &Sent) -> bool {
        self.id == o.id && self.source == o.source && self.revision == o.revision && self.stroke == o.stroke
    }
}

impl Sent {
    fn at(&self, port: &str) -> DocAt {
        DocAt {
            id: self.id,
            revision: self.revision,
            source: self.source.clone(),
            name: self.name.clone(),
            kept: self.folder.as_ref().map(|f| f.kept(port)).filter(|p| p.is_file()),
            stroke: self.stroke.clone(),
        }
    }
}

/// The apps' documents as they are now, with the stroke under the pointer.
pub(crate) fn snapshot(docs: &Documents, live: Option<&(DocId, LiveStroke)>) -> Vec<Sent> {
    let of = |d: &Document| Sent {
        id: d.id,
        app: d.app,
        revision: d.state.revision,
        source: d.source.clone(),
        name: d.name.clone(),
        folder: d.folder.clone(),
        stroke: live.filter(|(id, _)| *id == d.id).map(|(_, stroke)| stroke.clone()),
    };
    docs.iter().map(of).collect()
}

/// States an app keeps although their documents went on or closed.
#[derive(Debug)]
struct Hold(HeldBy, HoldId);

#[derive(Clone)]
struct HeldBy(Arc<dyn Link>);

impl std::fmt::Debug for HeldBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an app")
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.0.release(self.1);
    }
}

/// An export waiting for its engine. `ports` are the document's app's ports still to try, in
/// order; the first is the one it is queued on.
#[derive(Clone, Debug)]
pub(crate) struct Export {
    pub(crate) doc: DocId,
    pub(crate) path: PathBuf,
    options: ExportOptions,
    pub(crate) ports: VecDeque<&'static str>,
    /// The app's documents as they were when `file.export` ran: the engine syncs to this first, so
    /// the file holds the edits made before the export and none made after.
    docs: Vec<Sent>,
    _hold: Arc<Hold>,
}

impl Export {
    /// Of `doc`, one of `app`'s in `docs`.
    pub(crate) fn new(app: &AppEntry, doc: DocId, path: PathBuf, options: ExportOptions, mut docs: Vec<Sent>) -> Export {
        docs.retain(|d| d.app == app.id);
        let states: Vec<_> = docs.iter().map(|d| (d.id, d.revision)).collect();
        let hold = Hold(HeldBy(app.link.clone()), app.link.hold(&states));
        Export { doc, path, options, ports: app.ports.iter().copied().collect(), docs, _hold: hold.into() }
    }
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
    pub(crate) done: Synced,
    /// The export that was asked for, with its result.
    pub(crate) export: Option<(Export, Result<u64, String>)>,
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
                e.done.pixels.len(),
                e.done.refused.len(),
                if e.done.synced.is_ok() { "ok" } else { "failed" }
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

enum JobKind {
    Load { name: String, source: PathBuf, build: Box<dyn FnOnce() -> Result<OpenedImage, String> + Send> },
    Engine { port: &'static str, reply: mpsc::Receiver<Synced>, export: Option<Export> },
    Scan { folder: PathBuf, wanted: u64 },
    Create { app: &'static str, name: String, source: PathBuf, folder: Arc<Folder>, made: mpsc::Receiver<Result<(), String>> },
    Open { path: PathBuf, folder: Arc<Folder> },
    Save(Arc<saved::Save>),
}

impl Job {
    pub(crate) fn load(name: String, source: PathBuf, build: Box<dyn FnOnce() -> Result<OpenedImage, String> + Send>) -> Job {
        Job { label: format!("Loading {name}"), kind: JobKind::Load { name, source, build } }
    }

    pub(crate) fn scan(folder: PathBuf, wanted: u64) -> Job {
        Job { label: format!("Reading {}", folder.display()), kind: JobKind::Scan { folder, wanted } }
    }

    /// Waits for the app to write `source`, which a new document starts from.
    pub(crate) fn create(
        app: &'static str,
        name: String,
        source: PathBuf,
        folder: Arc<Folder>,
        made: mpsc::Receiver<Result<(), String>>,
    ) -> Job {
        Job { label: format!("Creating {name}"), kind: JobKind::Create { app, name, source, folder, made } }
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
            JobKind::Engine { port, reply, export } => {
                let gone = |_| Synced::failed(format!("{port} engine stopped (its thread panicked); restart Hadal"));
                let mut done = reply.recv().unwrap_or_else(gone);
                let wrote = done.export.take().unwrap_or_else(|| Err(done.synced.clone().err().unwrap_or_default()));
                Done(Finished::Engine(Box::new(EngineDone { port, done, export: export.map(|e| (e, wrote)) })))
            }
            JobKind::Scan { folder, wanted } => {
                Done(Finished::Scan { wanted, result: abyss_hadal_remora::scan(&folder, false).map(Arc::new) })
            }
            JobKind::Create { app, name, source, folder, made } => {
                let result = made.recv().unwrap_or_else(|_| Err("making it stopped half way".into()));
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
        }
    }
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Job({})", self.label)
    }
}

/// The shell's queue in front of one port's engine, which runs on a thread of its app.
pub(crate) struct EngineSlot {
    port: &'static str,
    app: &'static str,
    link: Arc<dyn Link>,
    /// A request is with the engine. At most one is: later work waits here, so a burst of
    /// edits coalesces into one sync of the latest state.
    pub(crate) busy: bool,
    /// The app's documents as last sent. `None` until the first sync.
    pub(crate) sent: Option<Vec<Sent>>,
    /// The states its last request that worked was for: what is on screen.
    drawn: Vec<(DocId, Revision)>,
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
    pub(crate) fn new(link: Arc<dyn Link>, engine: EngineInfo) -> EngineSlot {
        EngineSlot {
            port: engine.port,
            app: link.manifest().id,
            link,
            busy: false,
            sent: None,
            drawn: vec![],
            failed: false,
            exports: VecDeque::new(),
            has_devices: engine.has_devices,
            sent_device: None,
            list_devices: false,
        }
    }

    /// Its request is done, and `worked` or not.
    pub(crate) fn finished(&mut self, worked: bool) {
        (self.busy, self.failed) = (false, !worked);
        if worked {
            self.drawn = self.sent.iter().flatten().map(|d| (d.id, d.revision)).collect();
        }
    }

    /// Whether it has done what `doc` is now.
    pub(crate) fn has_drawn(&self, doc: DocId, revision: Revision) -> bool {
        self.drawn.contains(&(doc, revision))
    }

    pub(crate) fn health(&self) -> EngineHealth {
        self.link.health(self.port)
    }

    fn send(&self, request: EngineRequest) {
        self.link.engine(self.port, request);
    }

    /// What serves this port, starting the engine if needed. Blocks until it answers.
    /// On `device`, so the health it leaves names the device the engine would use.
    pub(crate) fn version(&self, device: &DeviceChoice) -> Result<String, String> {
        if self.has_devices && self.sent_device.is_none() {
            self.send(EngineRequest::Device(device.clone()));
        }
        let (reply, answer) = mpsc::channel();
        self.send(EngineRequest::Version(reply));
        answer.recv().map_err(|_| format!("{} engine stopped (its thread panicked)", self.port))?
    }

    /// Asks for what the engine wants saved with a document, as it has it once the requests before this
    /// one are done. Returns at once.
    pub(crate) fn keep(&self, doc: DocId) -> mpsc::Receiver<Option<Kept>> {
        let (reply, answer) = mpsc::channel();
        // An engine that is gone gives no answer, and nothing is kept.
        self.send(EngineRequest::Keep(doc, reply));
        answer
    }

    /// Has the engine get ready before it is needed, on `device` (the setting, with its generation).
    /// Returns at once.
    pub(crate) fn warm_up(&mut self, device: (u64, &DeviceChoice)) {
        if self.has_devices && self.sent_device != Some(device.0) {
            // Noted as sent: a second time would start the device again.
            self.sent_device = Some(device.0);
            self.send(EngineRequest::Device(device.1.clone()));
        }
        // Nobody waits for it.
        self.send(EngineRequest::WarmUp(mpsc::channel().0));
    }

    /// Starts the next request this slot owes, if it is idle: queued exports first (each
    /// carries its own snapshot, taken earlier), then a sync if the app's documents in `docs` differ from
    /// what the engine was last sent, if the device setting (`device`, with its generation) is new to it,
    /// if its device list is wanted, or if the last request failed and a command just ran
    /// (`retry`).
    pub(crate) fn pump(&mut self, docs: &[Sent], device: (u64, &DeviceChoice), retry: bool) -> Option<Job> {
        if self.busy {
            return None;
        }
        let new_device = self.has_devices && self.sent_device != Some(device.0);
        let list = self.list_devices && self.has_devices;
        let ours = || docs.iter().filter(|d| d.app == self.app);
        let export = self.exports.pop_front();
        if let Some(e) = &export {
            self.sent = Some(e.docs.clone());
        } else if !self.sent.as_ref().is_some_and(|sent| sent.iter().eq(ours())) || new_device || list || (retry && self.failed) {
            self.sent = Some(ours().cloned().collect());
            self.list_devices = false;
        } else {
            return None;
        }
        if new_device {
            self.sent_device = Some(device.0);
            self.send(EngineRequest::Device(device.1.clone()));
        }
        // `sent` keeps their sources on disk until the next request, which waits for this one.
        let docs = self.sent.iter().flatten().map(|d| d.at(self.port)).collect();
        let (reply, answer) = mpsc::channel();
        self.busy = true;
        let label = match &export {
            Some(e) => format!("Exporting {} ({} engine)", e.path.display(), self.port),
            None => format!("Waiting for {} engine", self.port),
        };
        self.send(match &export {
            Some(e) => EngineRequest::Export { docs, doc: e.doc, path: e.path.clone(), options: e.options, reply },
            None => EngineRequest::Sync { docs, list, reply },
        });
        Some(Job { label, kind: JobKind::Engine { port: self.port, reply: answer, export } })
    }
}
