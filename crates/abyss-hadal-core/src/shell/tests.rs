// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::StubState;
use command_registry::CommandSpec;
use design_tokens::Rgba;

/// A fresh folder under the system temp dir, removed on drop.
struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("hadal-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn inv(id: &str) -> Invocation {
    Invocation::new(id, 1)
}
fn with(id: &str, k: &str, v: &str) -> Invocation {
    inv(id).arg(k, Value::Text(v.into()))
}

fn shell_with_doc(dir: &Path) -> Shell {
    let src = dir.join("in.raw");
    std::fs::write(&src, b"stub").unwrap();
    let (mut s, warn) = Shell::new(Config::default());
    assert!(warn.is_none());
    s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    s
}

#[test]
fn edits_undo_redo_and_view_commands_stay_out_of_history() {
    let d = TempDir::new("undo");
    let mut s = shell_with_doc(&d.0);
    s.run(&inv("stub.invert")).unwrap();
    s.run(&with("stub.set_tint", "color", "#ff8800")).unwrap();
    s.run(&inv("view.zoom_in")).unwrap();
    assert_eq!(s.history().0.len(), 2);
    let tint = Some(Rgba { r: 0xFF, g: 0x88, b: 0, a: 255 });
    assert_eq!(s.ws.active_doc().unwrap().stub, StubState { invert: true, tint });
    assert_eq!(s.run(&inv("history.undo")).unwrap(), "Undo Set tint");
    assert_eq!(s.ws.active_doc().unwrap().stub, StubState { invert: true, tint: None });
    s.run(&inv("history.redo")).unwrap();
    assert_eq!(s.ws.active_doc().unwrap().stub.tint, tint);
    s.run(&inv("history.undo")).unwrap();
    s.run(&inv("history.undo")).unwrap();
    assert_eq!(s.run(&inv("history.undo")).unwrap_err(), CommandError::Nothing("undo"));
    assert_eq!(s.ws.active_doc().unwrap().stub, StubState::default());
}

#[test]
fn edits_need_a_document() {
    let (mut s, _) = Shell::new(Config::default());
    assert!(s.run(&inv("stub.invert")).unwrap_err().to_string().contains("needs an open document"));
}

/// A valid invocation of `spec`: every parameter filled, paths inside `dir`.
fn full_invocation(spec: &CommandSpec, dir: &Path) -> Invocation {
    let mut i = Invocation::new(spec.id, spec.version);
    for p in &spec.params {
        let v = match &p.kind {
            ParamKind::Bool => Value::Bool(true),
            ParamKind::Int { min, .. } => Value::Int(min.unwrap_or(0)),
            ParamKind::Float { min, max } => Value::Float(1.0f64.clamp(min.unwrap_or(f64::MIN), max.unwrap_or(f64::MAX))),
            ParamKind::Color => Value::Text("#FF8800".into()),
            ParamKind::Text => Value::Text("x".into()),
            ParamKind::Path => Value::Text(dir.join(format!("{}.out", spec.id)).display().to_string()),
        };
        i.args.insert(p.name.into(), v);
    }
    i
}

#[test]
fn every_needs_document_command_is_refused_without_one() {
    let d = TempDir::new("needs-doc");
    let (mut s, _) = Shell::new(Config::default());
    let specs: Vec<CommandSpec> = s.registry.specs().filter(|s| s.needs_document).cloned().collect();
    for id in ["file.export", "history.export_recipe", "recipe.apply", "file.close", "stub.invert", "view.fit"] {
        assert!(specs.iter().any(|s| s.id == id), "{id} should need a document");
    }
    for spec in &specs {
        let i = full_invocation(spec, &d.0);
        s.registry.validate(&i).unwrap_or_else(|e| panic!("test built a bad invocation for {}: {e}", spec.id));
        assert_eq!(s.ready(spec.id), Err(CommandError::NeedsDocument { id: spec.id.into(), title: spec.title }));
        assert_eq!(s.run(&i), Err(CommandError::NeedsDocument { id: spec.id.into(), title: spec.title }), "{}", spec.id);
    }
    assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 0, "a refused command wrote a file");

    // With a document open the precondition passes.
    let s = shell_with_doc(&d.0);
    for spec in &specs {
        assert_eq!(s.ready(spec.id), Ok(()), "{}", spec.id);
    }
}

