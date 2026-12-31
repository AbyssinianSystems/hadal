// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one entry point for commands.

use crate::app::{self, AppEntry, ImageOpener, SHELL_SET, SHELL_SET_VERSION};
use crate::commands;
use crate::context::Context;
use crate::docs::{Document, Documents};
use crate::frames::Frames;
use crate::jobs::{Done, EngineSlot, Job};
use crate::journal::{self, Recovery, Syncer};
use crate::painting;
use crate::recipe;
use crate::reply::{CommandResult, Reply};
use crate::settings::{DeviceSetting, PenSetting};
use crate::ui::{RECOVERIES, Ui, default_layout, with_new_panels};
use abyss_hadal_app::{Choice, Choices, DocId, EngineHealth, EngineState, ExportType, Link};
use command_registry::{CommandError, HistoryEntry, Invocation, Registry, Value};
use dock_layout::Layout;
use port_harness::device::{DeviceChoice, DeviceStatus};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct Config {
    /// The user's saved layout: loaded at start if present, written by `layout.save`.
    pub layout_path: Option<PathBuf>,
    /// The user's settings file (`settings.rs`): read at start, written by `device.use` when told
    /// to save.
    pub settings_path: Option<PathBuf>,
    /// The device setting while the user has saved none. The default is the CPU, so that a script
    /// gives the same file on every machine; the GUI passes `Auto` (ADR-051).
    pub device: DeviceChoice,
    /// The export queue's folder (`queue.rs`); `None` leaves the `queue.*` commands refusing.
    pub queue_dir: Option<PathBuf>,
    /// The user's font library (ADR-024); `None` leaves the `font.*` commands refusing.
    pub fonts_dir: Option<PathBuf>,
    /// Where open documents keep their working folders (ADR-056); `None` leaves saving and opening
    /// Hadal documents refusing.
    pub documents_dir: Option<PathBuf>,
    /// Journal every edit in `documents_dir`, and look there for what a crash left. The GUI does. A
    /// headless run does not: its command file can run again.
    pub journal: bool,
    /// Opens image files no app claims; `None` leaves `file.open` refusing them.
    pub images: Option<Arc<dyn ImageOpener>>,
    /// The GUI's frame watchdog (ADR-030); `None` (no window) leaves `app.save_frame_times` refusing.
    pub frames: Option<Arc<Frames>>,
}

/// The shell: the command registry, the apps, the documents, the UI state, history and engines.
/// Everything changes through [`Shell::run`]; the rest of the API reads, apart from
/// [`Shell::set_viewport`], which follows the window.
pub struct Shell {
    pub(crate) ctx: Context,
}

impl Shell {
    /// Builds the shell with `apps` linked in. A saved layout that fails to load is reported and
    /// replaced by the default.
    ///
    /// Panics on an app bug: a malformed or duplicate app id, a command outside the app's prefix,
    /// a duplicate command id or shortcut, a parameter called `version`, or two apps claiming one file type
    /// or one port.
    pub fn new(config: Config, apps: Vec<Arc<dyn Link>>) -> (Shell, Option<String>) {
        Shell::with_programs(config, apps, vec![])
    }

