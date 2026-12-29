// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one handler context. Every command, the shell's and every app's, runs through
//! [`Registry::execute`] with a `&mut Context` (ADR-003, "Handler context").
//!
//! Apps see only the public methods: read the documents, edit the active document's own state
//! with an undo, set the status line. Everything else (UI state, history, engines, other
//! commands) is `pub(crate)`, so only the shell's commands reach it.

use crate::app::{App, ImageOpener};
use crate::docs::{DocId, DocState, Document, Documents};
use crate::frames::Frames;
use crate::jobs::{Done, EngineSlot, Finished, Job, snapshot};
use crate::journal::{Folder, Journal, Recovery, Syncer};
use crate::painting::Painting;
use crate::recipe;
use crate::reply::Exported;
use crate::saved::Save;
use crate::ui::Ui;
use brush_model::commands::rename_images;
use command_registry::{CommandError, Effect, History, Invocation, Kind, ParamKind, Registry, Value};
use std::any::Any;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

/// An app as the shell keeps it.
pub(crate) struct AppEntry {
    pub(crate) app: Box<dyn App>,
    pub(crate) id: &'static str,
    pub(crate) file_types: &'static [&'static str],
    pub(crate) document_type: Option<&'static str>,
    /// The ports the app supplied engines for, in its order.
    pub(crate) ports: Vec<&'static str>,
}

pub struct Context {
    /// Built once at start and never changed; shared so a handler can run other commands.
    pub(crate) registry: Arc<Registry<Context>>,
    pub(crate) apps: Vec<AppEntry>,
    pub(crate) docs: Documents,
    pub(crate) ui: Ui,
    /// The brush in hand and the stroke under the pointer.
    pub(crate) painting: Painting,
    /// The export queue's folder, for the `queue.*` commands.
    pub(crate) queue_dir: Option<PathBuf>,
    /// The user's font library folder, for the `font.*` commands.
    pub(crate) fonts_dir: Option<PathBuf>,
    /// Opens image files for `file.open`.
    pub(crate) images: Option<Arc<dyn ImageOpener>>,
    /// The GUI's frame watchdog, for `app.save_frame_times`.
    pub(crate) frames: Option<Arc<Frames>>,
    /// One engine per port name, each on its own worker thread.
    pub(crate) engines: BTreeMap<&'static str, EngineSlot>,
    pub(crate) histories: BTreeMap<DocId, History<Context>>,
    /// Where open documents keep their working folders (`journal.rs`).
    pub(crate) documents_dir: Option<PathBuf>,
    /// Present when edits are journalled.
    pub(crate) syncer: Option<Syncer>,
    /// The crash journals of the documents that have one.
    pub(crate) journals: BTreeMap<DocId, Journal>,
    /// The unsaved edits of earlier runs, as last looked at.
    pub(crate) recoveries: Vec<Recovery>,
    /// The last save of each document. Alive while it runs; a job that is lost lets go of it too.
    pub(crate) saving: BTreeMap<DocId, Weak<Save>>,
    /// The status line a handler set (`say`), instead of the command's title.
    pub(crate) status: Option<String>,
    /// Slow work handlers queued while the current command ran (loads). The shell hands these
    /// out with the engine work the command caused.
    pub(crate) jobs: Vec<Job>,
    /// A status line to work out once the command's jobs have finished, for a command that
    /// reports on what those jobs do (`app.engine_status`). Headless runs use it; the GUI, which
    /// does not wait, shows the line the handler set.
    pub(crate) status_after: Option<fn(&Context) -> String>,
    /// The file the last finished export wrote, for a structured reply (`reply.rs`).
    pub(crate) exported: Option<Exported>,
}

pub(crate) fn no_doc() -> String {
    "no open document".into()
}

impl Context {
    /// The open documents.
    pub fn docs(&self) -> &Documents {
        &self.docs
    }

