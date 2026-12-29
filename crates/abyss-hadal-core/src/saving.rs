// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Saving documents with their history, and getting unsaved edits back after a crash (ADR-045,
//! ADR-056). The files themselves are in `saved.rs` and `journal.rs`.

use crate::context::{Context, no_doc};
use crate::docs::{DocId, name_of};
use crate::jobs::Job;
use crate::journal::{self, Folder, Journal, Start};
use crate::recipe::{CommandFile, encode_recipe};
use crate::saved::{self, FILES, Opened, Save};
use crate::ui::RECOVERIES;
use brush_model::commands::rename_images;
use command_registry::{
    CommandError, CommandSet, CommandSpec, Effect, History, HistoryEntry, Invocation, Kind, ParamKind, ParamSpec, Value,
};
use std::collections::BTreeSet;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type Done = Result<Effect<Context>, String>;

fn can_save(ctx: &Context) -> Result<(), CommandError> {
    let doc = ctx.active_doc().ok_or(CommandError::Nothing("save"))?;
    match ctx.app(doc.app).and_then(|a| a.document_type) {
        Some(_) => Ok(()),
        None => Err(CommandError::Failed(format!("`{}` has no edits to save: no app edits it", doc.name))),
    }
}

fn can_recover(ctx: &Context) -> Result<(), CommandError> {
    if ctx.recoveries.is_empty() { Err(CommandError::Nothing("recover")) } else { Ok(()) }
}

pub(crate) fn register(r: &mut CommandSet<'_, Context>) {
    r.register_when(
        CommandSpec::new("file.save", "Save", Kind::App)
            .needs_document()
            .menu("File")
            .shortcut("Mod+S")
            .help("Writes the active document, with its undo history, to the Hadal document it came from or was last saved to"),
        can_save,
        |ctx, _| {
            let doc = ctx.active_doc().ok_or_else(no_doc)?;
            let file = doc.file.clone().ok_or_else(|| format!("`{}` is not a Hadal document yet: use file.save_as", doc.name))?;
            save(ctx, file)
        },
    );
    r.register_when(
        CommandSpec::new("file.save_as", "Save as", Kind::App)
            .needs_document()
            .menu("File")
            .shortcut("Mod+Shift+S")
            .param(ParamSpec::required("path", ParamKind::Path, "Hadal document to write"))
            .help("Writes the active document, with its undo history, to a Hadal document and goes on as that one. The file it came from stays as it is"),
        can_save,
        |ctx, a| {
            let doc = ctx.active_doc().ok_or_else(no_doc)?;
            let ext = ctx.app(doc.app).and_then(|a| a.document_type).ok_or("this document cannot be saved")?;
            let mut path = std::path::absolute(a.text("path")).map_err(|e| format!("{}: {e}", a.text("path")))?;
            match path.extension() {
                None => drop(path.set_extension(ext)),
                Some(e) if e.eq_ignore_ascii_case(ext) => {}
                Some(_) => return Err(format!("{}: a saved `{}` document ends in .{ext}; file.export writes other files", path.display(), doc.app)),
            }
            save(ctx, path)
        },
    );
    let which = |help| ParamSpec::optional("id", ParamKind::Text, Value::Text(String::new()), help).choices(RECOVERIES);
    r.register_when(
        CommandSpec::new("doc.recover", "Recover unsaved edits", Kind::App)
            .menu("File")
            .param(which("Which; empty: all"))
            .help("Opens the documents that had unsaved edits when Hadal last crashed, with those edits and their undo history"),
        can_recover,
        |ctx, a| {
            for_each_recovery(ctx, a.text("id"), "Recovered", |ctx, root, id| {
                let (folder, start) = journal::take(root, id)?;
                ctx.recover(folder, start)
            })
        },
    );
    r.register_when(
        CommandSpec::new("doc.discard_recovery", "Discard unsaved edits from a crash", Kind::App)
            .param(which("Which; empty: all"))
            .help("Deletes the unsaved edits that doc.recover would bring back"),
        can_recover,
        |ctx, a| for_each_recovery(ctx, a.text("id"), "Discarded", |_, root, id| journal::discard(root, id)),
    );
}