    /// As [`Shell::new`], with apps that are programs of their own (`abyss_hadal_app::program`) after those in
    /// `linked`. They come from elsewhere, so one that clashes with Hadal or an app before it is no bug: it is
    /// left out, and the warning says why.
    pub fn with_programs(config: Config, linked: Vec<Arc<dyn Link>>, programs: Vec<Arc<dyn Link>>) -> (Shell, Option<String>) {
        let mut registry = Registry::default();
        commands::register(&mut registry.command_set(SHELL_SET, SHELL_SET_VERSION));
        let mut entries: Vec<AppEntry> = vec![];
        let mut engines = BTreeMap::new();
        let mut left_out = vec![];
        let apps = linked.into_iter().map(|a| (a, false)).chain(programs.into_iter().map(|a| (a, true)));
        for (link, is_program) in apps {
            let app = link.manifest();
            if let Err(why) = app::fits(&app, &entries, &registry) {
                assert!(is_program, "{why}");
                tracing::warn!("app `{}` is left out: {why}", app.id);
                left_out.push(format!("app `{}` is left out: {why}", app.id));
                continue;
            }
            for e in &app.engines {
                // Each app has engines of its own, and the status line, Tide and `--engines` name them by port.
                engines.insert(e.port, EngineSlot::new(link.clone(), *e));
            }
            entries.push(AppEntry::new(link.clone(), &app));
            app::register(&mut registry.command_set(app.id, app.commands_version), &link, app);
        }
        painting::register(&mut registry, &entries);
        // `version` in a `command` block is an error that points at the file's pins (ADR-007).
        if let Some(s) = registry.specs().find(|s| s.params.iter().any(|p| p.name == "version")) {
            panic!("`{}` has a parameter `version`: that name is reserved", s.id);
        }
        let (layout, warning) = match &config.layout_path {
            Some(p) if p.exists() => {
                match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|s| Layout::parse(&s).map_err(|e| e.to_string())) {
                    Ok(l) => match with_new_panels(l) {
                        Some(l) => (l, None),
                        None => (
                            default_layout(),
                            Some(format!("{}: panels changed since it was saved; using the default layout", p.display())),
                        ),
                    },
                    Err(e) => (default_layout(), Some(format!("{}: {e}; using the default layout", p.display()))),
                }
            }
            _ => (default_layout(), None),
        };
        let pen = PenSetting::load(config.settings_path.clone());
        let (device, problem) = DeviceSetting::load(config.settings_path, config.device);
        left_out.extend(warning.into_iter().chain(problem));
        let warning = (!left_out.is_empty()).then(|| left_out.join("; "));
        let journalling = config.documents_dir.as_ref().filter(|_| config.journal).map(|dir| (Syncer::start(), dir));
        let (syncer, recoveries, warning) = match journalling {
            None => (None, vec![], warning),
            Some((Ok(s), dir)) => (Some(s), journal::recoveries(dir), warning),
            Some((Err(e), _)) => (None, vec![], Some(format!("edits will not survive a crash: cannot start a thread: {e}"))),
        };
        let ctx = Context {
            registry: Arc::new(registry),
            apps: entries,
            docs: Documents::default(),
            painting: Default::default(),
            ui: Ui::new(layout, config.layout_path, device, pen),
            queue_dir: config.queue_dir,
            fonts_dir: config.fonts_dir,
            images: config.images,
            frames: config.frames,
            engines,
            histories: BTreeMap::new(),
            documents_dir: config.documents_dir,
            syncer,
            journals: BTreeMap::new(),
            recoveries,
            saving: Default::default(),
            status: None,
            jobs: vec![],
            status_after: None,
            exported: None,
        };
        (Shell { ctx }, warning)
    }

    /// Runs one command and waits for the work it started (loads, engine syncs, exports), so
    /// the next command sees its result. Returns a short line for a status bar or log. The
    /// headless path: command files, recipes and IPC run every command this way.
    pub fn run(&mut self, inv: &Invocation) -> Result<String, CommandError> {
        self.run_at(inv, None)
    }

    fn run_at(&mut self, inv: &Invocation, base: Option<&Path>) -> Result<String, CommandError> {
        let (r, jobs) = self.start(inv, base);
        let after = self.ctx.status_after.take();
        // Wait even if the command failed: engines follow the documents as they are now.
        let (line, failed) = self.wait(jobs);
        if let (Ok(_), Some(say)) = (&r, after) {
            // The command reports on the engines: its answer is their state now, and an
            // engine that is still down is in that answer, not an error of this command.
            return Ok(say(&self.ctx));
        }
        let Some(e) = failed else {
            return r.map(|msg| line.unwrap_or(msg));
        };
        // An engine refused what the command did. A headless caller cannot look at the document
        // and decide, so the edit comes back out and the engine is sent the state it last
        // accepted (ADR-016). The GUI path (`submit`) keeps the edit instead.
        let e = match self.ctx.roll_back(false) {
            Ok(false) => e,
            Ok(true) => {
                let (_, again) = self.wait_pump();
                match again {
                    None => CommandError::Failed(format!("{e}; rolled back")),
                    Some(a) => CommandError::Failed(format!("{e}; rolled back, but the engine is still out of sync: {a}")),
                }
            }
            Err(u) => {
                self.wait_pump();
                CommandError::Failed(format!("{e}; could not roll back: {u}"))
            }
        };
        // The command's own error comes first: it is the earlier one.
        Err(r.err().unwrap_or(e))
    }

    /// Starts whatever the engines now owe and waits for it.
    fn wait_pump(&mut self) -> (Option<String>, Option<CommandError>) {
        let jobs = self.ctx.pump(true);
        self.wait(jobs)
    }

    /// Runs jobs, and the jobs they start, to the end. Returns the last status line and the
    /// first failure.
    fn wait(&mut self, jobs: Vec<Job>) -> (Option<String>, Option<CommandError>) {
        let mut waiting: std::collections::VecDeque<Job> = jobs.into();
        let mut line = None;
        let mut failed = None;
        while let Some(job) = waiting.pop_front() {
            let (r, more) = self.finish(job.run());
            waiting.extend(more);
            match r {
                Ok(Some(l)) => line = Some(l),
                Ok(None) => {}
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        (line, failed)
    }

    /// Runs one command without waiting: the GUI path, so neither a large file nor a slow or
    /// restarting engine freezes the window (ADR-012). The documents change at once; the work
    /// that follows (decoding an image, building a test image, every engine call) comes back as
    /// [`Job`]s. Run each off this thread with [`Job::run`], then pass its [`Done`] to
    /// [`Shell::finish`] here. A document that needs a load appears only when its job finishes.
    pub fn submit(&mut self, inv: &Invocation) -> (Result<String, CommandError>, Vec<Job>) {
        let (r, jobs) = self.start(inv, None);
        self.ctx.status_after = None;
        let loads: Vec<&Job> = jobs.iter().filter(|j| j.is_load()).collect();
        let r = r.map(|msg| match loads.as_slice() {
            [] => msg,
            [l] => l.label.clone(),
            many => format!("Loading {} documents", many.len()),
        });
        (r, jobs)
    }

    fn start(&mut self, inv: &Invocation, base: Option<&Path>) -> (Result<String, CommandError>, Vec<Job>) {
        self.ctx.mark();
        let r = self.ctx.run(inv, base);
        if r.is_err() {
            // A refused command queues nothing it would have loaded.
            self.ctx.jobs.retain(|j| !j.is_load());
        }
        // Before the command counts as done (ADR-045).
        let r = match self.ctx.record() {
            Ok(()) => r,
            Err(e) => {
                tracing::warn!("cannot write a crash journal: {e}");
                r.map(|msg| format!("{msg}. Unsaved edits would not survive a crash: {e}"))
            }
        };
        (r, self.ctx.pump(true))
    }

    /// Applies a finished job: adds a loaded document, gives documents the pixels an engine
    /// rendered, closes one it refused, or reports an export. Returns the status line it
    /// replaces the command's with, if any, and the jobs it starts next (an engine that had
    /// fallen behind catches up to the latest state).
    pub fn finish(&mut self, done: Done) -> (Result<Option<String>, CommandError>, Vec<Job>) {
        let r = self.ctx.apply(done).map_err(CommandError::Failed);
        (r, self.ctx.pump(false))
    }

    /// Sets the device for the run that starts now, over the saved setting; `None` for no choice of
    /// its own. Returns the last run's, to put back. Whoever runs several scripts in one shell
    /// calls this around each, so that `device.use` in one does not reach the next.
    pub fn swap_run_device(&mut self, choice: Option<DeviceChoice>) -> Option<DeviceChoice> {
        self.ctx.ui.device.swap_run(choice)
    }

    /// Runs every command in a file, in order, stopping at the first failure. Bad pins or a
    /// command that cannot be upgraded (ADR-007) refuse the whole file before any runs. Relative paths in
    /// the file resolve against the file's folder. A device the file chooses ends with it.
    pub fn run_file(&mut self, path: &Path) -> Result<Vec<String>, String> {
        let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let before = self.swap_run_device(None);
        let r = self.run_text(&src, path.parent());
        self.swap_run_device(before);
        r.map_err(|e| e.replace("<input>", &path.display().to_string()))
    }

    /// Runs command-file text (the same HCL grammar), in order, stopping at the first failure.
    /// Each command's work finishes before the next starts. Relative paths resolve against
    /// `base`. Returns one log line per command.
    pub fn run_text(&mut self, src: &str, base: Option<&Path>) -> Result<Vec<String>, String> {
        let reply = self.run_reply(src, base);
        if reply.ok { Ok(reply.lines()) } else { Err(reply.lines().join("\n")) }
    }

    /// As [`Shell::run_text`], with one structured result per command that ran: what `hadal
    /// serve` answers.
    pub fn run_reply(&mut self, src: &str, base: Option<&Path>) -> Reply {
        match recipe::parse(src).and_then(|f| f.current(&self.ctx.registry)) {
            Ok(commands) => self.run_all(&commands, base),
            Err(e) => Reply::refused(format!("<input>:\n{e}")),
        }
    }

    /// Runs commands already at this build's versions, in order, as [`Shell::run_text`] does.
    pub fn run_all(&mut self, commands: &[Invocation], base: Option<&Path>) -> Reply {
        let mut results = vec![];
        for (i, inv) in commands.iter().enumerate() {
            self.ctx.exported = None;
            let r = self.run_at(inv, base);
            let ok = r.is_ok();
            results.push(CommandResult {
                command: inv.id.clone(),
                ok,
                message: r.unwrap_or_else(|e| e.to_string()),
                doc: self.ctx.docs.active_id().map(|d| d.0),
                exported: self.ctx.exported.take(),
            });
            if !ok {
                let error = format!("command {} of {} failed", i + 1, commands.len());
                return Reply { ok: false, results, error: Some(error) };
            }
        }
        Reply { ok: true, results, error: None }
    }

    /// Whether `id` can run now, by its preconditions alone (parameters are not checked): an
    /// open document if it needs one, and its own check (for example Undo needs something to
    /// undo). The GUI disables menu items, palette rows and buttons on this, and refuses
    /// shortcuts.
    pub fn ready(&self, id: &str) -> Result<(), CommandError> {
        let spec = self.ctx.registry.spec(id).ok_or_else(|| CommandError::Unknown(id.into()))?;
        spec.ready(self.ctx.docs.active_id().is_some())?;
        self.ctx.registry.check(&self.ctx, id)
    }

    /// What the window is called: after the app of the active document, if that has a name of its own.
    pub fn title(&self) -> &'static str {
        self.ctx.docs.active().and_then(|d| self.ctx.app(d.app)?.title).unwrap_or("Hadal")
    }

    /// The valid values of the list named `source` (`ParamSpec::choices`), for pickers. A list of an
    /// app's has values only while one of its documents is active.
    pub fn choices(&self, source: &str) -> Choices {
        if let Some(doc) = self.ctx.docs.active()
            && source.split_once('.').is_some_and(|(app, _)| app == doc.app)
            && let Some(entry) = self.ctx.app(doc.app)
        {
            return entry.link.choices(doc.id, source);
        }
        if source == RECOVERIES {
            let choice = |r: &Recovery| Choice { value: Value::Text(r.id.clone()), label: r.name.clone() };
            return Choices { list: self.ctx.recoveries.iter().map(choice).collect(), picked: None };
        }
        Choices { list: self.ctx.ui.choices(source), picked: None }
    }

    /// Every command, the shell's and every app's.
    pub fn registry(&self) -> &Registry<Context> {
        &self.ctx.registry
    }

    pub fn docs(&self) -> &Documents {
        &self.ctx.docs
    }

    pub fn active_doc(&self) -> Option<&Document> {
        self.ctx.docs.active()
    }

    /// Whether an engine refused the document's last change, so the document holds edits its
    /// engine does not (pixels and exports are behind). Only the GUI path leaves a document
    /// this way (ADR-016); the next command retries the engine, and Undo takes the edit back.
    pub fn out_of_sync(&self, doc: DocId) -> bool {
        self.ctx.out_of_sync(doc)
    }

    /// Whether the document changed since its engines last gave it pixels: what is on screen, and how large
    /// it is, is from before.
    pub fn is_behind(&self, doc: DocId) -> bool {
        self.ctx.is_behind(doc)
    }

    /// Whether the document has edits that no Hadal document holds, so that closing it loses them.
    /// `false` where its app has no documents of its own to save.
    pub fn unsaved(&self, doc: DocId) -> bool {
        self.document_type(doc).is_some() && self.ctx.docs.get(doc).is_some_and(|d| d.saved != Some(self.ctx.position(doc)))
    }

    /// The extension the document saves with .
    pub fn document_type(&self, doc: DocId) -> Option<&'static str> {
        self.ctx.app(self.ctx.docs.get(doc)?.app)?.document_type
    }

    /// The command that puts a file into the active document, and the extensions of the files it takes, if its app
    /// has one ([`abyss_hadal_app::App::place`]).
    pub fn place(&self) -> Option<(&'static str, &'static [&'static str])> {
        let app = self.ctx.app(self.active_doc()?.app)?;
        Some((app.place?, app.file_types))
    }

    /// What dropping the file `path` on the window does: it goes into the active document if that takes such files,
    /// or else it opens.
    pub fn drop_file(&self, path: &Path) -> Invocation {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
        let place = self.place().filter(|(_, types)| types.iter().any(|t| t.eq_ignore_ascii_case(ext)));
        Invocation::new(place.map_or("file.open", |(id, _)| id)).arg("path", Value::Text(path.display().to_string()))
    }

    /// The kinds of file the document exports to, the usual one first.
    pub fn exports(&self, doc: DocId) -> &'static [ExportType] {
        self.ctx.docs.get(doc).and_then(|d| self.ctx.app(d.app)).map_or(&[], |a| a.exports)
    }

    /// Unsaved edits an earlier run left when it crashed, oldest first: found at start if edits are
    /// journalled, and again by `doc.recover` and `doc.discard_recovery`.
    pub fn recoveries(&self) -> &[Recovery] {
        &self.ctx.recoveries
    }

    /// The linked apps' ids and the file types each opens, in link order.
    pub fn file_types(&self) -> Vec<(&'static str, &'static [&'static str])> {
        self.ctx.apps.iter().map(|a| (a.id, a.file_types)).collect()
    }

    /// The export queue's store, for a view of it. `None` without a state folder. Read only by
    /// convention: changes go through the `queue.*` commands.
    pub fn queue(&self) -> Option<crate::queue::Queue> {
        self.ctx.queue_dir.as_ref().map(crate::queue::Queue::at)
    }

    pub fn layout(&self) -> &Layout {
        &self.ctx.ui.layout
    }

    /// The asset browser: the open folder, its files and the filter.
    pub fn remora(&self) -> &crate::Browser {
        &self.ctx.ui.remora
    }

    pub fn palette_open(&self) -> bool {
        self.ctx.ui.palette_open
    }

    pub fn settings_open(&self) -> bool {
        self.ctx.ui.settings_open
    }

    /// The device setting, and the devices the engines have listed (`device.list`).
    pub fn device(&self) -> &DeviceSetting {
        &self.ctx.ui.device
    }

    /// Whether the window reads pens itself (`pen.use`).
    pub fn pen_input(&self) -> bool {
        self.ctx.ui.pen.on()
    }

    pub fn quit_requested(&self) -> bool {
        self.ctx.ui.quit_requested
    }

    /// Canvas size in logical pixels.
    pub fn viewport(&self) -> [f64; 2] {
        self.ctx.ui.viewport
    }

    /// Follows the window's canvas size. Not a command: it is host state, not a user action,
    /// and never recorded.
    pub fn set_viewport(&mut self, size: [f64; 2]) {
        self.ctx.ui.viewport = size;
    }

    /// Engine restarts so far, over every port.
    pub fn engine_restarts(&self) -> u32 {
        self.engines().iter().map(|e| e.health.restarts).sum()
    }

    /// The adapter process id behind `port`, once started out of process.
    pub fn engine_pid(&self, port: &str) -> Option<u32> {
        self.engines().iter().find(|e| e.port == port).and_then(|e| e.health.pid)
    }

    /// Every engine's condition, by port name. Each is as the engine reported it after its
    /// last request, so an adapter that dies while idle shows on the next request.
    pub fn engines(&self) -> Vec<EngineStatus> {
        self.ctx.engine_statuses()
    }

    /// What serves each port, by port name: adapter and engine with versions. Starts every engine
    /// that is not running, and blocks until each has answered.
    pub fn engine_versions(&self) -> Vec<(&'static str, Result<String, String>)> {
        self.ctx.engines.iter().map(|(port, e)| (*port, e.version(self.ctx.ui.device.choice()))).collect()
    }

    /// Has every engine get ready before a document needs it ([`EngineRequest::WarmUp`](abyss_hadal_app::EngineRequest)).
    /// Returns at once; work that needs an engine waits until it is done.
    pub fn warm_up(&mut self) {
        let device = (self.ctx.ui.device.generation(), self.ctx.ui.device.choice());
        self.ctx.engines.values_mut().for_each(|e| e.warm_up(device));
    }

    /// The linked apps' ids and the ports each uses, in link order.
    pub fn app_ports(&self) -> Vec<(&'static str, &[&'static str])> {
        self.ctx.apps.iter().map(|a| (a.id, a.ports.as_slice())).collect()
    }

    /// The active document's history: applied edits oldest first, then undone ones in redo order.
    pub fn history(&self) -> (Vec<&HistoryEntry>, Vec<&HistoryEntry>) {
        match self.ctx.docs.active_id().and_then(|id| self.ctx.histories.get(&id)) {
            Some(h) => (h.done().collect(), h.undone().collect()),
            None => (vec![], vec![]),
        }
    }
}

