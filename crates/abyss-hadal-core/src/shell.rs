// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one entry point for commands.

use crate::commands::{self, SHELL_BUILTINS};
use crate::engine::{Engine, EngineLaunch};
use crate::recipe;
use crate::workspace::{DocId, Image, Load, Loaded, Workspace, default_layout};
use command_registry::{CommandError, History, HistoryEntry, Invocation, Kind, ParamKind, Registry, Value};
use dock_layout::Layout;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Config {
    /// The user's saved layout: loaded at start if present, written by `layout.save`.
    pub layout_path: Option<PathBuf>,
    /// How to start the stub engine for `.hstb` documents.
    pub engine: EngineLaunch,
}

pub struct Shell {
    pub registry: Registry<Workspace>,
    pub ws: Workspace,
    histories: BTreeMap<DocId, History<Workspace>>,
    engine: Engine,
}

impl Shell {
    /// Builds the shell. A saved layout that fails to load is reported and replaced by the default.
    pub fn new(config: Config) -> (Shell, Option<String>) {
        let mut registry = Registry::default();
        commands::register(&mut registry);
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
        let ws = Workspace::new(layout, config.layout_path);
        (Shell { registry, ws, histories: BTreeMap::new(), engine: Engine::new(config.engine) }, warning)
    }

    /// Runs one command. Returns a short line for a status bar or log.
    pub fn run(&mut self, inv: &Invocation) -> Result<String, CommandError> {
        self.run_from(inv, None)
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
        self.ws.defer_loads = true;
        let r = self.run_from(inv, None);
        self.ws.defer_loads = false;
        let loads = std::mem::take(&mut self.ws.pending);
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
        let id = self.ws.add_named(source, name.clone());
        let image = Image::from_arc(self.ws.next_image_id(), pyramid);
        self.ws.doc_mut(id).expect("just added").image = Some(image);
        self.engine.sync(&mut self.ws).map_err(CommandError::Failed)?;
        Ok(format!("Opened {name}"))
    }

    /// Runs `inv`, then brings the engine to the new desired state (opens, edits, undo, redo,
    /// closes all land there). Relative path parameters resolve against `base` (a command
    /// file's folder).
    fn run_from(&mut self, inv: &Invocation, base: Option<&Path>) -> Result<String, CommandError> {
        let msg = self.run_command(inv, base)?;
        self.engine.sync(&mut self.ws).map_err(CommandError::Failed)?;
        // A document the engine refused is gone again; drop its history too.
        let ws = &self.ws;
        self.histories.retain(|id, _| ws.doc(*id).is_some());
        Ok(msg)
    }

