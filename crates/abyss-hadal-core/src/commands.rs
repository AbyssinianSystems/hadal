// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shell's command set. Ids are the contract with workflow files: never rename one; add a
//! new version instead.

use crate::workspace::{DocId, Workspace, Zoom, default_layout};
use command_registry::{Args, CommandSpec, Effect, Kind, ParamKind, ParamSpec, Registry, Value};
use design_tokens::Rgba;
use dock_layout::Layout;
use std::path::PathBuf;

/// Commands whose work needs the shell (history, files of commands); their registry handler is
/// never called. See `Shell::run`.
pub(crate) const SHELL_BUILTINS: &[&str] = &["history.undo", "history.redo", "history.export_recipe", "recipe.apply"];

fn no_doc() -> String {
    "no open document".into()
}

/// Edit on the active document; the undo closure finds the same document by id later.
fn edit_active(
    ws: &mut Workspace,
    f: impl FnOnce(&mut crate::Document) -> Box<dyn FnOnce(&mut crate::Document) + Send>,
) -> Result<Effect<Workspace>, String> {
    let doc = ws.active_doc_mut().ok_or_else(no_doc)?;
    let id: DocId = doc.id;
    let undo = f(doc);
    Ok(Effect::Undoable(Box::new(move |ws: &mut Workspace| {
        if let Some(d) = ws.doc_mut(id) {
            undo(d)
        }
    })))
}

fn zoom(ws: &mut Workspace, f: impl FnOnce(Zoom) -> Zoom) -> Result<Effect<Workspace>, String> {
    let d = ws.active_doc_mut().ok_or_else(no_doc)?;
    d.zoom = f(d.zoom);
    Ok(Effect::Done)
}

fn step_zoom(z: Zoom, factor: f64) -> Zoom {
    // Fit has no scale until the viewport reports one; step from 100% until then.
    let s = match z {
        Zoom::Fit => 1.0,
        Zoom::Scale(s) => s,
    };
    Zoom::Scale((s * factor).clamp(Zoom::MIN, Zoom::MAX))
}

fn path_arg(a: &Args, name: &str) -> PathBuf {
    PathBuf::from(a.text(name))
}