#[test]
fn command_file_export_without_a_document_fails_before_writing() {
    let d = TempDir::new("needs-doc-file");
    let out = d.0.join("x.hstb");
    let (mut s, _) = Shell::new(Config::default());
    let src = format!("command \"file.export\" {{\n  version = 1\n  path = {:?}\n}}\n", out.display().to_string());
    let err = s.run_text(&src, None).unwrap_err();
    assert!(err.contains("Export needs an open document"), "{err}");
    assert!(!out.exists());
}

#[test]
fn recipe_exports_and_reloads_to_the_same_state() {
    let d = TempDir::new("recipe");
    let mut s = shell_with_doc(&d.0);
    s.run(&inv("stub.invert")).unwrap();
    s.run(&with("stub.set_tint", "color", "#112233")).unwrap();
    s.run(&inv("stub.clear_tint")).unwrap();
    s.run(&with("stub.set_tint", "color", "#445566")).unwrap();
    s.run(&inv("history.undo")).unwrap(); // undone edits are not in the recipe
    let recipe = d.0.join("out.recipe.hcl");
    s.run(&with("history.export_recipe", "path", recipe.to_str().unwrap())).unwrap();
    let before = s.ws.active_doc().unwrap().stub.clone();

    let text = std::fs::read_to_string(&recipe).unwrap();
    assert_eq!(text.matches("command \"").count(), 3, "{text}");

    let mut fresh = shell_with_doc(&d.0);
    fresh.run(&with("recipe.apply", "path", recipe.to_str().unwrap())).unwrap();
    assert_eq!(fresh.ws.active_doc().unwrap().stub, before);
    assert_eq!(fresh.history().0.len(), 3, "applied edits land in history");
}

#[test]
fn recipes_refuse_non_edits() {
    let d = TempDir::new("nonedit");
    let mut s = shell_with_doc(&d.0);
    let p = d.0.join("bad.recipe.hcl");
    std::fs::write(&p, "recipe {\n  format = 1\n}\ncommand \"view.zoom_in\" {\n  version = 1\n}\n").unwrap();
    let e = s.run(&with("recipe.apply", "path", p.to_str().unwrap())).unwrap_err().to_string();
    assert!(e.contains("not an edit"), "{e}");

    // A bad command late in a recipe stops it before the first edit runs.
    std::fs::write(&p, "recipe {\n  format = 1\n}\ncommand \"stub.invert\" {\n  version = 1\n}\ncommand \"stub.set_tint\" {\n  version = 1\n  color = \"red\"\n}\n").unwrap();
    let e = s.run(&with("recipe.apply", "path", p.to_str().unwrap())).unwrap_err().to_string();
    assert!(e.contains("color"), "{e}");
    assert!(!s.ws.active_doc().unwrap().stub.invert, "nothing applied");
}

#[test]
fn command_file_resolves_relative_paths_and_stops_at_failure() {
    let d = TempDir::new("file");
    std::fs::write(d.0.join("in.raw"), b"stub").unwrap();
    let cmds = d.0.join("run.hcl");
    std::fs::write(
        &cmds,
        r#"
command "file.open" {
  version = 1
  path    = "in.raw"
}
command "stub.invert" {
  version = 1
}
command "history.export_recipe" {
  version = 1
  path    = "out.recipe.hcl"
}
"#,
    )
    .unwrap();
    let (mut s, _) = Shell::new(Config::default());
    let log = s.run_file(&cmds).unwrap();
    assert_eq!(log.len(), 3);
    assert!(d.0.join("out.recipe.hcl").is_file());

    std::fs::write(&cmds, "command \"stub.invert\" {\n  version = 1\n}\ncommand \"stub.nope\" {\n  version = 1\n}\ncommand \"stub.invert\" {\n  version = 1\n}\n").unwrap();
    let err = s.run_file(&cmds).unwrap_err();
    assert!(err.contains("unknown command `stub.nope`") && err.contains("command 2 of 3"), "{err}");
    assert!(!s.ws.active_doc().unwrap().stub.invert, "first command ran, third did not");
}