    pub fn active_doc(&self) -> Option<&Document> {
        self.docs.active()
    }

    /// Sets the line the command reports (status bar, log), instead of its title.
    pub fn say(&mut self, msg: impl Into<String>) {
        self.status = Some(msg.into());
    }

    /// Whether the active document, if there is one, belongs to `app`: the check behind every app
    /// command that needs a document. With none open, `CommandSpec::ready` has the answer.
    pub(crate) fn owned_by(&self, app: &str, title: &str) -> Result<(), CommandError> {
        let Some(doc) = self.docs.active().filter(|d| d.app != app) else { return Ok(()) };
        let types: Vec<String> =
            self.app(app).into_iter().flat_map(|a| a.file_types.iter().copied().chain(a.document_type)).map(|t| format!(".{t}")).collect();
        let types = match types.as_slice() {
            [] => "its own".to_string(),
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        };
        Err(CommandError::Failed(format!("{title} works on {types} files, not on `{}`", doc.name)))
    }

    /// Edits the active document's app state of type `S`. `f` changes it and returns the undo;
    /// the undo later finds the same document by id. Fails with no document, or if the active
    /// document holds another app's state.
    pub fn edit_active<S: Any>(&mut self, f: impl FnOnce(&mut S) -> Box<dyn FnOnce(&mut S) + Send>) -> Result<Effect<Context>, String> {
        let doc = self.docs.active_mut().ok_or_else(no_doc)?;
        let id = doc.id;
        let name = doc.name.clone();
        let state = (*doc.state).as_any_mut().downcast_mut::<S>().ok_or_else(|| format!("this command does not apply to `{name}`"))?;
        let undo = f(state);
        Ok(Effect::Undoable(Box::new(move |ctx: &mut Context| {
            if let Some(s) = ctx.docs.get_mut(id).and_then(|d| (*d.state).as_any_mut().downcast_mut::<S>()) {
                undo(s)
            }
        })))
    }

    /// Opens a new document of `app` that comes from no file of the user's. `make` writes the file it
    /// starts from, of a type `app` opens: `ext` is its extension. Hadal keeps that file while the
    /// document is open, so saving, recipes and crash recovery work as for any other. `make` runs off
    /// the caller's thread and may block. The document appears once it is done.
    pub fn create(
        &mut self,
        app: &str,
        name: impl Into<String>,
        ext: &str,
        make: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
    ) -> Result<Effect<Context>, String> {
        let entry = self.app(app).ok_or_else(|| format!("this build has no app `{app}`"))?;
        if !entry.file_types.contains(&ext) {
            return Err(format!("app `{app}` does not open .{ext} files"));
        }
        let app = entry.id;
        let folder = Folder::create(self.documents_dir.as_deref().ok_or(crate::saving::NO_FOLDER)?)?;
        self.jobs.push(Job::create(app, name.into(), folder.source(ext), folder, Box::new(make)));
        Ok(Effect::Done)
    }

    /// Runs `inv`. Relative path parameters resolve against `base` (a command file's folder).
    /// The one dispatch path: the GUI, command files, recipes and IPC all end here. Engines are
    /// not called here: the shell starts their work afterwards ([`Context::pump`]), off this
    /// thread.
    pub(crate) fn run(&mut self, inv: &Invocation, base: Option<&Path>) -> Result<String, CommandError> {
        self.run_command(inv, base)
    }

