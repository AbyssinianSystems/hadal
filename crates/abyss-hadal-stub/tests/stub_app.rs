// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub app through the shell, with the stub engine in process (out of process in the gate
//! test, `crates/abyss-hadal-tide/tests/gate.rs`).

use abyss_hadal_app::link;
use abyss_hadal_core::{Config, Document, Invocation, Shell, Value};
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
    Invocation::new(id)
}
fn with(id: &str, k: &str, v: &str) -> Invocation {
    inv(id).arg(k, Value::Text(v.into()))
}

/// What the summary says of a document.
fn state_of(d: &Document) -> StubState {
    let said = d.shown().summary.strip_prefix("invert=").unwrap();
    let (invert, tint) = said.split_once(" tint=").unwrap();
    StubState { invert: invert.parse().unwrap(), tint: Rgba::parse(tint) }
}
fn state(s: &Shell) -> StubState {
    state_of(s.active_doc().unwrap())
}

#[test]
fn stub_commands_keep_their_ids_and_edit_with_undo() {
    let d = TempDir::new("undo");
    let src = stub_file(&d.0);
    let mut s = engine_shell();
    for id in ["stub.invert", "stub.set_tint", "stub.clear_tint"] {
        assert_eq!(s.registry().set_of(id).map(|s| (s.name, s.version)), Some(("stub", 1)), "{id}");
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
    engine_shell_with(Config::default())
}

fn engine_shell_with(config: Config) -> Shell {
    let launch = EngineLaunch::Custom(Arc::new(|| {
        port_harness::supervisor::Launch::InProcess(Arc::new(|| {
            Box::new(abyss_hadal_adapter_stub::StubEngine::new(false, None))
                as Box<dyn port_harness::adapter::Handler<abyss_hadal_port_stub::Stub>>
        }))
    }));
    let (s, warn) = Shell::new(config, vec![link(StubApp::new(launch))]);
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
fn stub_commands_apply_only_to_stub_documents() {
    let d = TempDir::new("applies");
    let src = stub_file(&d.0);
    let saved = d.0.join("kept.hstubdoc");
    // Saving keeps a working folder per document.
    let mut s = engine_shell_with(Config { documents_dir: Some(d.0.join("documents")), ..Config::default() });
    let ids = ["stub.invert", "stub.set_tint", "stub.clear_tint"];
    let enabled = |s: &Shell| ids.map(|id| s.ready(id).is_ok());

    // A test image is the shell's own document, as an opened PNG is.
    s.run(&inv("doc.new_test")).unwrap();
    assert_eq!(enabled(&s), [false; 3]);
    let said = "Invert works on .hstb and .hstubdoc files, not on `Colour chart`";
    assert_eq!(s.ready("stub.invert").unwrap_err().to_string(), said);
    assert_eq!(s.run(&inv("stub.invert")).unwrap_err().to_string(), said);
    let file = "hadal {\n  required_commands {\n    stub = 1\n  }\n}\ncommand \"stub.invert\" {}\n";
    let e = s.run_text(file, None).unwrap_err();
    assert!(e.contains(said), "{e}");
    assert!(s.history().0.is_empty());

    s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    assert_eq!(enabled(&s), [true; 3]);
    s.run(&with("file.save_as", "path", saved.to_str().unwrap())).unwrap();
    s.run(&inv("file.close")).unwrap();
    s.run(&with("file.open", "path", saved.to_str().unwrap())).unwrap();
    assert_eq!(enabled(&s), [true; 3]);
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
    let (mut s, _) = Shell::new(Config::default(), vec![link(StubApp::new(EngineLaunch::Off(why.into())))]);
    let err = s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap_err();
    assert!(err.to_string().contains(&format!("no stub engine: {why}")), "{err}");
    assert!(s.docs().is_empty());
}

/// The in-process stub adapter with two switches: `hang` makes the next request outlive its
/// deadline (the supervisor then restarts the adapter), and while `broken` every adapter that
/// starts reports a port version the host rejects, so restarts run out.
struct Flaky {
    inner: abyss_hadal_adapter_stub::StubEngine,
    hang: Arc<std::sync::atomic::AtomicBool>,
}

impl port_harness::adapter::Handler<abyss_hadal_port_stub::Stub> for Flaky {
    fn hello(&self) -> port_harness::Hello {
        self.inner.hello()
    }
    fn handle(
        &self,
        req: abyss_hadal_port_stub::Request,
        ctx: &port_harness::adapter::RequestCtx<'_, abyss_hadal_port_stub::Stub>,
    ) -> Result<abyss_hadal_port_stub::Reply, port_harness::PortError> {
        if self.hang.swap(false, std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_secs(4));
        }
        self.inner.handle(req, ctx)
    }
}

// Issue #52: once restarts run out the engine is down, says so, keeps its documents open, and
// the next command starts a new adapter and brings every document back.
#[test]
fn a_dead_engine_reports_down_and_recovers_on_the_next_command() {
    use abyss_hadal_core::EngineState;
    use std::sync::atomic::{AtomicBool, Ordering};
    let d = TempDir::new("health");
    let src = stub_file(&d.0);
    let (hang, broken) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (h, b) = (hang.clone(), broken.clone());
    let launch = EngineLaunch::Custom(Arc::new(move || {
        let (h, b) = (h.clone(), b.clone());
        port_harness::supervisor::Launch::InProcess(Arc::new(move || {
            let fake_major = b.load(Ordering::SeqCst).then_some(99);
            Box::new(Flaky { inner: abyss_hadal_adapter_stub::StubEngine::new(false, fake_major), hang: h.clone() })
                as Box<dyn port_harness::adapter::Handler<abyss_hadal_port_stub::Stub>>
        }))
    }));
    let (mut s, _) = Shell::new(Config::default(), vec![link(StubApp::new(launch))]);
    let status = |s: &Shell| s.engines().into_iter().next().unwrap();

    assert_eq!(status(&s).health.state, EngineState::NotStarted);
    assert_eq!(s.run(&inv("app.engine_status")).unwrap(), "stub: not started");
    s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    s.run(&inv("stub.invert")).unwrap();
    let up = status(&s);
    assert_eq!((up.health.state, up.health.restarts, up.out_of_sync), (EngineState::Up, 0, false));
    let line = s.run(&inv("app.engine_status")).unwrap();
    assert!(line.starts_with("stub: up, ") && line.contains("engine"), "{line}");

    // The adapter hangs and every restart is rejected: the edit fails and is rolled back
    // (ADR-016), the document stays open, and the engine reads as down with the reason.
    hang.store(true, Ordering::SeqCst);
    broken.store(true, Ordering::SeqCst);
    let e = s.run(&with("stub.set_tint", "color", "#808080")).unwrap_err().to_string();
    assert!(e.contains("restarts exhausted"), "{e}");
    assert_eq!(s.docs().len(), 1, "the document outlives its engine");
    assert_eq!(state(&s), StubState { invert: true, tint: None });
    let down = status(&s);
    assert_eq!((down.health.state, down.health.restarts, down.out_of_sync), (EngineState::Down, 3, true));
    // The rollback already tried a new adapter, so the reason is that attempt's.
    assert!(down.health.last_loss.as_deref().is_some_and(|w| w.contains("rejected")), "{down:?}");
    // Asking retries the engine, like any command, and answers with the state after that.
    let line = s.run(&inv("app.engine_status")).unwrap();
    assert!(line.starts_with("stub: down, out of sync, 3 restarts; last loss: ") && line.contains("rejected"), "{line}");
    assert_eq!(s.docs().len(), 1, "a document the engine held is not refused when it cannot come back");

    // Mended: the next command starts a new adapter, which reopens the document with its state.
    broken.store(false, Ordering::SeqCst);
    let line = s.run(&inv("app.engine_status")).unwrap();
    assert!(line.starts_with("stub: up, ") && line.contains("last loss: "), "{line}");
    let back = status(&s);
    assert_eq!((back.health.state, back.out_of_sync), (EngineState::Up, false));
    assert!(back.health.restarts >= 3, "restarts count over the session: {back:?}");
    assert_eq!(pixel(&s, 10, 2), [225, 215, 55, 255], "inverted, as the document says");
    s.run(&with("stub.set_tint", "color", "#808080")).unwrap();
    s.run(&inv("history.undo")).unwrap();
    assert_eq!(pixel(&s, 10, 2), [225, 215, 55, 255]);
}

// Issue #57: a document the engine opens with edits already in its state (here: the new adapter
// after the old one is lost) gets them applied on open. Every pixel, on screen and exported, is
// compared with the CPU reference renderer, so a wrong delta order or tint cannot pass.
#[test]
fn a_document_reopened_with_state_matches_the_reference_renderer() {
    use abyss_hadal_port_stub_conformance::{TOLERANCE, reference};
    use std::sync::atomic::{AtomicBool, Ordering};
    let d = TempDir::new("reopen-state");
    // Opaque, so the on-screen pixels compare directly; wider and taller than one tile.
    let mut input = reference::generate(150, 90);
    input.rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px[3] = 255);
    let src = d.0.join("in.hstb");
    std::fs::write(&src, reference::encode(&input)).unwrap();

    let (hang, broken) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (h, b) = (hang.clone(), broken.clone());
    let launch = EngineLaunch::Custom(Arc::new(move || {
        let (h, b) = (h.clone(), b.clone());
        port_harness::supervisor::Launch::InProcess(Arc::new(move || {
            let fake_major = b.load(Ordering::SeqCst).then_some(99);
            Box::new(Flaky { inner: abyss_hadal_adapter_stub::StubEngine::new(false, fake_major), hang: h.clone() })
                as Box<dyn port_harness::adapter::Handler<abyss_hadal_port_stub::Stub>>
        }))
    }));
    let (mut s, _) = Shell::new(Config::default(), vec![link(StubApp::new(launch))]);
    s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    s.run(&inv("stub.invert")).unwrap();
    s.run(&with("stub.set_tint", "color", "#ff8800")).unwrap();

    // Lose the adapter for good: the failed edit rolls back to invert plus tint.
    hang.store(true, Ordering::SeqCst);
    broken.store(true, Ordering::SeqCst);
    s.run(&inv("stub.clear_tint")).unwrap_err();
    let tint = Some(Rgba { r: 0xFF, g: 0x88, b: 0, a: 255 });
    assert_eq!(state(&s), StubState { invert: true, tint });

    // A new adapter holds nothing, so the next command opens the document with both edits set.
    broken.store(false, Ordering::SeqCst);
    let line = s.run(&inv("app.engine_status")).unwrap();
    assert!(line.starts_with("stub: up, "), "{line}");

    let want = reference::render(&input, &abyss_hadal_port_stub::StubState { invert: true, tint: Some([0xFF, 0x88, 0x00]) });
    let shown: Vec<u8> = (0..input.height).flat_map(|y| (0..input.width).map(move |x| (x, y))).flat_map(|(x, y)| pixel(&s, x, y)).collect();
    reference::within(&shown, &want.rgba, want.width, TOLERANCE).unwrap_or_else(|e| panic!("on screen: {e}"));
    let out = d.0.join("out.hstb");
    s.run(&with("file.export", "path", out.to_str().unwrap())).unwrap();
    let got = reference::decode(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!((got.width, got.height), (want.width, want.height));
    reference::within(&got.rgba, &want.rgba, want.width, TOLERANCE).unwrap_or_else(|e| panic!("exported: {e}"));
}

/// Issue #46: a caller learns the document, the bytes written and which engine wrote them,
/// without reading the message.
#[test]
fn a_structured_reply_names_the_document_the_export_and_its_engine() {
    let d = TempDir::new("reply");
    stub_file(&d.0);
    let mut s = engine_shell();
    let text = r#"
hadal {
  required_commands {
    hadal = 1
    stub  = 1
  }
}
command "file.open" {
  path = "in.hstb"
}
command "file.export" {
  path = "out.hstb"
}
command "stub.invert" {}
"#;
    let reply = s.run_reply(text, Some(&d.0));
    assert!(reply.ok, "{reply:?}");
    let doc = s.active_doc().unwrap().id().0;
    assert!(reply.results.iter().all(|r| r.doc == Some(doc)), "{reply:?}");
    let out = reply.results[1].exported.as_ref().expect("the export");
    assert_eq!(out.path, d.0.join("out.hstb").display().to_string());
    assert_eq!((out.bytes, out.port.as_str()), (std::fs::metadata(d.0.join("out.hstb")).unwrap().len(), "stub"));
    assert_eq!(out.engine, s.engines()[0].health.version);
    assert!(out.engine.is_some());
    assert!(reply.results[0].exported.is_none() && reply.results[2].exported.is_none(), "only the export has a file: {reply:?}");
}

#[test]
fn asking_for_engine_versions_starts_the_engine_or_says_why_not() {
    let s = engine_shell();
    assert_eq!(s.engines()[0].health.version, None, "engines start on first use");
    let versions = s.engine_versions();
    assert_eq!(versions.len(), 1);
    assert_eq!((versions[0].0, versions[0].1.clone().ok()), ("stub", s.engines()[0].health.version.clone()));
    assert!(versions[0].1.is_ok(), "{versions:?}");

    let (s, _) = Shell::new(Config::default(), vec![link(StubApp::new(EngineLaunch::Off("not here".into())))]);
    assert!(s.engine_versions()[0].1.as_ref().unwrap_err().contains("not here"));
}

/// The in-process stub adapter, watched and bent for the tile path (ADR-029).
#[derive(Clone, Default)]
struct Tiles {
    /// Every tile rendered, in the order the adapter got them.
    rendered: Arc<std::sync::Mutex<Vec<(u32, u32)>>>,
    /// Reported as an edit's dirty rects instead of the whole image.
    dirty: Option<Vec<[u32; 4]>>,
    /// Fails the next render.
    fail: Arc<std::sync::atomic::AtomicBool>,
    /// Makes each render wait (up to a second) until another runs beside it, and counts those
    /// that saw one.
    meet: Option<Arc<Meet>>,
}

#[derive(Default)]
struct Meet {
    /// Renders running now, and renders that ran beside another.
    now: std::sync::Mutex<(u32, u32)>,
    changed: std::sync::Condvar,
}

impl Meet {
    fn wait(&self) {
        let mut n = self.now.lock().unwrap();
        n.0 += 1;
        if n.0 >= 2 {
            n.1 += 1;
            self.changed.notify_all();
        } else {
            let met = n.1;
            n = self.changed.wait_timeout_while(n, std::time::Duration::from_secs(1), |n| n.1 == met).unwrap().0;
        }
        n.0 -= 1;
    }
}

struct Watched {
    inner: abyss_hadal_adapter_stub::StubEngine,
    tiles: Tiles,
}

impl port_harness::adapter::Handler<abyss_hadal_port_stub::Stub> for Watched {
    fn hello(&self) -> port_harness::Hello {
        self.inner.hello()
    }
    fn handle(
        &self,
        req: abyss_hadal_port_stub::Request,
        ctx: &port_harness::adapter::RequestCtx<'_, abyss_hadal_port_stub::Stub>,
    ) -> Result<abyss_hadal_port_stub::Reply, port_harness::PortError> {
        use abyss_hadal_port_stub::{Reply, Request};
        if let Request::RenderTile { tx, ty, .. } = req {
            self.tiles.rendered.lock().unwrap().push((tx, ty));
            if self.tiles.fail.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Err(port_harness::PortError::EngineError("render failed on purpose".into()));
            }
            if let Some(m) = &self.tiles.meet {
                m.wait();
            }
        }
        match (self.inner.handle(req, ctx)?, &self.tiles.dirty) {
            (Reply::Applied { .. }, Some(dirty)) => Ok(Reply::Applied { dirty: dirty.clone() }),
            (reply, _) => Ok(reply),
        }
    }
}

