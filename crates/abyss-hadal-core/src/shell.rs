// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one entry point for commands.

use crate::commands::{self, SHELL_BUILTINS};
use crate::recipe;
use crate::workspace::{DocId, Workspace, default_layout};
use command_registry::{CommandError, History, HistoryEntry, Invocation, Kind, ParamKind, Registry, Value};
use dock_layout::Layout;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Config {
    /// The user's saved layout: loaded at start if present, written by `layout.save`.
    pub layout_path: Option<PathBuf>,
}

pub struct Shell {
    pub registry: Registry<Workspace>,
    pub ws: Workspace,
    histories: BTreeMap<DocId, History<Workspace>>,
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
        (Shell { registry, ws, histories: BTreeMap::new() }, warning)
    }

    /// Runs one command. Returns a short line for a status bar or log.
    pub fn run(&mut self, inv: &Invocation) -> Result<String, CommandError> {
        self.run_from(inv, None)
    }

    /// Runs `inv`, resolving relative path parameters against `base` (a command file's folder).
    fn run_from(&mut self, inv: &Invocation, base: Option<&Path>) -> Result<String, CommandError> {
        let inv = &self.resolve_paths(inv, base);
        let (spec, args) = self.registry.validate(inv)?;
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
        let file = read_command_file(path).map_err(|e| e.to_string())?;
        let dir = path.parent().map(Path::to_path_buf);
        let mut log = vec![];
        for (i, inv) in file.commands.iter().enumerate() {
            match self.run_from(inv, dir.as_deref()) {
                Ok(msg) => log.push(format!("ok   {} v{}: {msg}", inv.id, inv.version)),
                Err(e) => {
                    log.push(format!("FAIL {} v{}: {e}", inv.id, inv.version));
                    return Err(format!("{}\ncommand {} of {} failed", log.join("\n"), i + 1, file.commands.len()));
                }
            }
        }
        Ok(log)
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