/// One engine, for `app.engine_status` and the status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineStatus {
    pub port: &'static str,
    /// A request is with the engine now.
    pub busy: bool,
    /// Its last sync was refused (ADR-016): its documents are ahead of it.
    pub out_of_sync: bool,
    /// It follows the device setting (ADR-049).
    pub has_devices: bool,
    pub health: EngineHealth,
}

impl std::fmt::Display for EngineStatus {
    /// One line: `stub: up, pid 4242, 1 restart, stub adapter 0.1.0; last loss: ...`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let h = &self.health;
        write!(f, "{}: ", self.port)?;
        match h.state {
            EngineState::NotStarted => write!(f, "not started")?,
            EngineState::Up => write!(f, "up")?,
            EngineState::Down => write!(f, "down")?,
        }
        if self.busy {
            write!(f, ", busy")?;
        }
        if self.out_of_sync {
            write!(f, ", out of sync")?;
        }
        if let Some(pid) = h.pid {
            write!(f, ", pid {pid}")?;
        }
        if h.restarts > 0 {
            write!(f, ", {} restart{}", h.restarts, if h.restarts == 1 { "" } else { "s" })?;
        }
        if let Some(v) = &h.version {
            write!(f, ", {v}")?;
        }
        if let Some(d) = &h.device {
            write!(f, ", on {}", on_device(d))?;
        }
        if let Some(why) = &h.last_loss {
            write!(f, "; last loss: {why}")?;
        }
        Ok(())
    }
}

/// `CPU (cpu:0)`, and why it is not the chosen device if it is not.
pub(crate) fn on_device(d: &DeviceStatus) -> String {
    let why = d.fell_back.as_ref().map(|why| format!(" because {why}")).unwrap_or_default();
    format!("{} ({}){why}", d.device.name, d.device.id)
}

#[cfg(test)]
mod tests;