pub(crate) fn register(r: &mut Registry<Workspace>) {
    use Kind::*;
    let path = |help| ParamSpec::required("path", ParamKind::Path, help);

    // File
    r.register(CommandSpec::new("file.open", 1, "Open file", App).menu("File").shortcut("Mod+O").param(path("File to open")), |ws, a| {
        let p = path_arg(a, "path");
        if !p.is_file() {
            return Err(format!("not a file: {}", p.display()));
        }
        // Absolute, so a recipe names its source the same way from any working folder.
        ws.add(std::path::absolute(&p).map_err(|e| format!("{}: {e}", p.display()))?);
        Ok(Effect::Done)
    });
    r.register(CommandSpec::new("file.close", 1, "Close document", App).menu("File").shortcut("Mod+W"), |ws, _| {
        let id = ws.active.ok_or_else(no_doc)?;
        let i = ws.docs.iter().position(|d| d.id == id).unwrap();
        ws.docs.remove(i);
        ws.active = ws.docs.get(i.min(ws.docs.len().saturating_sub(1))).map(|d| d.id);
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("doc.select", 1, "Switch to document", App).param(ParamSpec::required(
            "index",
            ParamKind::Int { min: Some(0), max: None },
            "Tab index, from 0",
        )),
        |ws, a| {
            let i = a.int("index") as usize;
            let d = ws.docs.get(i).ok_or_else(|| format!("no document tab {i}"))?;
            ws.active = Some(d.id);
            Ok(Effect::Done)
        },
    );
    r.register(CommandSpec::new("app.quit", 1, "Quit", App).menu("File").shortcut("Mod+Q"), |ws, _| {
        ws.quit_requested = true;
        Ok(Effect::Done)
    });

    // Edit: history. Run by the shell.
    r.register(CommandSpec::new("history.undo", 1, "Undo", App).menu("Edit").shortcut("Mod+Z"), |_, _| unreachable_builtin());
    r.register(CommandSpec::new("history.redo", 1, "Redo", App).menu("Edit").shortcut("Mod+Shift+Z"), |_, _| unreachable_builtin());
    r.register(
        CommandSpec::new("history.export_recipe", 1, "Export history as recipe", App)
            .menu("Edit")
            .param(path("Recipe file to write"))
            .help("Writes the active document's applied edits as an HCL recipe"),
        |_, _| unreachable_builtin(),
    );
    r.register(
        CommandSpec::new("recipe.apply", 1, "Apply recipe", App)
            .menu("Edit")
            .param(path("Recipe file to read"))
            .help("Runs a recipe's edits on the active document; each one lands in history"),
        |_, _| unreachable_builtin(),
    );

    // Image: the stub port's state.
    r.register(CommandSpec::new("stub.invert", 1, "Invert", Edit).menu("Image").shortcut("Mod+I"), |ws, _| {
        edit_active(ws, |d| {
            d.stub.invert = !d.stub.invert;
            Box::new(|d| d.stub.invert = !d.stub.invert)
        })
    });
    r.register(
        CommandSpec::new("stub.set_tint", 1, "Set tint", Edit).menu("Image").param(ParamSpec::required(
            "color",
            ParamKind::Color,
            "Tint colour, sRGB #RRGGBB",
        )),
        |ws, a| {
            let c = Rgba::parse(a.text("color")).ok_or("bad colour")?;
            edit_active(ws, |d| {
                let before = d.stub.tint.replace(c);
                Box::new(move |d| d.stub.tint = before)
            })
        },
    );
    r.register(CommandSpec::new("stub.clear_tint", 1, "Clear tint", Edit).menu("Image"), |ws, _| {
        edit_active(ws, |d| {
            let before = d.stub.tint.take();
            Box::new(move |d| d.stub.tint = before)
        })
    });

    // View
    r.register(CommandSpec::new("view.zoom_in", 1, "Zoom in", View).menu("View").shortcut("Mod+="), |ws, _| {
        zoom(ws, |z| step_zoom(z, 1.25))
    });
    r.register(CommandSpec::new("view.zoom_out", 1, "Zoom out", View).menu("View").shortcut("Mod+-"), |ws, _| {
        zoom(ws, |z| step_zoom(z, 0.8))
    });
    r.register(CommandSpec::new("view.fit", 1, "Fit to window", View).menu("View").shortcut("Mod+0"), |ws, _| zoom(ws, |_| Zoom::Fit));
    r.register(CommandSpec::new("view.actual_size", 1, "Actual size (100%)", View).menu("View").shortcut("Mod+1"), |ws, _| {
        zoom(ws, |_| Zoom::Scale(1.0))
    });
    r.register(CommandSpec::new("palette.open", 1, "Command palette", App).menu("View").shortcut("Mod+K"), |ws, _| {
        ws.palette_open = true;
        Ok(Effect::Done)
    });
    r.register(CommandSpec::new("palette.close", 1, "Close command palette", App).shortcut("Escape"), |ws, _| {
        ws.palette_open = false;
        Ok(Effect::Done)
    });

    // Window: layout
    r.register(
        CommandSpec::new("layout.save", 1, "Save panel layout", App).menu("Window").param(ParamSpec::optional(
            "path",
            ParamKind::Path,
            Value::Text(String::new()),
            "Empty: the user's layout file",
        )),
        |ws, a| {
            let p = match a.text("path") {
                "" => ws.layout_path.clone().ok_or("no layout file configured")?,
                p => PathBuf::from(p),
            };
            if let Some(dir) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            std::fs::write(&p, ws.layout.to_text()).map_err(|e| format!("{}: {e}", p.display()))?;
            Ok(Effect::Done)
        },
    );
    r.register(CommandSpec::new("layout.reset", 1, "Reset panel layout", App).menu("Window"), |ws, _| {
        ws.layout = default_layout();
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("layout.set", 1, "Set panel layout", App)
            .param(ParamSpec::required("layout", ParamKind::Text, "Layout as TOML"))
            .help("Sent by the GUI after a drag or resize; scripts can set a whole layout"),
        |ws, a| {
            let l = Layout::parse(a.text("layout")).map_err(|e| e.to_string())?;
            if l.panels().len() != ws.layout.panels().len() || ws.layout.panels().iter().any(|p| l.group_of(p).is_none()) {
                return Err("layout must hold the same panels as the current one".into());
            }
            ws.layout = l;
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("layout.select_tab", 1, "Show panel", App).param(ParamSpec::required("panel", ParamKind::Text, "Panel id")),
        |ws, a| ws.layout.select(a.text("panel")).map(|_| Effect::Done).map_err(|e| e.to_string()),
    );
    r.register(
        CommandSpec::new("layout.move_tab", 1, "Move panel to group", App)
            .param(ParamSpec::required("panel", ParamKind::Text, "Panel id"))
            .param(ParamSpec::required("group", ParamKind::Int { min: Some(0), max: None }, "Target group, depth-first from 0")),
        |ws, a| ws.layout.move_tab(a.text("panel"), a.int("group") as usize).map(|_| Effect::Done).map_err(|e| e.to_string()),
    );
}

fn unreachable_builtin() -> Result<Effect<Workspace>, String> {
    Err("bug: shell builtin reached the registry handler".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_registered() {
        let mut r = Registry::default();
        register(&mut r);
        for id in SHELL_BUILTINS {
            assert!(r.spec(id).is_some(), "{id}");
        }
    }
}
