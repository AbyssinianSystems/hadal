// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one entry point for commands.

use crate::app::{App, AppCommands, check_app_id};
use crate::commands;
use crate::context::{AppEntry, Context};
use crate::docs::{Document, Documents, Load, Loaded};
use crate::recipe;
use crate::ui::{Ui, default_layout};
use command_registry::{CommandError, HistoryEntry, Invocation, Registry};
use dock_layout::Layout;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct Config {
    /// The user's saved layout: loaded at start if present, written by `layout.save`.
    pub layout_path: Option<PathBuf>,
}

/// The shell: the command registry, the apps, the documents, the UI state, history and engines.
/// Everything changes through [`Shell::run`]; the rest of the API reads, apart from
/// [`Shell::set_viewport`], which follows the window.
pub struct Shell {
    ctx: Context,
}

impl Shell {
    /// Builds the shell with `apps` linked in. A saved layout that fails to load is reported and
    /// replaced by the default.
    ///
    /// Panics on an app bug: a malformed or duplicate app id, a command outside the app's prefix,
    /// a duplicate command id or shortcut, or two apps claiming one file type.
    pub fn new(config: Config, apps: Vec<Box<dyn App>>) -> (Shell, Option<String>) {
        let mut registry = Registry::default();
        commands::register(&mut registry);
        let mut entries: Vec<AppEntry> = vec![];
        let mut engines = BTreeMap::new();
        for mut app in apps {
            let id = app.id();
            check_app_id(id).unwrap_or_else(|e| panic!("{e}"));
            assert!(entries.iter().all(|a| a.id != id), "app `{id}` linked twice");
            let file_types = app.file_types();
            for t in file_types {
                if let Some(other) = entries.iter().find(|a| a.file_types.contains(t)) {
                    panic!("apps `{}` and `{id}` both open .{t} files", other.id);
                }
            }
            app.commands(&mut AppCommands { app: id, registry: &mut registry });
            let mut ports = vec![];
            for e in app.engines() {
                let port = e.port();
                ports.push(port);
                // One engine per port: the first app to supply one wins, later apps share it.
                engines.entry(port).or_insert(e);
            }
            entries.push(AppEntry { app, id, file_types, ports });
        }
        let (layout, warning) = match &config.layout_path {
            Some(p) if p.exists() => match std::fs::read_to_string(p)
                .map_err(|e| e.to_string())
                .and_then(|s| Layout::parse(&s).map_err(|e| e.to_string()))
            {
                Ok(l) if same_panels(&l, &default_layout()) => (l, None),
                Ok(_) => (default_layout(), Some(format!("{}: panels changed since it was saved; using the default layout", p.display()))),
                Err(e) => (default_layout(), Some(format!("{}: {e}; using the default layout", p.display()))),
            },
            _ => (default_layout(), None),
        };
        let ctx = Context {
            registry: Arc::new(registry),
            apps: entries,
            docs: Documents::default(),
            ui: Ui::new(layout, config.layout_path),
            engines,
            histories: BTreeMap::new(),
            status: None,
            defer_loads: false,
            pending: vec![],
        };
        (Shell { ctx }, warning)
    }

    /// Runs one command. Returns a short line for a status bar or log.
    pub fn run(&mut self, inv: &Invocation) -> Result<String, CommandError> {
        self.ctx.run(inv, None)
    }

    /// Runs one command, but queues slow pixel work (PNG decode, test image level 0) instead of
    /// doing it: the GUI path, so a large file does not freeze the window. The command returns
    /// at once; the document it opens does not exist yet. Run each returned [`Load`] off this
    /// thread, then pass its result to [`Shell::finish_load`].
    ///
    /// The only commands that complete late are the ones that add a document with pixels
    /// (`file.open` on a PNG, `doc.new_test`). [`Shell::run`], command files, recipes and IPC
    /// stay synchronous, so a script's next command always sees the document.
    pub fn run_deferred(&mut self, inv: &Invocation) -> Result<(String, Vec<Load>), CommandError> {
        self.ctx.defer_loads = true;
        let r = self.ctx.run(inv, None);
        self.ctx.defer_loads = false;
        let loads = std::mem::take(&mut self.ctx.pending);
        let msg = r?;
        Ok(match loads.as_slice() {
            [] => (msg, loads),
            [l] => (format!("Loading {}", l.name), loads),
            many => (format!("Loading {} documents", many.len()), loads),
        })
    }

