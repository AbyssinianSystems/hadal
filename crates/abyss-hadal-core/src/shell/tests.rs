// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::StubState;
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
    assert!(s.run(&inv("stub.invert")).unwrap_err().to_string().contains("no open document"));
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
    let (mut s, _) = Shell::new(Config { layout_path: Some(path.clone()) });
    s.run(&with("layout.move_tab", "panel", "layers").arg("group", Value::Int(1))).unwrap();
    s.run(&inv("layout.save")).unwrap();
    let (s2, warn) = Shell::new(Config { layout_path: Some(path.clone()) });
    assert!(warn.is_none());
    assert_eq!(s2.ws.layout, s.ws.layout);

    std::fs::write(&path, "garbage").unwrap();
    let (s3, warn) = Shell::new(Config { layout_path: Some(path) });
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
