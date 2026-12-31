// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Documents saved with their history, and edits recovered after the process is killed (#67).

use abyss_hadal_app::link;
use abyss_hadal_core::{Config, Document, Invocation, Shell, Value};
use abyss_hadal_stub::{EngineLaunch, StubApp, StubState};
use design_tokens::Rgba;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("hadal-saving-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    /// Working folders of open documents.
    fn working(&self) -> usize {
        std::fs::read_dir(self.at("state")).map_or(0, |d| d.flatten().filter(|e| e.path().is_dir()).count())
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn engine() -> EngineLaunch {
    EngineLaunch::Custom(Arc::new(|| {
        port_harness::supervisor::Launch::InProcess(Arc::new(|| {
            Box::new(abyss_hadal_adapter_stub::StubEngine::new(false, None))
                as Box<dyn port_harness::adapter::Handler<abyss_hadal_port_stub::Stub>>
        }))
    }))
}

fn shell_with(dir: &Path, launch: EngineLaunch) -> Shell {
    let config = Config { documents_dir: Some(dir.join("state")), journal: true, ..Config::default() };
    let (s, warning) = Shell::new(config, vec![link(StubApp::new(launch))]);
    assert_eq!(warning, None);
    s
}

/// A shell that journals, as the GUI's does.
fn shell(dir: &Path) -> Shell {
    shell_with(dir, engine())
}

fn inv(id: &str) -> Invocation {
    Invocation::new(id)
}
fn path(id: &str, p: &Path) -> Invocation {
    inv(id).arg("path", Value::Text(p.to_str().unwrap().into()))
}
fn tint(c: &str) -> Invocation {
    inv("stub.set_tint").arg("color", Value::Text(c.into()))
}

/// One tile, all `px`.
fn stub_file(p: &Path, px: [u8; 4]) {
    abyss_hadal_adapter_stub::write_stub_file(p, 4, 4, &px.repeat(16)).unwrap();
}

fn pixel(s: &Shell) -> [u8; 4] {
    s.active_doc().unwrap().image().expect("engine pixels").pyramid.pixel(0, 1, 1)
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
fn history(s: &Shell) -> (Vec<Invocation>, Vec<Invocation>) {
    let (done, undone) = s.history();
    (done.iter().map(|e| e.invocation.clone()).collect(), undone.iter().map(|e| e.invocation.clone()).collect())
}
fn unsaved(s: &Shell) -> bool {
    s.unsaved(s.active_doc().unwrap().id())
}
fn run(s: &mut Shell, commands: &[Invocation]) {
    for c in commands {
        s.run(c).unwrap_or_else(|e| panic!("{c:?}: {e}"));
    }
}

#[test]
fn a_saved_document_reopens_with_undo_and_redo_intact() {
    let d = Dir::new("reopen");
    let (src, doc) = (d.at("in.hstb"), d.at("out/edited.hstubdoc"));
    stub_file(&src, [30, 40, 200, 255]);
    let original = std::fs::read(&src).unwrap();
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &src)]);
    assert!(!unsaved(&s));
    assert!(s.run(&inv("file.save")).unwrap_err().to_string().contains("file.save_as"));
    run(&mut s, &[inv("stub.invert"), tint("#808080"), inv("stub.clear_tint"), inv("history.undo"), inv("history.undo")]);
    assert!(unsaved(&s));
    // Without its extension: added. Another one: refused, so no other file is ever replaced.
    assert!(s.run(&path("file.save_as", &src)).unwrap_err().to_string().contains(".hstubdoc"));
    run(&mut s, &[path("file.save_as", &doc.with_extension(""))]);
    assert_eq!(std::fs::read(&src).unwrap(), original, "the original stays as it is");
    let open = s.active_doc().unwrap();
    assert_eq!((open.name(), open.file(), unsaved(&s)), ("edited.hstubdoc", Some(doc.as_path()), false));

    // The tab is the saved document now: the original can go, and edits still reach the engine.
    std::fs::remove_file(&src).unwrap();
    let edited = pixel(&s);
    run(&mut s, &[inv("stub.invert")]);
    assert_eq!(pixel(&s), [30, 40, 200, 255]);
    run(&mut s, &[inv("history.undo")]);
    assert!(!unsaved(&s), "undone back to what was saved");
    // That edit cleared the redo list, so make it again before saving.
    run(&mut s, &[tint("#808080"), inv("stub.clear_tint"), inv("history.undo"), inv("history.undo"), inv("file.save")]);
    let before = history(&s);
    assert_eq!((before.0.len(), before.1.len()), (1, 2));
    run(&mut s, &[inv("file.close")]);

    let mut s = shell(&d.0);
    assert!(s.recoveries().is_empty());
    run(&mut s, &[path("file.open", &doc)]);
    assert_eq!((history(&s), pixel(&s), unsaved(&s)), (before, edited, false));
    run(&mut s, &[inv("history.redo")]);
    assert_eq!(state(&s).tint.unwrap().hex(), "#808080");
    run(&mut s, &[inv("history.undo"), inv("history.undo")]);
    assert_eq!((pixel(&s), state(&s)), ([30, 40, 200, 255], StubState::default()));
    assert_eq!(d.working(), 1);
    run(&mut s, &[inv("app.quit")]);
    drop(s);
    assert_eq!(d.working(), 0, "nothing stays behind");
}