/// A shell on `tiles`' adapter with a 4x1 tile image open, red 30 throughout.
fn watched_shell(dir: &Path, tiles: &Tiles) -> Shell {
    let (w, h) = (4 * abyss_hadal_port_stub::TILE, 5);
    let src = dir.join("wide.hstb");
    abyss_hadal_adapter_stub::write_stub_file(&src, w, h, &[30, 40, 200, 255].repeat((w * h) as usize)).unwrap();
    let tiles = tiles.clone();
    let launch = EngineLaunch::Custom(Arc::new(move || {
        let tiles = tiles.clone();
        port_harness::supervisor::Launch::InProcess(Arc::new(move || {
            Box::new(Watched { inner: abyss_hadal_adapter_stub::StubEngine::new(false, None), tiles: tiles.clone() })
                as Box<dyn port_harness::adapter::Handler<abyss_hadal_port_stub::Stub>>
        }))
    }));
    let (mut s, _) = Shell::new(Config::default(), vec![link(StubApp::new(launch))]);
    s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    s
}

#[test]
fn an_edit_renders_only_the_dirty_tiles_into_the_same_image() {
    let d = TempDir::new("dirty");
    let tiles = Tiles { dirty: Some(vec![[260, 0, 270, 5]]), ..Tiles::default() };
    let mut s = watched_shell(&d.0, &tiles);
    let image = |s: &Shell| s.active_doc().unwrap().image().unwrap().clone();
    let before = image(&s);
    assert_eq!(std::mem::take(&mut *tiles.rendered.lock().unwrap()).len(), 4, "open renders every tile once");

    s.run(&inv("stub.invert")).unwrap();
    assert_eq!(*tiles.rendered.lock().unwrap(), [(1, 0)]);
    let after = image(&s);
    assert_eq!(after.id, before.id, "the canvas keeps its other tiles");
    assert_ne!(after, before);
    let red = |i: &abyss_hadal_core::Image| [0, 1, 2, 3].map(|tx| i.pyramid.pixel(0, tx * 256 + 10, 2)[0]);
    assert_eq!((red(&before), red(&after)), ([30; 4], [30, 225, 30, 30]));
}

