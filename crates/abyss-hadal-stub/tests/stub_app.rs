// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub app through the shell, with the stub engine in process (out of process in the gate
//! test, `crates/abyss-hadal-tide/tests/gate.rs`).

use abyss_hadal_core::{Config, Invocation, Shell, Value};
use abyss_hadal_stub::{EngineLaunch, StubApp, StubState};
use design_tokens::Rgba;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A fresh folder under the system temp dir, removed on drop.
struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("hadal-stub-{name}-{}", std::process::id()));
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

fn state(s: &Shell) -> StubState {
    s.active_doc().unwrap().state_as::<StubState>().expect("a stub document").clone()
}

#[test]
fn stub_commands_keep_their_ids_and_edit_with_undo() {
    let d = TempDir::new("undo");
    let src = stub_file(&d.0);
    let mut s = engine_shell();
    for id in ["stub.invert", "stub.set_tint", "stub.clear_tint"] {
        assert_eq!(s.registry().spec(id).map(|c| c.version), Some(1), "{id}");
    }
    s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    assert_eq!(s.active_doc().unwrap().app(), "stub");
    s.run(&inv("stub.invert")).unwrap();
    s.run(&with("stub.set_tint", "color", "#ff8800")).unwrap();
    let tint = Some(Rgba { r: 0xFF, g: 0x88, b: 0, a: 255 });
    assert_eq!(state(&s), StubState { invert: true, tint });
    assert_eq!(s.run(&inv("history.undo")).unwrap(), "Undo Set tint");
    assert_eq!(state(&s), StubState { invert: true, tint: None });
    s.run(&inv("stub.clear_tint")).unwrap();
    s.run(&inv("history.undo")).unwrap();
    s.run(&inv("history.undo")).unwrap();
    assert_eq!(state(&s), StubState::default());
}

fn engine_shell() -> Shell {
    let launch = EngineLaunch::Custom(Arc::new(|| {
        port_harness::supervisor::Launch::InProcess(Arc::new(|| {
            Box::new(abyss_hadal_adapter_stub::StubEngine::new(false, None))
                as Box<dyn port_harness::adapter::Handler<abyss_hadal_port_stub::Stub>>
        }))
    }));
    let (s, warn) = Shell::new(Config::default(), vec![Box::new(StubApp::new(launch))]);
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
    s.active_doc().unwrap().image().expect("engine pixels").pyramid.pixel(0, x as i64, y as i64)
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
    assert!(s.docs().is_empty());
    assert_eq!(s.history(), (vec![], vec![]));
}

#[test]
fn export_needs_a_stub_document() {
    let d = TempDir::new("engine-noexp");
    let mut s = engine_shell();
    s.run(&inv("doc.new_test")).unwrap();
    let err = s.run(&with("file.export", "path", d.0.join("x.hstb").to_str().unwrap())).unwrap_err();
    assert!(err.to_string().contains("has no engine to export it"), "{err}");
}

#[test]
fn without_an_engine_stub_files_fail_clearly() {
    let d = TempDir::new("engine-off");
    let src = stub_file(&d.0);
    // The reason the engine is off reaches the error, not only "no engine".
    let why = "cannot write the adapter manifest /x/stub.toml: read-only";
    let (mut s, _) = Shell::new(Config::default(), vec![Box::new(StubApp::new(EngineLaunch::Off(why.into())))]);
    let err = s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap_err();
    assert!(err.to_string().contains(&format!("no stub engine: {why}")), "{err}");
    assert!(s.docs().is_empty());
}
