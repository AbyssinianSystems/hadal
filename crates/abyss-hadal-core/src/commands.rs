// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shell's own commands: files, documents, history, recipes, view, palette, layout. Apps
//! register theirs through [`crate::App::commands`]. Ids and parameters are the contract with
//! workflow files and recipes: a change to one bumps [`crate::SHELL_SET_VERSION`] and comes with an
//! upgrade step (ADR-007).

use crate::app::OpenedImage;
use crate::context::{Context, no_doc, read_command_file, rename_files};
use crate::docs::{Zoom, name_of};
use crate::frames;
use crate::jobs::{Export, Job, snapshot};
use crate::painting::Tool;
use crate::queue::{self, Queue};
use crate::recipe;
use crate::shell::on_device;
use crate::ui::{DEVICES, GROUPS, PANELS, SIDES, default_layout};
use abyss_hadal_app::{DocId, ExportOptions, ExportType};
use command_registry::{Args, CommandError, CommandSet, CommandSpec, Effect, History, Kind, ParamKind, ParamSpec, Value};
use dock_layout::Layout;
use port_harness::device::DeviceChoice;
use std::path::{Path, PathBuf};
use std::sync::Arc;

type Done = Result<Effect<Context>, String>;

fn zoom(ctx: &mut Context, f: impl FnOnce(Zoom) -> Zoom) -> Done {
    let d = ctx.docs.active_mut().ok_or_else(no_doc)?;
    d.zoom = f(d.zoom);
    Ok(Effect::Done)
}

/// Changes the active document's view through `f`, which gets the current view in logical
/// pixels. Documents without pixels only change scale.
fn change_view(ctx: &mut Context, f: impl FnOnce(&mut gpu_canvas::View)) -> Done {
    let vp = ctx.ui.viewport;
    let d = ctx.docs.active_mut().ok_or_else(no_doc)?;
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
fn step_zoom(ctx: &mut Context, factor: f64) -> Done {
    let c = [ctx.ui.viewport[0] / 2.0, ctx.ui.viewport[1] / 2.0];
    change_view(ctx, |v| v.zoom_to((v.zoom * factor).clamp(Zoom::MIN, Zoom::MAX), c))
}

/// Queues a shell document whose pixels come from `build`, as a [`Job`]: the GUI runs it off its
/// thread, headless runs wait for it. The document appears only with its pixels, when the job
/// finishes, so no command ever sees a half-loaded one.
fn load(ctx: &mut Context, source: PathBuf, name: String, build: impl FnOnce() -> Result<OpenedImage, String> + Send + 'static) -> Done {
    ctx.jobs.push(Job::load(name, source, Box::new(build)));
    Ok(Effect::Done)
}

fn path_arg(a: &Args, name: &str) -> PathBuf {
    PathBuf::from(a.text(name))
}

const WHITE: &str = "#FFFFFF";

/// The options of `file.export`, if `path` is a kind of file that takes them.
fn export_options(types: &[ExportType], path: &Path, a: &Args) -> Result<ExportOptions, String> {
    let of = ExportType::of(types, path);
    let refuse = |what: &str| {
        let name = of.map_or("these", |t| t.name);
        Err(format!("{}: {name} files take no {what}", path.display()))
    };
    let quality = Some(a.int("quality") as u8).filter(|q| *q > 0);
    if quality.is_some() && of.is_none_or(|t| t.quality.is_none()) {
        return refuse("quality");
    }
    // The registry has checked it: # and six or eight capital digits.
    let (rgb, alpha) = a.text("background").split_at(WHITE.len());
    if !matches!(alpha, "" | "FF") {
        return Err("the background has to be opaque: leave out the last two digits of the colour".into());
    }
    if rgb != WHITE && !of.is_some_and(|t| t.background) {
        return refuse("background colour");
    }
    let part = |i: usize| u8::from_str_radix(&rgb[i..i + 2], 16).map_or(1.0, |v| f32::from(v) / 255.0);
    Ok(ExportOptions { quality, background: Some([part(1), part(3), part(5)]) })
}

fn create_parent(p: &Path) -> Result<(), String> {
    match p.parent().filter(|d| !d.as_os_str().is_empty()) {
        Some(dir) => std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display())),
        None => Ok(()),
    }
}

/// The active document's history, if it has one.
fn active_history(ctx: &Context) -> Option<&History<Context>> {
    ctx.docs.active_id().and_then(|d| ctx.histories.get(&d))
}

fn can_undo(ctx: &Context) -> Result<(), CommandError> {
    active_history(ctx).is_some_and(History::can_undo).then_some(()).ok_or(CommandError::Nothing("undo"))
}

fn can_redo(ctx: &Context) -> Result<(), CommandError> {
    active_history(ctx).is_some_and(History::can_redo).then_some(()).ok_or(CommandError::Nothing("redo"))
}