/// Runs `f` for the recovery called `id`, or for every one if it is empty. One that fails does not
/// stop the rest.
fn for_each_recovery(ctx: &mut Context, id: &str, did: &str, f: impl Fn(&mut Context, &Path, &str) -> Result<(), String>) -> Done {
    let root = ctx.documents_dir.clone().ok_or(NO_FOLDER)?;
    let (mut names, mut problems) = (vec![], vec![]);
    let wanted: Vec<_> = ctx.recoveries.iter().filter(|r| id.is_empty() || r.id == id).cloned().collect();
    if wanted.is_empty() {
        return Err(format!("no edits to recover called `{id}`"));
    }
    for r in wanted {
        match f(ctx, &root, &r.id) {
            Ok(()) => names.push(r.name),
            Err(e) => problems.push(format!("{}: {e}", r.name)),
        }
    }
    ctx.recoveries = journal::recoveries(&root);
    if !names.is_empty() {
        problems.insert(0, format!("{did} {}", names.join(", ")));
    }
    let line = problems.join("; ");
    if names.is_empty() {
        return Err(line);
    }
    ctx.say(line);
    Ok(Effect::Done)
}

pub(crate) const NO_FOLDER: &str = "no state folder to keep open documents in";

/// Queues the save of the active document to `path`. The document counts as saved when it finishes.
fn save(ctx: &mut Context, path: PathBuf) -> Done {
    let doc = ctx.active_doc().ok_or_else(no_doc)?;
    let (id, app) = (doc.id, doc.app);
    if ctx.saving.get(&id).is_some_and(|s| s.strong_count() > 0) {
        return Err(format!("still saving `{}`", doc.name));
    }
    let folder = match &doc.folder {
        Some(f) => f.clone(),
        None => Folder::create(ctx.documents_dir.as_deref().ok_or(NO_FOLDER)?)?,
    };
    // Once it has a file, its source is already ours.
    let copy = match doc.file {
        Some(_) => doc.source.clone(),
        None => folder.source(doc.source.extension().and_then(|e| e.to_str()).unwrap_or_default()),
    };
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (done, undone) = ctx.edits_of(id);
    let mut files = BTreeSet::new();
    let mut text = |edits: Vec<Invocation>| {
        let mut own = |p: &str| {
            // Only a stroke from before images were captured names any other.
            let path = folder.capture(Path::new(p))?;
            let name = folder.captured_name(&path).ok_or_else(|| format!("{p}: not a file of this document"))?.to_string();
            let own = format!("{FILES}{name}");
            files.insert(name);
            Ok::<_, String>(own)
        };
        let mut edits: Vec<_> = edits.iter().map(|e| ctx.portable_params(e, dir)).collect();
        edits.iter_mut().try_for_each(|e| rename_images(e, &mut own))?;
        Ok::<_, String>(encode_recipe(&ctx.registry.pins_for(&edits), copy.file_name().map(Path::new), &edits))
    };
    let (done, undone) = (text(done)?, text(undone)?);
    // An engine works through its requests in order, so its answer has every edit that was sent to it.
    let ports = ctx.app(app).map(|a| a.ports.clone()).unwrap_or_default();
    let keeping = ports.into_iter().filter_map(|p| Some((p, ctx.engines.get(p)?.keep(id)))).collect();
    let (source, stamp, position) = (doc.source.clone(), doc.stamp, ctx.position(id));
    if let Some(d) = ctx.docs.get_mut(id) {
        // A file that an edit names while the save runs goes in the same folder.
        d.folder = Some(folder.clone());
    }
    let save = Save { doc: id, app, done, undone, files, keeping: Mutex::new(keeping), position, source, stamp, copy, folder, path };
    ctx.say(format!("Saving {}", save.path.display()));
    let save = Arc::new(save);
    ctx.saving.insert(id, Arc::downgrade(&save));
    ctx.jobs.push(Job::save(save));
    Ok(Effect::Done)
}

/// Queues the opening of the Hadal document at `path`.
pub(crate) fn open(ctx: &mut Context, path: PathBuf) -> Done {
    let folder = Folder::create(ctx.documents_dir.as_deref().ok_or(NO_FOLDER)?)?;
    ctx.jobs.push(Job::open(path, folder));
    Ok(Effect::Done)
}