#[test]
fn layout_saves_and_loads_through_config() {
    let d = TempDir::new("layout");
    let path = d.0.join("cfg").join("layout.toml");
    let (mut s, _) = Shell::new(Config { layout_path: Some(path.clone()), ..Config::default() });
    s.run(&with("layout.move_tab", "panel", "layers").arg("group", Value::Int(1))).unwrap();
    s.run(&inv("layout.save")).unwrap();
    let (s2, warn) = Shell::new(Config { layout_path: Some(path.clone()), ..Config::default() });
    assert!(warn.is_none());
    assert_eq!(s2.ws.layout, s.ws.layout);

    std::fs::write(&path, "garbage").unwrap();
    let (s3, warn) = Shell::new(Config { layout_path: Some(path), ..Config::default() });
    assert!(warn.unwrap().contains("using the default layout"));
    assert_eq!(s3.ws.layout, default_layout());
}

#[test]
fn closing_a_document_drops_its_history() {
    let d = TempDir::new("close");
    let mut s = shell_with_doc(&d.0);
    s.run(&inv("stub.invert")).unwrap();
    s.run(&inv("file.close")).unwrap();
    assert!(s.ws.active.is_none());
    assert!(s.histories.is_empty());
}

fn float(id: &str, args: &[(&str, f64)]) -> Invocation {
    args.iter().fold(inv(id), |i, (k, v)| i.arg(k, Value::Float(*v)))
}

#[test]
fn view_commands_move_the_image_and_keep_the_anchor() {
    let (mut s, _) = Shell::new(Config::default());
    s.ws.viewport = [800.0, 600.0];
    s.run(&inv("doc.new_test")).unwrap();
    let d = s.ws.active_doc().unwrap();
    assert_eq!(d.name, "Colour chart");
    let fit = d.scale(s.ws.viewport);
    assert!((fit - 800.0 / 1024.0 * 0.95).abs() < 1e-9, "{fit}");
    assert_eq!(d.zoom_label(s.ws.viewport), "Fit (74%)");

    // Zoom in steps from the real fit scale, about the viewport centre.
    s.run(&inv("view.zoom_in")).unwrap();
    let v = s.ws.active_doc().unwrap().view(s.ws.viewport).unwrap();
    assert!((v.zoom - fit * 1.25).abs() < 1e-9);
    assert_eq!(v.center, [512.0, 384.0]);

    // Wheel zoom keeps the image point under the cursor.
    let before = v.screen_to_image([100.0, 50.0]);
    s.run(&float("view.zoom_at", &[("factor", 2.0), ("x", 100.0), ("y", 50.0)])).unwrap();
    let v = s.ws.active_doc().unwrap().view(s.ws.viewport).unwrap();
    let after = v.screen_to_image([100.0, 50.0]);
    assert!((before[0] - after[0]).abs() < 1e-9 && (before[1] - after[1]).abs() < 1e-9);

    // Dragging right by 10 screen pixels moves the centre left by 10 / zoom image pixels.
    s.run(&float("view.pan", &[("dx", 10.0), ("dy", 0.0)])).unwrap();
    let w = s.ws.active_doc().unwrap().view(s.ws.viewport).unwrap();
    assert!((w.center[0] - (v.center[0] - 10.0 / v.zoom)).abs() < 1e-9);

    s.run(&inv("view.fit")).unwrap();
    assert_eq!(s.ws.active_doc().unwrap().view(s.ws.viewport).unwrap().center, [512.0, 384.0]);
    assert!(s.history().0.is_empty(), "view commands stay out of history");
    assert!(s.run(&with("doc.new_test", "pattern", "nope")).is_err());
}

#[test]
fn png_files_open_with_pixels() {
    let d = TempDir::new("png");
    let p = d.0.join("two.png");
    let mut enc = png::Encoder::new(std::fs::File::create(&p).unwrap(), 2, 1);
    enc.set_color(png::ColorType::Rgb);
    enc.write_header().unwrap().write_image_data(&[255, 0, 0, 0, 0, 255]).unwrap();
    let (mut s, _) = Shell::new(Config::default());
    s.run(&with("file.open", "path", p.to_str().unwrap())).unwrap();
    let img = s.ws.active_doc().unwrap().image.clone().expect("pixels");
    assert_eq!(img.size(), [2.0, 1.0]);
    assert_eq!(img.pyramid.pixel(0, 1, 0), [0, 0, 255, 255]);
}