/// Not a test: the process `a_killed_shell_gives_back_every_edit` kills.
#[test]
#[ignore = "child process of the kill test"]
fn killed_sleeper() {
    let Some(dir) = std::env::var_os("HADAL_SAVING_DIR").map(PathBuf::from) else { return };
    let mut s = shell(&dir);
    run(&mut s, &[path("file.open", &dir.join("a.hstb")), inv("stub.invert"), tint("#808080"), tint("#102030"), inv("history.undo")]);
    run(
        &mut s,
        &[path("file.open", &dir.join("b.hstb")), tint("#445566"), path("file.save_as", &dir.join("b.hstubdoc")), inv("stub.invert")],
    );
    run(&mut s, &[path("file.open", &dir.join("clean.hstb"))]);
    std::fs::write(dir.join("ready"), b"").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(60));
}

#[test]
fn a_killed_shell_gives_back_every_edit() {
    let d = Dir::new("kill");
    for f in ["a.hstb", "b.hstb", "clean.hstb"] {
        stub_file(&d.at(f), [30, 40, 200, 255]);
    }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "killed_sleeper", "--ignored"])
        .env("HADAL_SAVING_DIR", &d.0)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while !d.at("ready").exists() {
        assert!(child.try_wait().unwrap().is_none() && started.elapsed().as_secs() < 30, "the child did not get there");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(shell(&d.0).recoveries().is_empty(), "the child still has them open");
    child.kill().unwrap();
    child.wait().unwrap();

    let check = |s: &Shell| {
        let docs: Vec<_> = s.docs().iter().collect();
        assert_eq!(docs.iter().map(|d| d.name()).collect::<Vec<_>>(), ["a.hstb", "b.hstubdoc"]);
        let states: Vec<_> = docs.iter().map(|d| state_of(d)).collect();
        assert_eq!(
            states.iter().map(|s| (s.invert, s.tint.unwrap().hex())).collect::<Vec<_>>(),
            [(true, "#808080".to_string()), (true, "#445566".to_string())]
        );
        assert!(docs.iter().all(|d| s.unsaved(d.id())));
    };
    // No engine: recovering fails and loses nothing.
    let mut s = shell_with(&d.0, EngineLaunch::Off("broken".into()));
    assert!(s.run(&inv("doc.recover")).is_err());
    drop(s);

    let mut s = shell(&d.0);
    assert_eq!(s.recoveries().iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["a.hstb", "b.hstubdoc"]);
    assert_eq!(s.run(&inv("doc.recover")).unwrap(), "Recovered a.hstb, b.hstubdoc");
    check(&s);
    // Dropped without quitting, as after another crash: still there.
    drop(s);
    let mut s = shell(&d.0);
    run(&mut s, &[inv("doc.recover")]);
    check(&s);
    assert!(s.recoveries().is_empty());
    assert_eq!(s.run(&inv("doc.recover")).unwrap_err().to_string(), "nothing to recover");

    // Redo comes back too, and saving goes to the document it came from.
    run(&mut s, &[inv("doc.select").arg("index", Value::Int(0)), inv("history.redo")]);
    assert_eq!(state(&s).tint.unwrap().hex(), "#102030");
    run(&mut s, &[inv("doc.select").arg("index", Value::Int(1)), inv("file.save"), inv("app.quit")]);
    drop(s);
    assert_eq!(d.working(), 0);
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &d.at("b.hstubdoc"))]);
    assert!(state(&s).invert && history(&s).0.len() == 2);
}

#[test]
fn a_changed_source_is_never_paired_with_old_edits() {
    let d = Dir::new("changed");
    let src = d.at("in.hstb");
    stub_file(&src, [30, 40, 200, 255]);
    let bytes = std::fs::read(&src).unwrap();
    let modified = src.metadata().unwrap().modified().unwrap();
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &src), inv("stub.invert")]);
    std::fs::write(&src, [&bytes[..], b"more"].concat()).unwrap();
    let e = s.run(&path("file.save_as", &d.at("x"))).unwrap_err().to_string();
    assert!(e.contains("changed on disk"), "{e}");
    assert!(!d.at("x.hstubdoc").exists() && unsaved(&s));
    drop(s);

    let mut s = shell(&d.0);
    let e = s.run(&inv("doc.recover")).unwrap_err().to_string();
    assert!(e.contains("changed since"), "{e}");
    assert_eq!(s.recoveries().len(), 1, "kept");
    // The file as it was: the edits fit again.
    std::fs::write(&src, bytes).unwrap();
    std::fs::File::options().write(true).open(&src).unwrap().set_modified(modified).unwrap();
    run(&mut s, &[inv("doc.recover")]);
    assert!(state(&s).invert);
    drop(s);
    let mut s = shell(&d.0);
    run(&mut s, &[inv("doc.discard_recovery")]);
    assert_eq!((s.recoveries().len(), d.working()), (0, 0));
}