impl Context {
    /// Where the document's history is ([`History::position`]).
    pub(crate) fn position(&self, doc: DocId) -> u64 {
        self.histories.get(&doc).map_or(0, History::position)
    }

    /// The document's applied edits, oldest first, and its undone ones, in redo order.
    fn edits_of(&self, doc: DocId) -> (Vec<Invocation>, Vec<Invocation>) {
        let list = |e: &HistoryEntry| e.invocation.clone();
        self.histories.get(&doc).map(|h| (h.done().map(list).collect(), h.undone().map(list).collect())).unwrap_or_default()
    }

    /// The commands of `file` at this build's versions, if every one is a valid edit.
    pub(crate) fn edits(&self, file: &CommandFile) -> Result<Vec<Invocation>, String> {
        let commands = file.current(&self.registry)?;
        for c in &commands {
            let (spec, _) = self.registry.validate(c).map_err(|e| e.to_string())?;
            if spec.kind != Kind::Edit {
                return Err(format!("`{}` is not an edit; recipes hold edits only", c.id));
            }
        }
        Ok(commands)
    }

    /// Opens `source` as a document of `app` with a history already in it.
    fn open_with_history(
        &mut self,
        app: &str,
        source: PathBuf,
        name: String,
        done: &[Invocation],
        undone: &[Invocation],
    ) -> Result<DocId, String> {
        let entry = self.app(app).ok_or_else(|| format!("this build has no app `{app}`"))?;
        let known =
            source.extension().and_then(|e| e.to_str()).is_some_and(|e| entry.file_types.contains(&e.to_ascii_lowercase().as_str()));
        if !known {
            return Err(format!("app `{app}` does not open {}", source.display()));
        }
        let (app, state) = (entry.id, entry.app.new_doc(&source));
        let was_active = self.docs.active_id();
        // Edits act on the active document, which this now is.
        let id = self.open_in(app, source, name, state);
        let registry = Arc::clone(&self.registry);
        match History::restore(&registry, self, done, undone) {
            Ok(h) => {
                self.histories.insert(id, h);
                Ok(id)
            }
            Err(e) => {
                self.docs.remove(id);
                self.docs.set_active(was_active);
                Err(format!("its history does not run: {e}"))
            }
        }
    }

    /// A Hadal document has been read.
    pub(crate) fn opened(&mut self, path: PathBuf, result: Result<Arc<Opened>, String>) -> Result<String, String> {
        let open = |ctx: &mut Context| {
            let o = result?;
            // Also not one elsewhere on this computer: saving would put it in the document.
            let own = |p: &str| match p.strip_prefix(FILES).filter(|name| o.files.contains(*name)) {
                Some(name) => Ok(o.folder.file(name).display().to_string()),
                None => Err(format!("its history names the image `{p}`, which it does not hold")),
            };
            // Other paths in the history are relative to the document (ADR-008). Its images are absolute by then.
            let edits = |file| {
                let mut edits = ctx.edits(file)?;
                edits.iter_mut().try_for_each(|e| rename_images(e, own))?;
                Ok::<_, String>(edits.iter().map(|e| ctx.resolve_paths(e, path.parent())).collect::<Vec<_>>())
            };
            let (done, undone) = (edits(&o.done)?, edits(&o.undone)?);
            let id = ctx.open_with_history(&o.app, o.source.clone(), name_of(&path), &done, &undone)?;
            ctx.keep_as(id, path.clone(), o.folder.clone(), Some(ctx.position(id)));
            Ok(format!("Opened {}", name_of(&path)))
        };
        open(self).map_err(|e: String| format!("{}: {e}", path.display()))
    }

    /// Makes the document the one at `file`, with its source in `folder`.
    fn keep_as(&mut self, id: DocId, file: PathBuf, folder: Arc<Folder>, saved: Option<u64>) {
        if let Some(d) = self.docs.get_mut(id) {
            d.name = name_of(&file);
            (d.file, d.folder, d.saved, d.stamp) = (Some(file), Some(folder), saved, None);
        }
    }