#[test]
fn deferred_open_adds_the_document_only_when_its_load_finishes() {
    let d = TempDir::new("deferred");
    let p = d.0.join("two.png");
    let mut enc = png::Encoder::new(std::fs::File::create(&p).unwrap(), 2, 1);
    enc.set_color(png::ColorType::Rgb);
    enc.write_header().unwrap().write_image_data(&[255, 0, 0, 0, 0, 255]).unwrap();
    let (mut s, _) = Shell::new(Config::default());
    let (msg, loads) = s.run_deferred(&with("file.open", "path", p.to_str().unwrap())).unwrap();
    assert_eq!(msg, "Loading two.png");
    assert_eq!(loads.len(), 1);
    assert!(s.ws.docs.is_empty(), "no half-loaded document");
    // The load runs on another thread, as the GUI does it.
    let loaded = std::thread::spawn(move || loads.into_iter().next().unwrap().run()).join().unwrap();
    assert_eq!(s.finish_load(loaded).unwrap(), "Opened two.png");
    let doc = s.ws.active_doc().unwrap();
    assert_eq!(doc.name, "two.png");
    assert_eq!(doc.image.as_ref().unwrap().pyramid.pixel(0, 1, 0), [0, 0, 255, 255]);
    // The synchronous path is unchanged and queues nothing.
    s.run(&with("file.open", "path", p.to_str().unwrap())).unwrap();
    assert_eq!(s.ws.docs.len(), 2);
    assert!(s.ws.pending.is_empty());
}

#[test]
fn deferred_load_errors_report_at_finish_and_add_nothing() {
    let d = TempDir::new("deferred-bad");
    let p = d.0.join("bad.png");
    std::fs::write(&p, b"not a png").unwrap();
    let (mut s, _) = Shell::new(Config::default());
    let (_, loads) = s.run_deferred(&with("file.open", "path", p.to_str().unwrap())).unwrap();
    let r = loads.into_iter().next().unwrap().run();
    assert!(matches!(s.finish_load(r), Err(CommandError::Failed(_))));
    assert!(s.ws.docs.is_empty());
    // Bad arguments still fail at once, with nothing queued.
    assert!(s.run_deferred(&with("doc.new_test", "pattern", "nope")).is_err());
    assert!(s.ws.pending.is_empty());
}

#[test]
fn deferred_commands_without_pixel_work_complete_at_once() {
    let d = TempDir::new("deferred-stub");
    let src = d.0.join("in.raw");
    std::fs::write(&src, b"stub").unwrap();
    let (mut s, _) = Shell::new(Config::default());
    let (msg, loads) = s.run_deferred(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    assert_eq!(msg, "Open file");
    assert!(loads.is_empty());
    assert_eq!(s.ws.docs.len(), 1);
    let (_, loads) = s.run_deferred(&with("doc.new_test", "pattern", "chart")).unwrap();
    assert_eq!(loads.len(), 1);
    assert_eq!(s.ws.docs.len(), 1);
}

// ---- stub engine (in process here; out of process in the shell's gate test) ----

fn engine_shell() -> Shell {
    let launch = EngineLaunch::Custom(std::sync::Arc::new(|| {
        port_harness::supervisor::Launch::InProcess(std::sync::Arc::new(|| {
            Box::new(abyss_hadal_adapter_stub::StubEngine::new(false, None))
                as Box<dyn port_harness::adapter::Handler<abyss_hadal_port_stub::Stub>>
        }))
    }));
    let (s, warn) = Shell::new(Config { engine: launch, ..Config::default() });
    assert!(warn.is_none());
    s
}

/// A 70x5 stub file (two tile columns): red ramp, green 40, blue 200, opaque.
fn stub_file(dir: &Path) -> PathBuf {
    let (w, h) = (70u32, 5u32);
    let mut rgba = vec![];
    for _ in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[(x * 3) as u8, 40, 200, 255]);
        }
    }
    let p = dir.join("in.hstb");
    abyss_hadal_adapter_stub::write_stub_file(&p, w, h, &rgba).unwrap();
    p
}