/// The GUI does not wait for a save, so an edit can land while one runs.
#[test]
fn an_edit_during_a_save_stays_unsaved_and_journalled() {
    let d = Dir::new("during");
    stub_file(&d.at("in.hstb"), [30, 40, 200, 255]);
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &d.at("in.hstb")), inv("stub.invert")]);
    let (r, jobs) = s.submit(&path("file.save_as", &d.at("x")));
    r.unwrap();
    assert!(s.submit(&path("file.save_as", &d.at("y"))).0.unwrap_err().to_string().contains("still saving"));
    let mut waiting: Vec<_> = s.submit(&tint("#808080")).1;
    waiting.extend(jobs);
    while let Some(j) = waiting.pop() {
        let (r, more) = s.finish(j.run());
        r.unwrap();
        waiting.extend(more);
    }
    assert!(unsaved(&s) && s.active_doc().unwrap().file().is_some());
    drop(s);
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &d.at("x.hstubdoc"))]);
    assert_eq!(history(&s).0.len(), 1, "the file holds the document as it was when save ran");
    run(&mut s, &[inv("file.close"), inv("doc.recover")]);
    assert_eq!((history(&s).0.len(), s.active_doc().unwrap().file()), (2, Some(d.at("x.hstubdoc").as_path())));
}

/// The copy that later saves replace must not take over the original's read-only flag.
#[test]
fn a_read_only_original_can_be_saved_again_and_again() {
    let d = Dir::new("read-only");
    let src = d.at("in.hstb");
    stub_file(&src, [30, 40, 200, 255]);
    let mut p = src.metadata().unwrap().permissions();
    p.set_readonly(true);
    std::fs::set_permissions(&src, p).unwrap();
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &src), inv("stub.invert"), path("file.save_as", &d.at("x")), tint("#808080"), inv("file.save")]);
    run(&mut s, &[path("file.save_as", &d.at("y")), inv("app.quit")]);
    drop(s);
    assert_eq!(d.working(), 0);
}

/// A save job that is dropped, or dies, before it reports back.
#[test]
fn a_lost_save_does_not_block_the_next_one() {
    let d = Dir::new("lost");
    stub_file(&d.at("in.hstb"), [30, 40, 200, 255]);
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &d.at("in.hstb")), inv("stub.invert")]);
    let (r, jobs) = s.submit(&path("file.save_as", &d.at("x")));
    r.unwrap();
    drop(jobs);
    assert!(unsaved(&s));
    run(&mut s, &[path("file.save_as", &d.at("x"))]);
    assert!(!unsaved(&s));
}

#[test]
fn a_recipe_that_fails_half_way_leaves_nothing_in_the_journal() {
    let d = Dir::new("rollback");
    stub_file(&d.at("in.hstb"), [30, 40, 200, 255]);
    let recipe = "hadal {\n required_commands {\n stub = 1\n }\n}\nrecipe {\n format = 2\n}\ncommand \"stub.invert\" {}\ncommand \"stub.set_tint\" {\n color = \"#000000\"\n}\n";
    std::fs::write(d.at("r.hcl"), recipe).unwrap();
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &d.at("in.hstb")), tint("#808080"), path("recipe.apply", &d.at("r.hcl")), inv("history.undo")]);
    let before = history(&s);
    assert_eq!((before.0.len(), before.1.len()), (2, 1));
    drop(s);
    let mut s = shell(&d.0);
    run(&mut s, &[inv("doc.recover")]);
    assert_eq!(history(&s), before);
}

#[test]
fn files_that_are_not_sound_documents_are_refused() {
    let d = Dir::new("bad");
    stub_file(&d.at("in.hstb"), [30, 40, 200, 255]);
    let good = d.at("good.hstubdoc");
    let mut s = shell(&d.0);
    run(&mut s, &[path("file.open", &d.at("in.hstb")), inv("stub.invert"), path("file.save_as", &good), inv("file.close")]);
    let bytes = std::fs::read(&good).unwrap();
    let text = |from: &str, to: &str| {
        assert_eq!(from.len(), to.len());
        let i = bytes.windows(from.len()).position(|w| w == from.as_bytes()).unwrap_or_else(|| panic!("no {from:?}"));
        [&bytes[..i], to.as_bytes(), &bytes[i + from.len()..]].concat()
    };
    let cases = [
        (b"HSTB, not a zip".to_vec(), "not a Hadal document"),
        (bytes[..bytes.len() / 2].to_vec(), "not a Hadal document"),
        // The archive's checksums catch a changed byte.
        (text("stub.invert", "stub.invent"), "history.hcl"),
    ];
    for (bytes, want) in cases {
        std::fs::write(d.at("bad.hstubdoc"), bytes).unwrap();
        let e = s.run(&path("file.open", &d.at("bad.hstubdoc"))).unwrap_err().to_string();
        assert!(e.contains(want) && e.contains("bad.hstubdoc"), "{e}");
        assert!(s.docs().is_empty());
    }
    assert_eq!(d.working(), 0);
}