#[test]
fn renders_run_side_by_side() {
    let d = TempDir::new("pipelined");
    let tiles = Tiles { meet: Some(Arc::default()), ..Tiles::default() };
    watched_shell(&d.0, &tiles);
    assert!(tiles.meet.unwrap().now.lock().unwrap().1 > 0, "no two renders overlapped");
}

/// The GUI keeps an edit whose engine work failed (ADR-016). The engine then holds the edit but
/// the screen does not, and the next command must render it.
#[test]
fn a_failed_render_is_made_good_by_the_next_command() {
    let d = TempDir::new("render-fails");
    let tiles = Tiles::default();
    let mut s = watched_shell(&d.0, &tiles);
    tiles.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let (r, mut jobs) = s.submit(&inv("stub.invert"));
    r.unwrap();
    let mut failures = vec![];
    while let Some(job) = jobs.pop() {
        let (r, more) = s.finish(job.run());
        failures.extend(r.err().map(|e| e.to_string()));
        jobs.extend(more);
    }
    assert!(failures.len() == 1 && failures[0].contains("render failed on purpose"), "{failures:?}");
    assert_eq!(pixel(&s, 10, 2)[0], 30, "all or nothing: the old pixels stay");
    assert!(state(&s).invert);
    s.run(&inv("app.engine_status")).unwrap();
    assert_eq!([10, 300, 1000].map(|x| pixel(&s, x, 2)[0]), [225; 3]);
}
