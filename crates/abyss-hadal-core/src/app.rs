// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app seam (ADR-003). An app reaches the shell only through [`App`]: it names itself,
//! registers its commands under its own id prefix, names the file types it opens and makes their
//! document state, and supplies an engine for each port it uses.

use crate::context::Context;
use crate::docs::{DocId, DocState, Document, Documents};
use command_registry::{Args, CommandSpec, Effect, Kind, Registry};
use gpu_canvas::Pyramid;
use std::path::Path;
use std::sync::Arc;

/// Command id groups the shell owns. No app may use one of these as its id.
pub const SHELL_GROUPS: &[&str] = &["app", "doc", "file", "history", "layout", "palette", "recipe", "view"];

/// The owner of documents the shell opens itself (PNG files, test images). Not an app id.
pub const SHELL_DOCS: &str = "shell";

/// One app linked into the suite. See ADR-003.
pub trait App: Send {
    /// Stable id: lowercase ASCII letters, digits and `_`. Every command the app registers is
    /// `<id>.<verb>`. Never rename it: workflow files and recipes name its commands.
    fn id(&self) -> &'static str;

    /// Registers the app's commands. Called once, when the shell starts.
    fn commands(&self, r: &mut AppCommands<'_>);

    /// File extensions the app opens, lowercase, without the dot.
    fn file_types(&self) -> &'static [&'static str];

    /// The state of a document freshly opened from `source`.
    fn new_doc(&self, source: &Path) -> Box<dyn DocState>;

    /// One engine per port the app uses. Called once, when the shell starts. If two apps name
    /// the same port, the shell keeps the first engine and both apps share it.
    fn engines(&mut self) -> Vec<Box<dyn PortEngine>> {
        vec![]
    }
}

/// An app's view of the command registry: only its own id prefix.
pub struct AppCommands<'r> {
    pub(crate) app: &'static str,
    pub(crate) registry: &'r mut Registry<Context>,
}

impl AppCommands<'_> {
    /// Registers one command. Panics if the id is outside the app's prefix, if an edit is not
    /// marked `needs_document` (every edit acts on a document), or on a duplicate id or
    /// shortcut: all are bugs in the app's code, caught the first time the suite starts.
    pub fn register(
        &mut self,
        spec: CommandSpec,
        handler: impl Fn(&mut Context, &Args) -> Result<Effect<Context>, String> + Send + Sync + 'static,
    ) {
        let ok = spec.id.strip_prefix(self.app).and_then(|r| r.strip_prefix('.')).is_some_and(|verb| !verb.is_empty());
        assert!(ok, "app `{}` registered `{}`: app commands must be `{}.<verb>`", self.app, spec.id, self.app);
        assert!(spec.kind != Kind::Edit || spec.needs_document, "`{}` is an edit but not marked needs_document", spec.id);
        self.registry.register(spec, handler);
    }
}

/// The host half of one port: keeps an engine in step with the documents' desired state
/// (`design-engine-ports.md` 2.1, 2.2) and exports through it. The shell calls [`sync`] after
/// every command, so undo, redo and recipes need no engine code of their own.
///
/// [`sync`]: PortEngine::sync
pub trait PortEngine: Send {
    /// The port's name, as its descriptor gives it. The shell keys engines by it.
    fn port(&self) -> &'static str;

    /// Brings the engine to the documents' desired state: open new documents, apply changed
    /// state, close removed ones, and hand back pixels.
    fn sync(&mut self, docs: &mut EngineDocs<'_>) -> Result<(), String>;

    /// Writes document `doc` to `path`. The shell syncs first. Returns the bytes written, or an
    /// error naming why this engine cannot export it.
    fn export(&mut self, doc: DocId, path: &Path) -> Result<u64, String>;

    /// Engine restarts so far.
    fn restarts(&self) -> u32 {
        0
    }

    /// The adapter's process id, once started out of process.
    fn pid(&self) -> Option<u32> {
        None
    }
}

/// What an engine may do to the documents during [`PortEngine::sync`]: read them, give them
/// pixels, and refuse one it cannot open.
pub struct EngineDocs<'a> {
    pub(crate) docs: &'a mut Documents,
}

impl EngineDocs<'_> {
    pub fn iter(&self) -> std::slice::Iter<'_, Document> {
        self.docs.iter()
    }

    pub fn get(&self, id: DocId) -> Option<&Document> {
        self.docs.get(id)
    }

    /// Replaces `id`'s pixels.
    pub fn set_pixels(&mut self, id: DocId, pyramid: Pyramid) {
        self.docs.set_image(id, Arc::new(pyramid));
    }

    /// Closes a document the engine could not open, so it never shows as open.
    pub fn refuse(&mut self, id: DocId) {
        self.docs.remove(id);
    }
}

/// Checks an app id; the reason if it is unusable.
pub(crate) fn check_app_id(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return Err(format!("app id `{id}` must be lowercase ASCII letters, digits and `_`"));
    }
    if SHELL_GROUPS.contains(&id) || id == SHELL_DOCS {
        return Err(format!("app id `{id}` is reserved by the shell"));
    }
    Ok(())
}
