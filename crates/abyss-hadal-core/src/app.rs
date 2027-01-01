// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The core's side of the app seam (ADR-062). An app is a [`Link`]: the core sends it messages, and knows
//! its documents' states only by their revisions.

use crate::context::{Context, no_doc};
use crate::jobs::Job;
use crate::journal::Folder;
use abyss_hadal_app::{DocId, EngineHealth, ExportType, Link, Manifest, ManifestCommand, Revision, Selects};
use command_registry::{Args, CommandError, CommandSet, Effect, Kind, Registry, Undo};
use gpu_canvas::Pyramid;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;

/// Command id groups the shell owns. No app may use one of these as its id.
pub const SHELL_GROUPS: &[&str] = &[
    "app", "brush", "device", "doc", "file", "font", "history", "layout", "palette", "pen", "queue", "recipe", "remora", "settings",
    "tool", "view",
];

/// The command set that holds every shell command (ADR-007). Not an app id.
pub const SHELL_SET: &str = "hadal";

/// The version of [`SHELL_SET`]. A bump is a planned change: ADR-007, "Bumping a version", says what
/// is one and what its pull request must hold. `docs/commands/hadal.md` lists them.
pub const SHELL_SET_VERSION: u32 = 10;

/// The owner of documents the shell opens itself (image files, test images). Not an app id.
pub const SHELL_DOCS: &str = "shell";

/// An image file as the viewport shows it. Cheap to clone: pixels are shared.
#[derive(Clone)]
pub struct OpenedImage {
    pub pyramid: Arc<Pyramid>,
    /// What the user should know about how it is shown: a full sentence for the status line.
    pub notice: Option<String>,
}

impl From<Pyramid> for OpenedImage {
    fn from(pyramid: Pyramid) -> OpenedImage {
        OpenedImage { pyramid: pyramid.into(), notice: None }
    }
}

/// Opens image files for the shell: `file.open` uses it for files no app claims (ADR-009). The
/// image codec port's host side implements it (`abyss-hadal-port-image-host`); the core knows no
/// port.
pub trait ImageOpener: std::fmt::Debug + Send + Sync {
    /// The port behind it, for the engine status line.
    fn port(&self) -> &'static str;

    /// Extensions it opens, lowercase, without the dot.
    fn file_types(&self) -> &'static [&'static str];

    /// Decodes a file to viewport pixels. Runs on a load's own thread, so it may block.
    fn open(&self, path: &Path) -> Result<OpenedImage, String>;

    /// An open is running now. Must not block.
    fn busy(&self) -> bool;

    /// The engine's condition after its last open. Must not block.
    fn health(&self) -> EngineHealth;
}

/// An app as the shell keeps it. Dropping it ends the app.
pub(crate) struct AppEntry {
    pub(crate) link: Arc<dyn Link>,
    pub(crate) id: &'static str,
    pub(crate) title: Option<&'static str>,
    pub(crate) file_types: &'static [&'static str],
    pub(crate) document_type: Option<&'static str>,
    pub(crate) exports: &'static [ExportType],
    pub(crate) paints: bool,
    pub(crate) crop: Option<&'static str>,
    pub(crate) place: Option<&'static str>,
    pub(crate) selects: Option<Selects>,
    /// The ports the app has engines for, in its order.
    pub(crate) ports: Vec<&'static str>,
}

impl AppEntry {
    pub(crate) fn new(link: Arc<dyn Link>, m: &Manifest) -> AppEntry {
        AppEntry {
            link,
            id: m.id,
            title: m.title,
            file_types: m.file_types,
            document_type: m.document_type,
            exports: m.exports,
            paints: m.paints,
            crop: m.crop,
            place: m.place,
            selects: m.selects,
            ports: m.engines.iter().map(|e| e.port).collect(),
        }
    }
}

impl Drop for AppEntry {
    fn drop(&mut self) {
        // Something else may still have the link, such as a job that runs.
        self.link.stop();
    }
}

