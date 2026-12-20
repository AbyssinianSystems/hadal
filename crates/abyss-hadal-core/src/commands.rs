// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shell's command set. Ids are the contract with workflow files: never rename one; add a
//! new version instead.

use crate::image_io;
use crate::workspace::{DocId, GROUPS, Image, Load, PANELS, Workspace, Zoom, default_layout, name_of};
use command_registry::{Args, CommandSpec, Effect, Kind, ParamKind, ParamSpec, Registry, Value};
use design_tokens::Rgba;
use dock_layout::Layout;
use std::path::PathBuf;

/// Commands whose work needs the shell (history, files of commands); their registry handler is
/// never called. See `Shell::run`.
pub(crate) const SHELL_BUILTINS: &[&str] = &["history.undo", "history.redo", "history.export_recipe", "recipe.apply", "file.export"];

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

/// Changes the active document's view through `f`, which gets the current view in logical
/// pixels. Documents without pixels only change scale.
fn change_view(ws: &mut Workspace, f: impl FnOnce(&mut gpu_canvas::View)) -> Result<Effect<Workspace>, String> {
    let vp = ws.viewport;
    let d = ws.active_doc_mut().ok_or_else(no_doc)?;
    let mut v = d.view(vp).unwrap_or(gpu_canvas::View { center: [0.0, 0.0], zoom: d.scale(vp), size: vp });
    f(&mut v);
    let had_center = d.image.is_some();
    d.set_view(v);
    if !had_center {
        d.center = None;
    }
    Ok(Effect::Done)
}

/// Zooms by `factor` about the viewport centre.
fn step_zoom(ws: &mut Workspace, factor: f64) -> Result<Effect<Workspace>, String> {
    let c = [ws.viewport[0] / 2.0, ws.viewport[1] / 2.0];
    change_view(ws, |v| v.zoom_to((v.zoom * factor).clamp(Zoom::MIN, Zoom::MAX), c))
}

fn open_image(ws: &mut Workspace, id: DocId, pyramid: gpu_canvas::Pyramid) {
    let image = Image::new(ws.next_image_id(), pyramid);
    if let Some(d) = ws.doc_mut(id) {
        d.image = Some(image);
    }
}