    fn run_command(&mut self, inv: &Invocation, base: Option<&Path>) -> Result<String, CommandError> {
        let inv = &self.resolve_paths(inv, base);
        let (spec, args) = self.registry.validate(inv)?;
        // Before any handler, builtin or file write: a refused command changes nothing.
        spec.ready(self.ws.active.is_some())?;
        let (id, kind, title) = (spec.id, spec.kind, spec.title);
        if !SHELL_BUILTINS.contains(&id) {
            let r = match kind {
                Kind::Edit => {
                    let doc = self.ws.active.ok_or_else(|| CommandError::Failed("no open document".into()))?;
                    self.histories.entry(doc).or_default().execute(&self.registry, &mut self.ws, inv).map(|_| ())
                }
                _ => self.registry.execute(&mut self.ws, inv).map(|_| ()),
            };
            r?;
            // Drop history for closed documents.
            let ws = &self.ws;
            self.histories.retain(|id, _| ws.doc(*id).is_some());
            return Ok(title.to_string());
        }
        match id {
            "history.undo" => {
                let doc = self.ws.active.ok_or(CommandError::Nothing("undo"))?;
                let h = self.histories.get_mut(&doc).ok_or(CommandError::Nothing("undo"))?;
                let HistoryEntry { title, .. } = h.undo(&mut self.ws)?;
                Ok(format!("Undo {title}"))
            }
            "history.redo" => {
                let doc = self.ws.active.ok_or(CommandError::Nothing("redo"))?;
                let h = self.histories.get_mut(&doc).ok_or(CommandError::Nothing("redo"))?;
                let HistoryEntry { title, .. } = h.redo(&self.registry, &mut self.ws)?;
                Ok(format!("Redo {title}"))
            }
            "history.export_recipe" => {
                let path = PathBuf::from(args.text("path"));
                let doc = self.ws.active_doc().ok_or_else(|| CommandError::Failed("no open document".into()))?;
                let edits = self.histories.get(&doc.id).map(History::applied).unwrap_or_default();
                let text = recipe::encode_recipe(Some(&doc.source), &edits);
                if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                    std::fs::create_dir_all(dir).map_err(|e| CommandError::Failed(format!("{}: {e}", dir.display())))?;
                }
                std::fs::write(&path, text).map_err(|e| CommandError::Failed(format!("{}: {e}", path.display())))?;
                Ok(format!("Exported {} edits to {}", edits.len(), path.display()))
            }
            "file.export" => {
                let path = PathBuf::from(args.text("path"));
                let doc = self.ws.active.ok_or_else(|| CommandError::Failed("no open document".into()))?;
                let bytes = self.engine.export(&mut self.ws, doc, &path).map_err(CommandError::Failed)?;
                Ok(format!("Exported {} ({bytes} bytes)", path.display()))
            }
            "recipe.apply" => {
                let path = PathBuf::from(args.text("path"));
                let file = read_command_file(&path)?;
                if file.header.is_none() {
                    return Err(CommandError::Failed(format!("{}: not a recipe (no `recipe` block)", path.display())));
                }
                // Check every command before running any, so a bad recipe changes nothing.
                for c in &file.commands {
                    let (spec, _) = self.registry.validate(c).map_err(|e| CommandError::Failed(format!("{}: {e}", path.display())))?;
                    if spec.kind != Kind::Edit {
                        return Err(CommandError::Failed(format!(
                            "{}: `{}` is not an edit; recipes hold edits only",
                            path.display(),
                            c.id
                        )));
                    }
                }
                let dir = path.parent().map(Path::to_path_buf);
                for c in &file.commands {
                    self.run_from(c, dir.as_deref())?;
                }
                Ok(format!("Applied {} edits from {}", file.commands.len(), path.display()))
            }
            other => unreachable!("builtin `{other}` not handled"),
        }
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
            match self.run_from(inv, base) {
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
        let spec = self.registry.spec(id).ok_or_else(|| CommandError::Unknown(id.into()))?;
        spec.ready(self.ws.active.is_some())
    }

    /// Stub engine restarts so far.
    pub fn engine_restarts(&self) -> u32 {
        self.engine.restarts()
    }

    /// The stub adapter's process id, once started out of process.
    pub fn engine_pid(&self) -> Option<u32> {
        self.engine.pid()
    }

    /// The active document's history: applied edits oldest first, then undone ones in redo order.
    pub fn history(&self) -> (Vec<&HistoryEntry>, Vec<&HistoryEntry>) {
        match self.ws.active.and_then(|id| self.histories.get(&id)) {
            Some(h) => (h.done().collect(), h.undone().collect()),
            None => (vec![], vec![]),
        }
    }

    fn resolve_paths(&self, inv: &Invocation, base: Option<&Path>) -> Invocation {
        let (Some(base), Some(spec)) = (base, self.registry.spec(&inv.id)) else { return inv.clone() };
        let mut inv = inv.clone();
        for p in spec.params.iter().filter(|p| p.kind == ParamKind::Path) {
            if let Some(Value::Text(s)) = inv.args.get_mut(p.name)
                && !s.is_empty()
                && Path::new(s.as_str()).is_relative()
            {
                *s = base.join(&*s).display().to_string();
            }
        }
        inv
    }
}

fn read_command_file(path: &Path) -> Result<recipe::CommandFile, CommandError> {
    let src = std::fs::read_to_string(path).map_err(|e| CommandError::Failed(format!("{}: {e}", path.display())))?;
    recipe::parse(&src).map_err(|e| CommandError::Failed(format!("{}:\n{e}", path.display())))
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