    fn run_command(&mut self, inv: &Invocation, base: Option<&Path>) -> Result<String, CommandError> {
        let inv = self.resolve_paths(inv, base);
        let reg = Arc::clone(&self.registry);
        let (spec, _) = reg.validate(&inv)?;
        // Before any handler or file write: a refused command changes nothing.
        spec.ready(self.docs.active_id().is_some())?;
        self.status = None;
        if spec.kind == Kind::Edit {
            // History lives in the context the command borrows, so it steps out while the edit runs.
            let doc = self.docs.active_id().ok_or_else(|| CommandError::Failed(no_doc()))?;
            // Before it runs: its document's state and its history name the copies.
            let mut inv = inv;
            rename_images(&mut inv, |image| self.capture(doc, image)).map_err(CommandError::Failed)?;
            let mut h = self.histories.remove(&doc).unwrap_or_default();
            let r = h.execute(&reg, self, &inv);
            self.histories.insert(doc, h);
            r?;
        } else {
            reg.execute(self, &inv)?;
        }
        self.prune();
        Ok(self.status.take().unwrap_or_else(|| spec.title.to_string()))
    }

    /// Starts the engine work the documents now need, one request per idle engine (opens,
    /// edits, undo, redo and closes all land there), and hands out every queued job. `retry`
    /// (after a command) also retries an engine whose last request failed.
    pub(crate) fn pump(&mut self, retry: bool) -> Vec<Job> {
        let mut jobs = std::mem::take(&mut self.jobs);
        let device = (self.ui.device.generation(), self.ui.device.choice());
        if !self.engines.is_empty() {
            let docs = snapshot(&self.docs);
            // The stroke under the pointer goes only to the engines of its document's app: the others
            // would sync for every move of it.
            let mut painted = None;
            if let Some((id, live)) = self.painting.live()
                && let Some(at) = docs.iter().position(|d| d.id == *id)
            {
                let mut docs = docs.clone();
                docs[at].stroke = Some(live.clone());
                painted = self.app(docs[at].app).map(|a| (a.ports.clone(), docs));
            }
            let docs_for = |port| match &painted {
                Some((ports, painted)) if ports.contains(port) => painted,
                _ => &docs,
            };
            jobs.extend(self.engines.iter_mut().filter_map(|(port, e)| e.pump(docs_for(port), device, retry)));
        }
        jobs
    }

    /// Applies a finished job to the documents. `Ok(Some(line))` replaces the command's status
    /// line (a load or an export finished); `Ok(None)` leaves it.
    pub(crate) fn apply(&mut self, done: Done) -> Result<Option<String>, String> {
        match done.0 {
            Finished::Load { name, source, result } => {
                let image = result.map_err(|e| format!("{}: {e}", source.display()))?;
                let id = self.open_in(crate::SHELL_DOCS, source, name.clone(), Box::new(()));
                self.docs.set_image(id, image.pyramid);
                Ok(Some(match image.notice {
                    Some(notice) => format!("Opened {name}. {notice}"),
                    None => format!("Opened {name}"),
                }))
            }
            Finished::Create { app, name, source, folder, result } => {
                result.map_err(|e| format!("{name}: {e}"))?;
                let state = self.app(app).expect("checked when it was queued").app.new_doc(&source);
                let id = self.open_in(app, source, name.clone(), state);
                let d = self.docs.get_mut(id).expect("just opened");
                (d.folder, d.stamp) = (Some(folder), None);
                Ok(Some(format!("Created {name}")))
            }
            Finished::Open { path, result } => self.opened(path, result).map(Some),
            Finished::Save { save, result } => self.saved(&save, result).map(Some),
            Finished::Scan { wanted, result } => {
                let b = &mut self.ui.remora;
                if wanted != b.wanted {
                    return Ok(None);
                }
                b.reading = false;
                b.listing = Some(result.clone());
                result.map(|_| Some(b.summary()))
            }
            Finished::Engine(e) => {
                let e = *e;
                for p in e.pixels {
                    if p.edited {
                        self.docs.edit_image(p.doc, p.pyramid);
                    } else {
                        self.docs.set_image(p.doc, p.pyramid);
                    }
                }
                for (id, thumbnails) in e.thumbnails {
                    if let Some(d) = self.docs.get_mut(id) {
                        d.thumbnails = thumbnails;
                    }
                }
                // A document the engine refused is gone again, with its history.
                for id in &e.refused {
                    // Not the user closing it: a journal stays, to be offered again.
                    self.journals.remove(id);
                    self.docs.remove(*id);
                }
                self.prune();
                if let Some(id) = e.refused_stroke {
                    self.painting.refused(id);
                }
                if let Some(list) = e.devices {
                    self.ui.device.set_list(e.port, list);
                }
                let slot = self.engines.get_mut(e.port).expect("an engine finishes only for a slot it has");
                slot.busy = false;
                slot.failed = e.synced.is_err();
                match e.export {
                    None => e.synced.map(|()| (!e.notices.is_empty()).then(|| e.notices.join(" "))),
                    Some((x, Ok(bytes))) => {
                        self.exported = Some(Exported {
                            path: x.path.display().to_string(),
                            bytes,
                            port: e.port.to_string(),
                            engine: slot.health().version,
                        });
                        Ok(Some(format!("Exported {} ({bytes} bytes)", x.path.display())))
                    }
                    // The sync failed: that is the reason.
                    Some((_, Err(_))) if e.synced.is_err() => e.synced.map(|()| None),
                    // This engine cannot export it: try the app's next port, if any.
                    Some((mut x, Err(why))) => {
                        x.ports.pop_front();
                        match x.ports.front().copied().and_then(|p| self.engines.get_mut(p)) {
                            Some(next) => {
                                next.exports.push_back(x);
                                Ok(None)
                            }
                            None => Err(why),
                        }
                    }
                }
            }
        }
    }