fn pixel(s: &Shell, x: u32, y: u32) -> [u8; 4] {
    s.ws.active_doc().unwrap().image.as_ref().expect("engine pixels").pyramid.pixel(0, x as i64, y as i64)
}

fn read_stub(p: &Path) -> (u32, u32, Vec<u8>) {
    let b = std::fs::read(p).unwrap();
    assert_eq!(&b[..4], b"HSTB");
    let w = u32::from_le_bytes(b[4..8].try_into().unwrap());
    let h = u32::from_le_bytes(b[8..12].try_into().unwrap());
    (w, h, b[12..].to_vec())
}

#[test]
fn stub_files_open_edit_undo_and_export_through_the_engine() {
    let d = TempDir::new("engine");
    let src = stub_file(&d.0);
    let mut s = engine_shell();
    s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    assert_eq!(pixel(&s, 10, 2), [30, 40, 200, 255]);
    assert_eq!(pixel(&s, 69, 4), [207, 40, 200, 255], "second tile column");

    s.run(&inv("stub.invert")).unwrap();
    assert_eq!(pixel(&s, 10, 2), [225, 215, 55, 255]);
    s.run(&inv("history.undo")).unwrap();
    assert_eq!(pixel(&s, 10, 2), [30, 40, 200, 255], "undo reaches the engine");
    s.run(&inv("history.redo")).unwrap();
    assert_eq!(pixel(&s, 10, 2), [225, 215, 55, 255], "redo reaches the engine");

    let out = d.0.join("out").join("result.hstb");
    s.run(&with("file.export", "path", out.to_str().unwrap())).unwrap();
    let (w, h, px) = read_stub(&out);
    assert_eq!((w, h), (70, 5));
    assert_eq!(&px[(2 * 70 + 10) * 4..][..4], &[225, 215, 55, 255]);
    assert_eq!(s.engine_restarts(), 0);
}

#[test]
fn a_recipe_replays_through_the_engine() {
    let d = TempDir::new("engine-recipe");
    let src = stub_file(&d.0);
    let mut a = engine_shell();
    a.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    a.run(&inv("stub.invert")).unwrap();
    a.run(&with("stub.set_tint", "color", "#808080")).unwrap();
    let recipe = d.0.join("r.recipe.hcl");
    a.run(&with("history.export_recipe", "path", recipe.to_str().unwrap())).unwrap();

    let mut b = engine_shell();
    b.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    b.run(&with("recipe.apply", "path", recipe.to_str().unwrap())).unwrap();
    assert_eq!(pixel(&a, 10, 2), pixel(&b, 10, 2));
    assert_ne!(pixel(&b, 10, 2), [225, 215, 55, 255], "tint applied");
}

#[test]
fn a_file_the_engine_refuses_does_not_stay_open() {
    let d = TempDir::new("engine-bad");
    let bad = d.0.join("bad.hstb");
    std::fs::write(&bad, b"HSTBnope").unwrap();
    let mut s = engine_shell();
    let err = s.run(&with("file.open", "path", bad.to_str().unwrap())).unwrap_err();
    assert!(err.to_string().contains("bad.hstb"), "{err}");
    assert!(s.ws.docs.is_empty());
    assert_eq!(s.history(), (vec![], vec![]));
}

#[test]
fn export_needs_a_stub_document() {
    let d = TempDir::new("engine-noexp");
    let mut s = shell_with_doc(&d.0);
    let err = s.run(&with("file.export", "path", d.0.join("x.hstb").to_str().unwrap())).unwrap_err();
    assert!(err.to_string().contains(".hstb"), "{err}");
}

#[test]
fn without_an_engine_stub_files_fail_clearly() {
    let d = TempDir::new("engine-off");
    let src = stub_file(&d.0);
    let (mut s, _) = Shell::new(Config::default());
    let err = s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap_err();
    assert!(err.to_string().contains("no stub engine configured"), "{err}");
    assert!(s.ws.docs.is_empty());
}