/// Whether an app can join those in `apps`, whose commands and Hadal's are in `registry`, or what is in its way.
/// What only concerns the app itself is checked where its manifest comes from.
pub(crate) fn fits(app: &Manifest, apps: &[AppEntry], registry: &Registry<Context>) -> Result<(), String> {
    let id = app.id;
    check_app_id(id)?;
    if apps.iter().any(|a| a.id == id) {
        return Err(format!("app `{id}` linked twice"));
    }
    for t in app.file_types {
        if let Some(other) = apps.iter().find(|a| a.file_types.contains(t)) {
            return Err(format!("apps `{}` and `{id}` both open .{t} files", other.id));
        }
    }
    if let Some(t) = app.document_type
        && (app.file_types.contains(&t) || apps.iter().any(|a| a.file_types.contains(&t) || a.document_type == Some(t)))
    {
        return Err(format!("app `{id}` saves .{t} documents, which something else already opens"));
    }
    if let Some(t) = apps.iter().filter_map(|a| a.document_type).find(|t| app.file_types.contains(t)) {
        return Err(format!("app `{id}` opens another app's documents (.{t})"));
    }
    for (i, e) in app.engines.iter().enumerate() {
        if apps.iter().any(|a| a.ports.contains(&e.port)) || app.engines[..i].iter().any(|o| o.port == e.port) {
            return Err(format!("app `{id}` and another both have an engine for port `{}`", e.port));
        }
    }
    for c in &app.commands {
        for s in c.spec.shortcut.iter().chain(&c.spec.also) {
            if let Some(other) = registry.by_shortcut(s) {
                return Err(format!("shortcut {s} of `{}` is already used by `{}`", c.spec.id, other.id));
            }
        }
    }
    Ok(())
}

/// Registers an app's commands, which run by message. Panics on a duplicate id or shortcut.
pub(crate) fn register(set: &mut CommandSet<'_, Context>, link: &Arc<dyn Link>, manifest: Manifest) {
    let app = manifest.id;
    set.oldest(manifest.oldest);
    for ManifestCommand { spec, creates } in manifest.commands {
        let (id, title, kind) = (spec.id, spec.title, spec.kind);
        if let Some(ext) = creates {
            assert!(manifest.file_types.contains(&ext), "`{id}` makes .{ext} files, which app `{app}` does not open");
            set.register(spec, move |ctx, a| create(ctx, app, id, ext, a));
            continue;
        }
        let check = {
            let link = link.clone();
            move |ctx: &Context| {
                // With no document open, `CommandSpec::ready` has the answer.
                let Some(doc) = ctx.docs.active() else { return Ok(()) };
                ctx.owned_by(app, title)?;
                link.check(doc.id, id).map_err(CommandError::Failed)
            }
        };
        let link = link.clone();
        set.register_when(spec, check, move |ctx, a| {
            let doc = ctx.docs.active_mut().ok_or_else(no_doc)?;
            let before = doc.state.revision;
            doc.state = link.run(doc.id, id, a)?;
            Ok(if kind == Kind::Edit { Effect::Undoable(back_to(doc.id, before)) } else { Effect::Done })
        });
    }
    for (from, id) in manifest.upgrades {
        let link = link.clone();
        set.upgrade(from, id, move |command| link.upgrade(from, command));
    }
}

/// Undoes an edit of an app's document: its app puts back the state from before.
pub(crate) fn back_to(doc: DocId, before: Revision) -> Undo<Context> {
    Box::new(move |ctx| {
        let Some(link) = ctx.docs.get(doc).and_then(|d| ctx.app(d.app)).map(|a| a.link.clone()) else { return };
        match link.restore(doc, before) {
            Ok(state) => ctx.docs.get_mut(doc).expect("found above").state = state,
            Err(e) => tracing::error!(doc = doc.0, "bug: an edit could not be undone: {e}"),
        }
    })
}

/// Runs an app's command that makes a new document. Hadal keeps the file it starts from while the document
/// is open, so saving, recipes and crash recovery work as for any other.
fn create(ctx: &mut Context, app: &'static str, id: &str, ext: &str, args: &Args) -> Result<Effect<Context>, String> {
    let link = ctx.app(app).expect("it registered the command").link.clone();
    let folder = Folder::create(ctx.documents_dir.as_deref().ok_or(crate::saving::NO_FOLDER)?)?;
    let source = folder.source(ext);
    let (done, made) = mpsc::channel();
    let name = link.create(id, args, source.clone(), done)?;
    ctx.jobs.push(Job::create(app, name, source, folder, made));
    Ok(Effect::Done)
}

/// Checks an app id; the reason if it is unusable.
pub(crate) fn check_app_id(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return Err(format!("app id `{id}` must be lowercase ASCII letters, digits and `_`"));
    }
    if SHELL_GROUPS.contains(&id) || id == SHELL_DOCS || id == SHELL_SET {
        return Err(format!("app id `{id}` is reserved by the shell"));
    }
    Ok(())
}