    /// Starts a top-level command: what it does to any history can be taken back with
    /// [`Context::roll_back`]. Commands a handler runs (a recipe's edits) share the mark.
    pub(crate) fn mark(&mut self) {
        self.histories.values_mut().for_each(History::mark);
    }

    /// Whether an engine the document's app uses refused its last sync, so what the document
    /// holds is not what the engine holds (ADR-016).
    pub(crate) fn out_of_sync(&self, doc: DocId) -> bool {
        let Some(app) = self.docs.get(doc).and_then(|d| self.app(d.app)) else { return false };
        app.ports.iter().any(|p| self.engines.get(p).is_some_and(|e| e.failed))
    }

    /// Takes back what the current top-level command did to the documents' histories (edits,
    /// undo, redo), for every document if `all`, else only for documents that are out of sync.
    /// `Ok(true)` if anything was taken back.
    pub(crate) fn roll_back(&mut self, all: bool) -> Result<bool, String> {
        let docs: Vec<DocId> =
            self.histories.iter().filter(|(id, h)| h.changed() && (all || self.out_of_sync(**id))).map(|(id, _)| *id).collect();
        let reg = Arc::clone(&self.registry);
        let was_active = self.docs.active_id();
        let mut r = Ok(!docs.is_empty());
        for doc in docs {
            // Edits act on the active document, so each history rolls back with its own active.
            if self.docs.get(doc).is_none() {
                continue;
            }
            self.docs.set_active(Some(doc));
            let mut h = self.histories.remove(&doc).expect("listed above");
            if let Err(e) = h.rollback(&reg, self) {
                r = Err(e.to_string());
            }
            self.histories.insert(doc, h);
            // The journal may have what was just taken back.
            if self.journals.contains_key(&doc)
                && let Err(e) = self.begin_journal(doc)
            {
                tracing::warn!("a crash journal is behind its document: {e}");
            }
        }
        self.docs.set_active(was_active);
        r
    }

    pub(crate) fn engine_statuses(&self) -> Vec<crate::EngineStatus> {
        // The image opener holds no documents, so it is never out of sync.
        let images = self.images.iter().map(|i| crate::EngineStatus {
            port: i.port(),
            busy: i.busy(),
            out_of_sync: false,
            has_devices: false,
            health: i.health(),
        });
        self.engines
            .iter()
            .map(|(port, e)| crate::EngineStatus {
                port,
                busy: e.busy,
                out_of_sync: e.failed,
                has_devices: e.has_devices,
                health: e.health(),
            })
            .chain(images)
            .collect()
    }