    /// A save has finished.
    pub(crate) fn saved(&mut self, save: &Save, result: Result<(), String>) -> Result<String, String> {
        self.saving.remove(&save.doc);
        result?;
        let done = format!("Saved {}", save.path.display());
        let Some(d) = self.docs.get_mut(save.doc) else { return Ok(done) };
        d.source = save.copy.clone();
        self.keep_as(save.doc, save.path.clone(), save.folder.clone(), Some(save.position));
        if self.position(save.doc) != save.position && self.syncer.is_some() {
            // Edited while the save ran: the journal goes on from the new file.
            if let Err(e) = self.begin_journal(save.doc) {
                return Ok(format!("{done}. The edits since would not survive a crash: {e}"));
            }
        } else {
            self.journals.remove(&save.doc);
            // Also one this run recovered but does not journal itself.
            save.folder.clear();
        }
        Ok(done)
    }

    /// Writes what the current command changed to the crash journals.
    pub(crate) fn record(&mut self) -> Result<(), String> {
        let Some(syncer) = self.syncer.clone().filter(|_| !self.ui.quit_requested) else { return Ok(()) };
        let changed: Vec<_> = self.histories.iter().filter(|(_, h)| h.changed()).map(|(id, h)| (*id, h.changes())).collect();
        for (id, changes) in changed {
            if !self.journals.get_mut(&id).is_some_and(|j| j.append(&changes, &syncer)) {
                self.begin_journal(id)?;
            }
        }
        Ok(())
    }

    /// Begins the document's journal at its history as it is now, in place of any it has.
    pub(crate) fn begin_journal(&mut self, id: DocId) -> Result<(), String> {
        let (Some(syncer), Some(doc)) = (&self.syncer, self.docs.get(id)) else { return Ok(()) };
        let folder = match &doc.folder {
            Some(f) => f.clone(),
            None => Folder::create(self.documents_dir.as_deref().ok_or(NO_FOLDER)?)?,
        };
        let (done, undone) = self.edits_of(id);
        let start = Start {
            journal: Start::FORMAT,
            app: doc.app.into(),
            name: doc.name.clone(),
            source: doc.source.clone(),
            stamp: doc.stamp,
            file: doc.file.clone(),
            pins: self.registry.sets().map(|s| (s.name.to_string(), s.version)).collect(),
            done,
            undone,
        };
        let journal = Journal::begin(&folder, &start, syncer)?;
        self.journals.insert(id, journal);
        self.docs.get_mut(id).expect("found above").folder = Some(folder);
        Ok(())
    }

    /// Opens the document a journal describes. Its folder, and a new journal in it, become the
    /// document's.
    fn recover(&mut self, folder: Arc<Folder>, start: Start) -> Result<(), String> {
        let now = journal::Stamp::of(&start.source).map_err(|e| format!("{}: {e}", start.source.display()))?;
        if start.stamp.is_some_and(|then| then != now) {
            return Err(format!("{} changed since those edits were made; they are kept", start.source.display()));
        }
        let edits = |commands: Vec<Invocation>| {
            // Only the sets these edits use: another app may be gone from this build.
            let used = self.registry.pins_for(&commands);
            let pins = start.pins.iter().filter(|(set, _)| used.contains_key(*set)).map(|(s, v)| (s.clone(), *v)).collect();
            self.edits(&CommandFile { header: None, pins, commands })
        };
        let capture = |mut e: Invocation| {
            // Older journals name the images themselves. One that is gone stays named, and its stroke says so.
            let copy = |p: &str| Ok::<_, Infallible>(folder.capture(Path::new(p)).map_or_else(|_| p.into(), |to| to.display().to_string()));
            let Ok(()) = rename_images(&mut e, copy);
            e
        };
        let (done, undone) = (edits(start.done)?, edits(start.undone)?);
        let (done, undone): (Vec<_>, Vec<_>) = (done.into_iter().map(capture).collect(), undone.into_iter().map(capture).collect());
        if let Some(file) = &start.file
            && let Err(e) = saved::read_kept(file, &folder)
        {
            tracing::debug!("recovering without what engines kept in {}: {e}", file.display());
        }
        let id = self.open_with_history(&start.app, start.source, start.name, &done, &undone)?;
        let d = self.docs.get_mut(id).expect("just opened");
        // Nothing says which of its edits the file holds, so all of them count as unsaved.
        (d.file, d.folder, d.saved, d.stamp) = (start.file, Some(folder), None, start.stamp);
        self.begin_journal(id)
    }
}