fn active_id(ctx: &Context) -> Result<DocId, String> {
    ctx.docs.active_id().ok_or_else(no_doc)
}

/// The document at the tab position `index` names.
fn tab_arg(ctx: &Context, a: &Args) -> Result<DocId, String> {
    let i = a.int("index") as usize;
    ctx.docs.by_index(i).map(|d| d.id).ok_or_else(|| format!("no document tab {i}"))
}

pub(crate) fn register(r: &mut CommandSet<'_, Context>) {
    use Kind::*;
    let path = |help| ParamSpec::required("path", ParamKind::Path, help);

    // File
    r.register(CommandSpec::new("file.open", "Open file", App).menu("File").shortcut("Mod+O").param(path("File to open")), |ctx, a| {
        let p = path_arg(a, "path");
        if !p.is_file() {
            return Err(format!("not a file: {}", p.display()));
        }
        // Absolute in the session; a recipe writes it relative to its own folder (ADR-008).
        let abs = std::path::absolute(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        if ctx.apps.iter().any(|app| app.document_type.is_some_and(|t| abs.extension().is_some_and(|e| e.eq_ignore_ascii_case(t)))) {
            return crate::saving::open(ctx, abs);
        }
        // An app that declares the file type owns the document; its engines give it pixels
        // after this returns.
        if let Some(app) = ctx.app_for(&abs) {
            let (id, name) = (app.id, name_of(&abs));
            ctx.open_in(id, abs, name)?;
            return Ok(Effect::Done);
        }
        // Image files no app claims open as shell documents, through the image port (ADR-009).
        let ext = abs.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if let Some(images) = ctx.images.clone().filter(|i| i.file_types().contains(&ext.as_str())) {
            let (src, name) = (abs.clone(), name_of(&abs));
            return load(ctx, src, name, move || images.open(&abs));
        }
        let ext = abs.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_else(|| "extensionless".into());
        Err(format!("{}: no app opens {ext} files", abs.display()))
    });
    r.register(
        CommandSpec::new("file.export", "Export", App)
            .needs_document()
            .menu("File")
            .shortcut("Mod+E")
            .param(path("File to write. Its extension says the format"))
            .param(ParamSpec::optional(
                "quality",
                ParamKind::Int { min: Some(0), max: Some(100) },
                Value::Int(0),
                "1 to 100, for a JPEG or a smaller WebP. 0 is 90 for a JPEG, and keeps every pixel of a WebP",
            ))
            .param(ParamSpec::optional(
                "background",
                ParamKind::Color,
                Value::Text(WHITE.into()),
                "What goes behind transparent parts in a JPEG: RRGGBB, sRGB",
            ))
            .help("Writes the active document, with its edits applied, through its app's engine. Says what the format could not hold"),
        |ctx, a| {
            let path = path_arg(a, "path");
            let id = active_id(ctx)?;
            let doc = ctx.docs.get(id).ok_or_else(no_doc)?;
            let app = ctx.app(doc.app).filter(|a| !a.ports.is_empty());
            let app = app.ok_or_else(|| format!("`{}` has no engine to export it", doc.name))?;
            let options = export_options(app.exports, &path, a)?;
            create_parent(&path)?;
            // The engine writes the file on its own thread, after syncing to the documents as
            // they are now. The status line becomes "Exported ..." when it is done.
            let export = Export::new(app, id, path.clone(), options, snapshot(&ctx.docs, None));
            ctx.engines.get_mut(export.ports[0]).expect("each port has one").exports.push_back(export);
            ctx.say(format!("Exporting {}", path.display()));
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("doc.new_test", "New test image", App)
            .menu("File")
            .param(ParamSpec::optional("pattern", ParamKind::Text, Value::Text("chart".into()), "chart or large"))
            .help("chart: the colour test chart, 1024x768. large: the 100-megapixel stress image (slow to build)"),
        |ctx, a| {
            let (build, name): (fn() -> gpu_canvas::Pyramid, _) = match a.text("pattern") {
                "chart" => (gpu_canvas::patterns::colour_chart, "Colour chart"),
                "large" => (gpu_canvas::patterns::large, "Large 100 MP"),
                other => return Err(format!("unknown pattern {other:?}: use chart or large")),
            };
            load(ctx, PathBuf::from(format!("test:{}", a.text("pattern"))), name.into(), move || Ok(build().into()))
        },
    );
    r.register(CommandSpec::new("file.close", "Close document", App).needs_document().menu("File").shortcut("Mod+W"), |ctx, _| {
        let id = active_id(ctx)?;
        ctx.docs.remove(id);
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("doc.select", "Switch to document", App).param(ParamSpec::required(
            "index",
            ParamKind::Int { min: Some(0), max: None },
            "Tab index, from 0",
        )),
        |ctx, a| {
            let id = tab_arg(ctx, a)?;
            ctx.docs.set_active(Some(id));
            Ok(Effect::Done)
        },
    );
    // `file.close` for a tab that need not be the active one. Like it, these do not ask about unsaved
    // edits: the GUI does, before it runs them.
    let tab = |help| ParamSpec::required("index", ParamKind::Int { min: Some(0), max: None }, help);
    r.register(
        CommandSpec::new("doc.close", "Close document tab", App)
            .needs_document()
            .param(tab("Tab index, from 0"))
            .help("Closes one document, active or not. Edits that are not saved are lost"),
        |ctx, a| {
            let id = tab_arg(ctx, a)?;
            ctx.docs.remove(id);
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("doc.close_others", "Close other document tabs", App)
            .needs_document()
            .param(tab("Index of the tab to keep, from 0"))
            .help("Closes every document but one, which becomes the active one. Edits that are not saved are lost"),
        |ctx, a| {
            let keep = tab_arg(ctx, a)?;
            let others: Vec<DocId> = ctx.docs.iter().map(|d| d.id).filter(|id| *id != keep).collect();
            for id in others {
                ctx.docs.remove(id);
            }
            ctx.docs.set_active(Some(keep));
            Ok(Effect::Done)
        },
    );
    // Tab order, wrapping at the ends. With no document or one document there is nothing to
    // switch to, and the command succeeds without change.
    r.register(
        CommandSpec::new("doc.next", "Next document", App)
            .menu("Window")
            .shortcut("Ctrl+Tab")
            .also_on_macos("Mod+Shift+]")
            .help("Switches to the next document tab, wrapping to the first"),
        |ctx, _| cycle_doc(ctx, 1),
    );
    r.register(
        CommandSpec::new("doc.previous", "Previous document", App)
            .menu("Window")
            .shortcut("Ctrl+Shift+Tab")
            .also_on_macos("Mod+Shift+[")
            .help("Switches to the previous document tab, wrapping to the last"),
        |ctx, _| cycle_doc(ctx, -1),
    );
    r.register(
        CommandSpec::new("app.engine_status", "Engine status", App)
            .help("Reports each engine: up or down, adapter process id, restarts, version, and why it last went down"),
        |ctx, _| {
            fn report(ctx: &Context) -> String {
                let lines: Vec<String> = ctx.engine_statuses().iter().map(ToString::to_string).collect();
                if lines.is_empty() { "No engines".to_string() } else { lines.join(" | ") }
            }
            ctx.say(report(ctx));
            // Like any command this one retries an engine whose last request failed; a headless
            // run reports the state after that retry.
            ctx.status_after = Some(report);
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("app.save_frame_times", "Save frame times", App)
            .param(path("CSV file to write"))
            .help("Writes what each of the window's last frames spent its time on, for a report about stutter; needs the GUI"),
        |ctx, a| {
            let path = path_arg(a, "path");
            let kept = ctx.frames.as_ref().ok_or("no frame times: the shell has no window")?.recent();
            create_parent(&path)?;
            atomic_file::write(&path, frames::to_csv(&kept).as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
            ctx.say(format!("Saved {} frame times to {}", kept.len(), path.display()));
            Ok(Effect::Done)
        },
    );
    r.register(CommandSpec::new("app.quit", "Quit", App).menu("File").shortcut("Mod+Q"), |ctx, _| {
        ctx.ui.quit_requested = true;
        // Closing on purpose lets unsaved edits go; the GUI has asked by now.
        std::mem::take(&mut ctx.journals).into_values().for_each(|j| j.discard());
        Ok(Effect::Done)
    });

    // Edit: history. History is in the context; each handler takes the active document's out
    // while it works on the context, then puts it back.
    r.register_when(CommandSpec::new("history.undo", "Undo", App).menu("Edit").shortcut("Mod+Z"), can_undo, |ctx, _| {
        let doc = ctx.docs.active_id().ok_or("nothing to undo")?;
        let mut h = ctx.histories.remove(&doc).ok_or("nothing to undo")?;
        let r = h.undo(ctx);
        ctx.histories.insert(doc, h);
        ctx.say(format!("Undo {}", r.map_err(|e| e.to_string())?.title));
        Ok(Effect::Done)
    });
    r.register_when(CommandSpec::new("history.redo", "Redo", App).menu("Edit").shortcut("Mod+Shift+Z"), can_redo, |ctx, _| {
        let doc = ctx.docs.active_id().ok_or("nothing to redo")?;
        let mut h = ctx.histories.remove(&doc).ok_or("nothing to redo")?;
        let reg = Arc::clone(&ctx.registry);
        let r = h.redo(&reg, ctx);
        ctx.histories.insert(doc, h);
        ctx.say(format!("Redo {}", r.map_err(|e| e.to_string())?.title));
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("history.export_recipe", "Export history as recipe", App)
            .needs_document()
            .menu("Edit")
            .param(path("Recipe file to write"))
            .help("Writes the active document's applied edits as an HCL recipe, and the pictures they use to a folder beside it"),
        |ctx, a| {
            let path = path_arg(a, "path");
            let doc = ctx.docs.active().ok_or_else(no_doc)?;
            // Paths relative to the recipe's folder (ADR-008), so the recipe moves with its files.
            let dir = std::path::absolute(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let dir = dir.parent().unwrap_or(Path::new("."));
            let mut edits: Vec<_> = ctx.histories.get(&doc.id).map(History::applied).unwrap_or_default();
            create_parent(&path)?;
            // A file that only the document has goes beside the recipe, or the recipe would name one that goes
            // when the document closes.
            let beside = dir.join(format!("{}-files", path.file_stem().unwrap_or_default().to_string_lossy()));
            let write_beside = |p: &str| {
                let Some(name) = doc.folder.as_ref().and_then(|f| f.captured_name(Path::new(p))) else { return Ok(p.to_string()) };
                let to = beside.join(name);
                let copied = std::fs::read(p).and_then(|b| std::fs::create_dir_all(&beside).and_then(|()| atomic_file::write(&to, &b)));
                copied.map(|()| to.display().to_string()).map_err(|e| format!("{}: {e}", to.display()))
            };
            edits.iter_mut().try_for_each(|e| rename_files(&ctx.registry, e, write_beside))?;
            let edits: Vec<_> = edits.iter().map(|e| ctx.portable_paths(e, dir)).collect();
            let source = crate::paths::portable(dir, doc.path());
            let source = (!doc.is_new()).then(|| Path::new(&source));
            let text = recipe::encode_recipe(&ctx.registry.pins_for(&edits), source, &edits);
            atomic_file::write(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
            ctx.say(format!("Exported {} edits to {}", edits.len(), path.display()));
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("recipe.apply", "Apply recipe", App)
            .needs_document()
            .menu("Edit")
            .param(path("Recipe file to read"))
            .help("Runs a recipe's edits on the active document; each one lands in history"),
        |ctx, a| {
            let path = path_arg(a, "path");
            let file = read_command_file(&path)?;
            if file.header.is_none() {
                return Err(format!("{}: not a recipe (no `recipe` block)", path.display()));
            }
            // Upgrade and check every command before running any, so a bad recipe never starts.
            let commands = ctx.edits(&file).map_err(|e| format!("{}: {e}", path.display()))?;
            let dir = path.parent().map(Path::to_path_buf);
            for (i, c) in commands.iter().enumerate() {
                if let Err(e) = ctx.run(c, dir.as_deref()) {
                    // All or nothing (ADR-016): the edits before this one come back out.
                    let undone = match ctx.roll_back(true) {
                        Ok(_) => "nothing applied".to_string(),
                        Err(u) => format!("could not take back the edits before it: {u}"),
                    };
                    return Err(format!("{}: edit {} of {} (`{}`): {e}; {undone}", path.display(), i + 1, commands.len(), c.id));
                }
            }
            ctx.say(format!("Applied {} edits from {}", commands.len(), path.display()));
            Ok(Effect::Done)
        },
    );

    // View
    r.register(CommandSpec::new("view.zoom_in", "Zoom in", View).needs_document().menu("View").shortcut("Mod+="), |ctx, _| {
        step_zoom(ctx, 1.25)
    });
    r.register(CommandSpec::new("view.zoom_out", "Zoom out", View).needs_document().menu("View").shortcut("Mod+-"), |ctx, _| {
        step_zoom(ctx, 0.8)
    });
    r.register(CommandSpec::new("view.fit", "Fit to window", View).needs_document().menu("View").shortcut("Mod+0"), |ctx, _| {
        zoom(ctx, |_| Zoom::Fit)
    });
    r.register(
        CommandSpec::new("view.actual_size", "Actual size (100%)", View).needs_document().menu("View").shortcut("Mod+1"),
        |ctx, _| {
            let c = [ctx.ui.viewport[0] / 2.0, ctx.ui.viewport[1] / 2.0];
            change_view(ctx, |v| v.zoom_to(1.0, c))
        },
    );
    let float = |name, help| ParamSpec::required(name, ParamKind::Float { min: None, max: None }, help);
    r.register(
        CommandSpec::new("view.pan", "Pan", View)
            .needs_document()
            .param(float("dx", "Horizontal move in screen (logical) pixels; positive moves the image right"))
            .param(float("dy", "Vertical move in screen (logical) pixels; positive moves the image down")),
        |ctx, a| change_view(ctx, |v| v.pan_screen(a.float("dx"), a.float("dy"))),
    );
    r.register(
        CommandSpec::new("view.set", "Set view", View)
            .needs_document()
            .param(float("x", "Image pixel to centre, from the left"))
            .param(float("y", "Image pixel to centre, from the top"))
            .param(ParamSpec::required(
                "zoom",
                ParamKind::Float { min: Some(Zoom::MIN), max: Some(Zoom::MAX) },
                "Screen pixels per image pixel; 1 is 100%",
            ))
            .help("Places the view exactly: for workflows, screenshots and benchmarks"),
        |ctx, a| {
            let (c, z) = ([a.float("x"), a.float("y")], a.float("zoom"));
            change_view(ctx, |v| {
                v.center = c;
                v.zoom = z;
            })
        },
    );
    r.register(
        CommandSpec::new("view.zoom_at", "Zoom at point", View)
            .needs_document()
            .param(ParamSpec::required("factor", ParamKind::Float { min: Some(1.0 / 64.0), max: Some(64.0) }, "Zoom multiplier"))
            .param(float("x", "Anchor from the canvas left edge, logical pixels"))
            .param(float("y", "Anchor from the canvas top edge, logical pixels"))
            .help("Zooms keeping the image point under the anchor fixed, as the mouse wheel does"),
        |ctx, a| {
            let (f, at) = (a.float("factor"), [a.float("x"), a.float("y")]);
            change_view(ctx, |v| v.zoom_to((v.zoom * f).clamp(Zoom::MIN, Zoom::MAX), at))
        },
    );
    r.register(CommandSpec::new("palette.open", "Command palette", App).menu("View").shortcut("Mod+K"), |ctx, _| {
        ctx.ui.palette_open = true;
        Ok(Effect::Done)
    });
    r.register(CommandSpec::new("palette.close", "Close command palette", App).shortcut("Escape"), |ctx, _| {
        ctx.ui.palette_open = false;
        Ok(Effect::Done)
    });

    // Tools. The brush itself is the set `brush`, which is there if an app paints.
    for (tool, title, shortcut, help) in [
        (Tool::Hand, "Hand tool", "H", "A drag on the canvas moves the view"),
        (Tool::Brush, "Brush tool", "B", "A drag on the canvas paints on the selected layer"),
        (
            Tool::Eraser,
            "Eraser tool",
            "E",
            "A drag on the canvas erases on the selected layer, with the size and the settings of the brush",
        ),
        (Tool::Crop, "Crop tool", "C", "A drag on the canvas marks a rectangle. Enter crops to it, Escape drops it"),
        (
            Tool::SelectRectangle,
            "Rectangle selection tool",
            "M",
            "A drag on the canvas selects a rectangle. Shift adds it to what is selected, Alt takes it away, and both keep only what is in both. A click selects nothing",
        ),
        (
            Tool::SelectEllipse,
            "Ellipse selection tool",
            "Shift+M",
            "A drag on the canvas selects an ellipse. Shift and Alt are as for the rectangle",
        ),
        (Tool::Lasso, "Lasso tool", "L", "A drag on the canvas selects what it goes round. Shift and Alt are as for the rectangle"),
        (
            Tool::PolygonLasso,
            "Polygon lasso tool",
            "Shift+L",
            "Clicks on the canvas set the corners of a shape. Enter, a double click or a click on the first corner selects it, Escape drops it. Shift and Alt are as for the rectangle, at the first click",
        ),
    ] {
        r.register(CommandSpec::new(tool.command(), title, App).shortcut(shortcut).help(help), move |ctx, _| {
            ctx.painting.take(tool);
            Ok(Effect::Done)
        });
    }

    // Settings: the device every engine runs on (ADR-049, ADR-051).
    r.register(
        CommandSpec::new("settings.open", "Settings", App)
            .menu("Edit")
            .shortcut("Mod+,")
            .help("Opens the settings page and asks the engines for their devices"),
        |ctx, _| {
            ctx.ui.settings_open = true;
            ctx.engines.values_mut().for_each(|e| e.list_devices = e.has_devices);
            Ok(Effect::Done)
        },
    );
    r.register(CommandSpec::new("settings.close", "Close settings", App), |ctx, _| {
        ctx.ui.settings_open = false;
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("device.list", "List devices", App)
            .help("Lists the GPUs and CPUs the engines can run on, with the ids device.use takes. Starts the engines"),
        |ctx, _| {
            ctx.engines.values_mut().for_each(|e| e.list_devices = e.has_devices);
            ctx.say("Listing devices");
            ctx.status_after = Some(|ctx| {
                let s = &ctx.ui.device;
                let devices = s.devices().into_iter().map(|d| {
                    let more = if d.kind.is_gpu() { format!("driver {}", d.driver) } else { format!("{} threads", d.threads) };
                    format!("{}: {}, {more}", d.id, d.name)
                });
                let lines: Vec<String> = devices.chain(s.list_errors().map(|(port, e)| format!("{port}: {e}"))).collect();
                if lines.is_empty() { "No engine has a choice of device".into() } else { lines.join(" | ") }
            });
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("device.use", "Use device", App)
            .param(
                ParamSpec::required(
                    "device",
                    ParamKind::Text,
                    "auto, cpu, an id from device.list, or saved to go back to the saved setting",
                )
                .choices(DEVICES),
            )
            .param(ParamSpec::optional(
                "threads",
                ParamKind::Int { min: Some(0), max: Some(u32::MAX.into()) },
                Value::Int(0),
                "Most CPU threads to use; 0: the engine decides",
            ))
            .param(ParamSpec::optional("save", ParamKind::Bool, Value::Bool(false), "Keep it as the setting for every app"))
            .help("Chooses the GPU or CPU every engine runs on: for this run, or for good with save"),
        |ctx, a| {
            let threads = Some(a.int("threads") as u32).filter(|&n| n > 0);
            let save = a.bool("save");
            match a.text("device") {
                "saved" if save || threads.is_some() => return Err("`saved` takes no other parameter".into()),
                "saved" => drop(ctx.ui.device.set_run(None)),
                id => {
                    let choice = DeviceChoice::parse(id, threads)?;
                    if save {
                        ctx.ui.device.save(choice)?;
                    } else {
                        ctx.ui.device.set_run(Some(choice));
                    }
                }
            }
            let line = device_line(ctx);
            ctx.say(line);
            // Headless runs then say what each running engine made of it.
            ctx.status_after = Some(|ctx| {
                let engines = ctx.engine_statuses().into_iter();
                let used = engines.filter_map(|e| Some(format!("; {} on {}", e.port, on_device(e.health.device.as_ref()?))));
                device_line(ctx) + &used.collect::<String>()
            });
            Ok(Effect::Done)
        },
    );

    r.register(
        CommandSpec::new("pen.use", "Use pen input (beta)", App)
            .param(ParamSpec::required("on", ParamKind::Bool, "true: a pen paints with pressure and tilt. false: Hadal leaves pens alone"))
            .help(
                "Switches pen input on or off, and keeps it so. Windows only so far. It is a beta: expect bugs, or that it does not work",
            ),
        |ctx, a| {
            let on = a.bool("on");
            ctx.ui.pen.set(on)?;
            ctx.say(if on { "Pen input (beta) is on" } else { "Pen input is off" });
            Ok(Effect::Done)
        },
    );

    // Window: layout
    r.register(
        CommandSpec::new("layout.save", "Save panel layout", App).menu("Window").param(ParamSpec::optional(
            "path",
            ParamKind::Path,
            Value::Text(String::new()),
            "Empty: the user's layout file",
        )),
        |ctx, a| {
            let p = match a.text("path") {
                "" => ctx.ui.layout_path.clone().ok_or("no layout file configured")?,
                p => PathBuf::from(p),
            };
            create_parent(&p)?;
            atomic_file::write(&p, ctx.ui.layout.to_text().as_bytes()).map_err(|e| format!("{}: {e}", p.display()))?;
            Ok(Effect::Done)
        },
    );
    r.register(CommandSpec::new("layout.reset", "Reset panel layout", App).menu("Window"), |ctx, _| {
        ctx.ui.layout = default_layout();
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("layout.set", "Set panel layout", App)
            .param(ParamSpec::required("layout", ParamKind::Text, "Layout as TOML"))
            .help("Sent by the GUI after a drag or resize; scripts can set a whole layout"),
        |ctx, a| {
            let l = Layout::parse(a.text("layout")).map_err(|e| e.to_string())?;
            let cur = &ctx.ui.layout;
            if l.panels().len() != cur.panels().len() || cur.panels().iter().any(|p| l.group_of(p).is_none()) {
                return Err("layout must hold the same panels as the current one".into());
            }
            ctx.ui.layout = l;
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("layout.select_tab", "Show panel", App)
            .param(ParamSpec::required("panel", ParamKind::Text, "Panel id").choices(PANELS)),
        |ctx, a| ctx.ui.layout.select(a.text("panel")).map(|_| Effect::Done).map_err(|e| e.to_string()),
    );
    r.register(
        CommandSpec::new("layout.move_tab", "Move panel to group", App)
            .param(ParamSpec::required("panel", ParamKind::Text, "Panel id").choices(PANELS))
            .param(
                ParamSpec::required("group", ParamKind::Int { min: Some(0), max: None }, "Target group, depth-first from 0")
                    .choices(GROUPS),
            ),
        |ctx, a| ctx.ui.layout.move_tab(a.text("panel"), a.int("group") as usize).map(|_| Effect::Done).map_err(|e| e.to_string()),
    );
    r.register(
        CommandSpec::new("layout.reorder_tab", "Move panel within its group", App)
            .param(ParamSpec::required("panel", ParamKind::Text, "Panel id").choices(PANELS))
            .param(ParamSpec::required("index", ParamKind::Int { min: Some(0), max: None }, "New tab position, from 0")),
        |ctx, a| ctx.ui.layout.reorder_tab(a.text("panel"), a.int("index") as usize).map(|_| Effect::Done).map_err(|e| e.to_string()),
    );
    r.register(
        CommandSpec::new("layout.split_tab", "Split panel beside group", App)
            .param(ParamSpec::required("panel", ParamKind::Text, "Panel id").choices(PANELS))
            .param(
                ParamSpec::required("group", ParamKind::Int { min: Some(0), max: None }, "Group to split, depth-first from 0")
                    .choices(GROUPS),
            )
            .param(ParamSpec::required("side", ParamKind::Text, "left, right, top or bottom").choices(SIDES))
            .help("Gives the panel its own group on that side; a group left empty is removed"),
        |ctx, a| {
            let side = dock_layout::Side::parse(a.text("side"))
                .ok_or_else(|| format!("side `{}` is not left, right, top or bottom", a.text("side")))?;
            ctx.ui.layout.split_tab(a.text("panel"), a.int("group") as usize, side).map(|_| Effect::Done).map_err(|e| e.to_string())
        },
    );

    crate::remora::register(r);
    crate::saving::register(r);

    // Queue: the export queue's store (ADR-020). These change the store only; the runner
    // (`tide queue run`) is a separate process that picks the change up.
    let entry = |help| ParamSpec::required("id", ParamKind::Int { min: Some(1), max: None }, help);
    r.register(
        CommandSpec::new("queue.add", "Add workflow to export queue", App)
            .param(path("Workflow file to run"))
            .param(ParamSpec::optional("state", ParamKind::Path, Value::Text(String::new()), "State file; empty: beside the workflow"))
            .param(ParamSpec::optional("vars", ParamKind::Text, Value::Text(String::new()), "Workflow variables, one NAME=VALUE per line"))
            .help("Adds a run of a Tide workflow file to the end of the export queue; `tide queue run` runs it"),
        |ctx, a| {
            let vars = queue::parse_vars(a.text("vars"))?;
            let state = Some(path_arg(a, "state")).filter(|p| !p.as_os_str().is_empty());
            let e = the_queue(ctx)?.add(&path_arg(a, "path"), state.as_deref(), vars)?;
            ctx.say(format!("Queued {} as entry {}", e.workflow, e.id));
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("queue.approve", "Approve queued workflow pause", App)
            .param(entry("Queue entry"))
            .param(ParamSpec::required("pause", ParamKind::Text, "Pause name, or BUILD.NAME"))
            .param(ParamSpec::optional(
                "file",
                ParamKind::Text,
                Value::Text(String::new()),
                "One input, for a per-file pause; empty: every file",
            ))
            .help("Approves a pause of a queued workflow and puts a waiting entry back in line"),
        |ctx, a| {
            let approval = match a.text("file") {
                "" => a.text("pause").to_string(),
                f => format!("{}={f}", a.text("pause")),
            };
            let e = the_queue(ctx)?.approve(a.int("id") as u64, &approval)?;
            ctx.say(format!("Approved {approval} for entry {}; it is {}", e.id, e.status));
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("queue.cancel", "Cancel queued workflow", App)
            .param(entry("Queue entry"))
            .help("Stops a queued workflow; it ends failed with the reason \"cancelled\". Inputs already finished stay finished"),
        |ctx, a| {
            let e = the_queue(ctx)?.cancel(a.int("id") as u64)?;
            ctx.say(if e.cancel { format!("Cancelling entry {}", e.id) } else { format!("Cancelled entry {}", e.id) });
            Ok(Effect::Done)
        },
    );
    r.register(CommandSpec::new("queue.remove", "Remove from export queue", App).param(entry("Queue entry")), |ctx, a| {
        let e = the_queue(ctx)?.remove(a.int("id") as u64)?;
        ctx.say(format!("Removed entry {} ({})", e.id, e.workflow));
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("queue.watch", "Watch folders for workflow", App)
            .param(path("Workflow file with a `source \"watch\"`"))
            .param(ParamSpec::optional("state", ParamKind::Path, Value::Text(String::new()), "State file; empty: beside the workflow"))
            .param(ParamSpec::optional("vars", ParamKind::Text, Value::Text(String::new()), "Workflow variables, one NAME=VALUE per line"))
            .help("Queues a run of a Tide workflow for each batch of files that lands in its watch folders, while `tide queue run -watch` runs. Approves nothing"),
        |ctx, a| {
            let vars = queue::parse_vars(a.text("vars"))?;
            let state = Some(path_arg(a, "state")).filter(|p| !p.as_os_str().is_empty());
            let w = the_queue(ctx)?.watch(&path_arg(a, "path"), state.as_deref(), vars)?;
            ctx.say(format!("Watching for {} as watch {}", w.workflow, w.id));
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("queue.unwatch", "Stop watching folders for workflow", App)
            .param(ParamSpec::required("id", ParamKind::Int { min: Some(1), max: None }, "Watch"))
            .help("Stops a watch; `tide queue watches` lists them. Runs it already queued stay in the queue"),
        |ctx, a| {
            let w = the_queue(ctx)?.unwatch(a.int("id") as u64)?;
            ctx.say(format!("Stopped watch {} ({})", w.id, w.workflow));
            Ok(Effect::Done)
        },
    );

    // Fonts: the user's font library (ADR-024). OS and project fonts are never changed.
    r.register(
        CommandSpec::new("font.import", "Import font", App)
            .param(path("Font file to copy into the library (.ttf, .otf, .ttc, .otc)"))
            .help("Copies a font file into the Hadal font library, where every app finds it"),
        |ctx, a| {
            let i = the_fonts(ctx)?.import(&path_arg(a, "path")).map_err(|e| e.to_string())?;
            let what = if i.already_there { "Already in the font library" } else { "Imported" };
            ctx.say(format!("{what}: {} ({})", i.file, i.faces.join(", ")));
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("font.remove", "Remove font from library", App)
            .param(ParamSpec::required("file", ParamKind::Text, "File name in the font library"))
            .help("Deletes the library's copy of a font file; `hadal fonts list` shows the names"),
        |ctx, a| {
            the_fonts(ctx)?.remove(a.text("file")).map_err(|e| e.to_string())?;
            ctx.say(format!("Removed {} from the font library", a.text("file")));
            Ok(Effect::Done)
        },
    );
}

/// `Device: cpu, 4 threads (this run)`.
fn device_line(ctx: &Context) -> String {
    let s = &ctx.ui.device;
    let threads = s.choice().threads().map(|n| format!(", {n} threads")).unwrap_or_default();
    format!("Device: {}{threads}{}", s.choice().id(), if s.for_this_run() { " (this run)" } else { "" })
}

/// The user's font library, where the shell was told to keep it.
fn the_fonts(ctx: &Context) -> Result<font_library::Library, String> {
    ctx.fonts_dir.as_ref().map(font_library::Library::at).ok_or_else(|| "no font library: the shell has no state folder".to_string())
}

/// The export queue, where the shell was told to keep it.
fn the_queue(ctx: &Context) -> Result<Queue, String> {
    ctx.queue_dir.as_ref().map(Queue::at).ok_or_else(|| "no export queue: the shell has no state folder".to_string())
}

/// Moves the active document `step` tabs along, wrapping. No change for fewer than two documents.
fn cycle_doc(ctx: &mut Context, step: isize) -> Result<Effect<Context>, String> {
    let n = ctx.docs.len();
    if n < 2 {
        return Ok(Effect::Done);
    }
    let at = ctx.docs.active_id().and_then(|id| ctx.docs.iter().position(|d| d.id == id)).unwrap_or(0);
    let to = (at as isize + step).rem_euclid(n as isize) as usize;
    let id = ctx.docs.by_index(to).expect("index in range").id;
    ctx.docs.set_active(Some(id));
    Ok(Effect::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::SHELL_GROUPS;
    use crate::ui::Ui;

    #[test]
    fn shell_commands_stay_in_shell_groups() {
        let mut r = command_registry::Registry::default();
        register(&mut r.command_set("hadal", crate::SHELL_SET_VERSION));
        for s in r.specs() {
            let group = s.id.split_once('.').map(|(g, _)| g).unwrap_or("");
            assert!(SHELL_GROUPS.contains(&group), "{}", s.id);
        }
    }

    #[test]
    fn layout_pickers_name_panels_and_groups() {
        let ui = Ui::new(default_layout(), None, Default::default(), crate::settings::PenSetting::load(None));
        let panels: Vec<_> = ui.choices(PANELS).into_iter().map(|c| (c.value, c.label)).collect();
        assert_eq!(panels[4], (Value::Text("layers".into()), "Layers".into()));
        let groups: Vec<_> = ui.choices(GROUPS).into_iter().map(|c| (c.value, c.label)).collect();
        assert_eq!(
            groups,
            [
                (Value::Int(0), "Left: Canvas".into()),
                (Value::Int(1), "Right, top: Properties, Brush".into()),
                (Value::Int(2), "Right, bottom: History, Layers, Queue, Remora".into()),
            ]
        );
        assert!(ui.choices("nope").is_empty());
        // Every source a command names is one the UI state fills, or the shell itself.
        let mut r = command_registry::Registry::default();
        register(&mut r.command_set("hadal", crate::SHELL_SET_VERSION));
        for p in r.specs().flat_map(|s| &s.params) {
            if let Some(src) = p.choices.filter(|s| *s != crate::ui::RECOVERIES) {
                assert!(!ui.choices(src).is_empty(), "{src}");
            }
        }
    }
}