    /// Forgets the histories and journals of documents that are closed.
    fn prune(&mut self) {
        let docs = &self.docs;
        self.histories.retain(|id, _| docs.get(*id).is_some());
        self.painting.prune(docs);
        self.saving.retain(|_, save| save.strong_count() > 0);
        let closed = |id: &DocId, _: &mut Journal| docs.get(*id).is_none();
        self.journals.extract_if(.., closed).for_each(|(_, j)| j.discard());
    }

    /// The app that opens files with `path`'s extension.
    pub(crate) fn app_for(&self, path: &Path) -> Option<&AppEntry> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        self.apps.iter().find(|a| a.file_types.contains(&ext.as_str()))
    }

    pub(crate) fn app(&self, id: &str) -> Option<&AppEntry> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// Adds a document owned by `app`, with that app's fresh state, and makes it active.
    pub(crate) fn open_in(&mut self, app: &'static str, source: PathBuf, name: String, state: Box<dyn DocState>) -> DocId {
        self.docs.add(source, name, app, state)
    }

    /// `inv` with `f` of each of its path parameters. An empty one names no file and stays.
    fn map_params(&self, inv: &Invocation, f: impl Fn(&Path) -> String) -> Invocation {
        let mut inv = inv.clone();
        for p in self.registry.spec(&inv.id).iter().flat_map(|s| &s.params).filter(|p| p.kind == ParamKind::Path) {
            if let Some(Value::Text(s)) = inv.args.get_mut(p.name)
                && !s.is_empty()
            {
                *s = f(Path::new(s.as_str()));
            }
        }
        inv
    }

    /// `inv` with `f` of each path in it: its parameters, and the images of a stroke's brush.
    fn map_paths(&self, inv: &Invocation, f: impl Fn(&Path) -> String) -> Invocation {
        let mut inv = self.map_params(inv, &f);
        let Ok(()) = rename_images(&mut inv, |p| Ok::<_, Infallible>(f(Path::new(p))));
        inv
    }

    pub(crate) fn resolve_paths(&self, inv: &Invocation, base: Option<&Path>) -> Invocation {
        let Some(base) = base else { return inv.clone() };
        self.map_paths(inv, |p| if p.is_relative() { base.join(p) } else { p.into() }.display().to_string())
    }

    /// `inv` with its paths as a file in `dir` should write them: relative to `dir` where possible
    /// (ADR-008). The inverse of [`Context::resolve_paths`] with `dir` as base.
    pub(crate) fn portable_paths(&self, inv: &Invocation, dir: &Path) -> Invocation {
        self.map_paths(inv, |p| crate::paths::portable(dir, p))
    }

    /// As [`Context::portable_paths`], but the images of a stroke's brush stay as they are.
    pub(crate) fn portable_params(&self, inv: &Invocation, dir: &Path) -> Invocation {
        self.map_params(inv, |p| crate::paths::portable(dir, p))
    }

    /// Copies a brush's image into the working folder of `doc` and returns the copy's path, which the
    /// stroke then names instead (ADR-063). So the stroke stays the same after the file changed or went,
    /// and saving finds it. Without a folder for documents the image stays where it is.
    pub(crate) fn capture(&mut self, doc: DocId, path: &str) -> Result<String, String> {
        let (Some(root), Some(d)) = (&self.documents_dir, self.docs.get_mut(doc)) else { return Ok(path.into()) };
        let folder = match &d.folder {
            Some(f) => f,
            None => d.folder.insert(Folder::create(root)?),
        };
        folder.capture(Path::new(path)).map(|p| p.display().to_string())
    }
}

pub(crate) fn read_command_file(path: &Path) -> Result<recipe::CommandFile, String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    recipe::parse(&src).map_err(|e| format!("{}:\n{e}", path.display()))
}