    /// Adds the document a deferred command loaded and makes it active, as the synchronous
    /// command would have. A failed load (an unreadable PNG) reports its error here.
    pub fn finish_load(&mut self, loaded: Result<Loaded, String>) -> Result<String, CommandError> {
        let Loaded { name, source, pyramid } = loaded.map_err(CommandError::Failed)?;
        let id = self.ctx.open_in(crate::SHELL_DOCS, source, name.clone(), Box::new(()));
        self.ctx.docs.set_image(id, pyramid);
        self.ctx.sync_engines().map_err(CommandError::Failed)?;
        Ok(format!("Opened {name}"))
    }

    /// Runs every command in a file, in order, stopping at the first failure. Relative paths in
    /// the file resolve against the file's folder.
    pub fn run_file(&mut self, path: &Path) -> Result<Vec<String>, String> {
        let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.run_text(&src, path.parent()).map_err(|e| e.replace("<input>", &path.display().to_string()))
    }

    /// Runs command-file text (the same HCL grammar), in order, stopping at the first failure.
    /// Relative paths resolve against `base`. Returns one log line per command.
    pub fn run_text(&mut self, src: &str, base: Option<&Path>) -> Result<Vec<String>, String> {
        let file = recipe::parse(src).map_err(|e| format!("<input>:\n{e}"))?;
        let mut log = vec![];
        for (i, inv) in file.commands.iter().enumerate() {
            match self.ctx.run(inv, base) {
                Ok(msg) => log.push(format!("ok   {} v{}: {msg}", inv.id, inv.version)),
                Err(e) => {
                    log.push(format!("FAIL {} v{}: {e}", inv.id, inv.version));
                    return Err(format!("{}\ncommand {} of {} failed", log.join("\n"), i + 1, file.commands.len()));
                }
            }
        }
        Ok(log)
    }

    /// Whether `id` can run now, by its preconditions alone (parameters are not checked). The
    /// GUI disables menu items, palette rows and buttons on this, and refuses shortcuts.
    pub fn ready(&self, id: &str) -> Result<(), CommandError> {
        let spec = self.ctx.registry.spec(id).ok_or_else(|| CommandError::Unknown(id.into()))?;
        spec.ready(self.ctx.docs.active_id().is_some())
    }

    /// The valid values of the list named `source` (`ParamSpec::choices`), for pickers.
    pub fn choices(&self, source: &str) -> Vec<crate::Choice> {
        self.ctx.ui.choices(source)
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

    /// The linked apps' ids and the file types each opens, in link order.
    pub fn file_types(&self) -> Vec<(&'static str, &'static [&'static str])> {
        self.ctx.apps.iter().map(|a| (a.id, a.file_types)).collect()
    }

    pub fn layout(&self) -> &Layout {
        &self.ctx.ui.layout
    }

    pub fn palette_open(&self) -> bool {
        self.ctx.ui.palette_open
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
        self.ctx.engines.values().map(|e| e.restarts()).sum()
    }

    /// The adapter process id behind `port`, once started out of process.
    pub fn engine_pid(&self, port: &str) -> Option<u32> {
        self.ctx.engines.get(port).and_then(|e| e.pid())
    }

    /// The active document's history: applied edits oldest first, then undone ones in redo order.
    pub fn history(&self) -> (Vec<&HistoryEntry>, Vec<&HistoryEntry>) {
        match self.ctx.docs.active_id().and_then(|id| self.ctx.histories.get(&id)) {
            Some(h) => (h.done().collect(), h.undone().collect()),
            None => (vec![], vec![]),
        }
    }
}

fn same_panels(a: &Layout, b: &Layout) -> bool {
    let mut x = a.panels();
    let mut y = b.panels();
    x.sort();
    y.sort();
    x == y
}

#[cfg(test)]
mod tests;