/// Adds a document whose pixels come from `job`: now, or queued for a background thread when
/// the shell runs this command deferred (`Shell::run_deferred`). Either way the document appears
/// only with its pixels, so no command ever sees a half-loaded one.
fn load(
    ws: &mut Workspace,
    source: PathBuf,
    name: String,
    job: impl FnOnce() -> Result<gpu_canvas::Pyramid, String> + Send + 'static,
) -> Result<Effect<Workspace>, String> {
    if ws.defer_loads {
        ws.pending.push(Load { name, source, job: Box::new(job) });
    } else {
        let pyramid = job()?;
        let id = ws.add_named(source, name);
        open_image(ws, id, pyramid);
    }
    Ok(Effect::Done)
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
        let abs = std::path::absolute(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        // TEMPORARY: PNG pixels decoded in the shell until a raster engine exists.
        if image_io::is_png(&abs) {
            let (src, name) = (abs.clone(), name_of(&abs));
            return load(ws, src, name, move || image_io::decode_png(&abs));
        }
        // Stub files get their pixels from the stub engine (`engine.rs`) after this returns.
        ws.add(abs);
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("file.export", 1, "Export", App)
            .needs_document()
            .menu("File")
            .shortcut("Mod+E")
            .param(path("File to write"))
            .help("Writes the active stub document, with its edits applied, as a stub file (.hstb) through the stub engine"),
        |_, _| unreachable_builtin(),
    );
    r.register(
        CommandSpec::new("doc.new_test", 1, "New test image", App)
            .menu("File")
            .param(ParamSpec::optional("pattern", ParamKind::Text, Value::Text("chart".into()), "chart or large"))
            .help("chart: the colour test chart, 1024x768. large: the 100-megapixel stress image (slow to build)"),
        |ws, a| {
            let (build, name): (fn() -> gpu_canvas::Pyramid, _) = match a.text("pattern") {
                "chart" => (gpu_canvas::patterns::colour_chart, "Colour chart"),
                "large" => (gpu_canvas::patterns::large, "Large 100 MP"),
                other => return Err(format!("unknown pattern {other:?}: use chart or large")),
            };
            load(ws, PathBuf::from(format!("test:{}", a.text("pattern"))), name.into(), move || Ok(build()))
        },
    );
    r.register(CommandSpec::new("file.close", 1, "Close document", App).needs_document().menu("File").shortcut("Mod+W"), |ws, _| {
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
            .needs_document()
            .menu("Edit")
            .param(path("Recipe file to write"))
            .help("Writes the active document's applied edits as an HCL recipe"),
        |_, _| unreachable_builtin(),
    );
    r.register(
        CommandSpec::new("recipe.apply", 1, "Apply recipe", App)
            .needs_document()
            .menu("Edit")
            .param(path("Recipe file to read"))
            .help("Runs a recipe's edits on the active document; each one lands in history"),
        |_, _| unreachable_builtin(),
    );

    // Image: the stub port's state.
    r.register(CommandSpec::new("stub.invert", 1, "Invert", Edit).needs_document().menu("Image").shortcut("Mod+I"), |ws, _| {
        edit_active(ws, |d| {
            d.stub.invert = !d.stub.invert;
            Box::new(|d| d.stub.invert = !d.stub.invert)
        })
    });
    r.register(
        CommandSpec::new("stub.set_tint", 1, "Set tint", Edit).needs_document().menu("Image").param(ParamSpec::required(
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
    r.register(CommandSpec::new("stub.clear_tint", 1, "Clear tint", Edit).needs_document().menu("Image"), |ws, _| {
        edit_active(ws, |d| {
            let before = d.stub.tint.take();
            Box::new(move |d| d.stub.tint = before)
        })
    });

    // View
    r.register(CommandSpec::new("view.zoom_in", 1, "Zoom in", View).needs_document().menu("View").shortcut("Mod+="), |ws, _| {
        step_zoom(ws, 1.25)
    });
    r.register(CommandSpec::new("view.zoom_out", 1, "Zoom out", View).needs_document().menu("View").shortcut("Mod+-"), |ws, _| {
        step_zoom(ws, 0.8)
    });
    r.register(CommandSpec::new("view.fit", 1, "Fit to window", View).needs_document().menu("View").shortcut("Mod+0"), |ws, _| {
        zoom(ws, |_| Zoom::Fit)
    });
    r.register(
        CommandSpec::new("view.actual_size", 1, "Actual size (100%)", View).needs_document().menu("View").shortcut("Mod+1"),
        |ws, _| {
            let c = [ws.viewport[0] / 2.0, ws.viewport[1] / 2.0];
            change_view(ws, |v| v.zoom_to(1.0, c))
        },
    );
    let float = |name, help| ParamSpec::required(name, ParamKind::Float { min: None, max: None }, help);
    r.register(
        CommandSpec::new("view.pan", 1, "Pan", View)
            .needs_document()
            .param(float("dx", "Horizontal move in screen (logical) pixels; positive moves the image right"))
            .param(float("dy", "Vertical move in screen (logical) pixels; positive moves the image down")),
        |ws, a| change_view(ws, |v| v.pan_screen(a.float("dx"), a.float("dy"))),
    );
    r.register(
        CommandSpec::new("view.set", 1, "Set view", View)
            .needs_document()
            .param(float("x", "Image pixel to centre, from the left"))
            .param(float("y", "Image pixel to centre, from the top"))
            .param(ParamSpec::required(
                "zoom",
                ParamKind::Float { min: Some(Zoom::MIN), max: Some(Zoom::MAX) },
                "Screen pixels per image pixel; 1 is 100%",
            ))
            .help("Places the view exactly: for workflows, screenshots and benchmarks"),
        |ws, a| {
            let (c, z) = ([a.float("x"), a.float("y")], a.float("zoom"));
            change_view(ws, |v| {
                v.center = c;
                v.zoom = z;
            })
        },
    );
    r.register(
        CommandSpec::new("view.zoom_at", 1, "Zoom at point", View)
            .needs_document()
            .param(ParamSpec::required("factor", ParamKind::Float { min: Some(1.0 / 64.0), max: Some(64.0) }, "Zoom multiplier"))
            .param(float("x", "Anchor from the canvas left edge, logical pixels"))
            .param(float("y", "Anchor from the canvas top edge, logical pixels"))
            .help("Zooms keeping the image point under the anchor fixed, as the mouse wheel does"),
        |ws, a| {
            let (f, at) = (a.float("factor"), [a.float("x"), a.float("y")]);
            change_view(ws, |v| v.zoom_to((v.zoom * f).clamp(Zoom::MIN, Zoom::MAX), at))
        },
    );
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
        CommandSpec::new("layout.select_tab", 1, "Show panel", App)
            .param(ParamSpec::required("panel", ParamKind::Text, "Panel id").choices(PANELS)),
        |ws, a| ws.layout.select(a.text("panel")).map(|_| Effect::Done).map_err(|e| e.to_string()),
    );
    r.register(
        CommandSpec::new("layout.move_tab", 1, "Move panel to group", App)
            .param(ParamSpec::required("panel", ParamKind::Text, "Panel id").choices(PANELS))
            .param(
                ParamSpec::required("group", ParamKind::Int { min: Some(0), max: None }, "Target group, depth-first from 0")
                    .choices(GROUPS),
            ),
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

    #[test]
    fn layout_pickers_name_panels_and_groups() {
        let ws = Workspace::new(default_layout(), None);
        let panels: Vec<_> = ws.choices(PANELS).into_iter().map(|c| (c.value, c.label)).collect();
        assert_eq!(panels[3], (Value::Text("layers".into()), "Layers".into()));
        let groups: Vec<_> = ws.choices(GROUPS).into_iter().map(|c| (c.value, c.label)).collect();
        assert_eq!(
            groups,
            [
                (Value::Int(0), "Left: Canvas".into()),
                (Value::Int(1), "Right, top: Properties".into()),
                (Value::Int(2), "Right, bottom: History, Layers".into()),
            ]
        );
        assert!(ws.choices("nope").is_empty());
        // Every source a command names is one the workspace fills.
        let mut r = Registry::default();
        register(&mut r);
        for p in r.specs().flat_map(|s| &s.params) {
            if let Some(src) = p.choices {
                assert!(!ws.choices(src).is_empty(), "{src}");
            }
        }
    }

    /// Every edit acts on a document, so every edit must say so.
    #[test]
    fn edits_need_a_document() {
        let mut r = Registry::default();
        register(&mut r);
        for s in r.specs().filter(|s| s.kind == Kind::Edit) {
            assert!(s.needs_document, "{} is an edit but not marked needs_document", s.id);
        }
    }
}
