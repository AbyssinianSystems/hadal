// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Hadal makes of an app's program that crashes, hangs, is killed or was changed.

use abyss_hadal_app::program::{AppProgram, Limits, MANIFEST_EXT, PREFIX, app, find, manifest_path};
use abyss_hadal_app::{
    DocAt, DocId, DocState, EngineRequest, EngineState, ExportOptions, Fill, ImageData, Images, Invocation, Link, Revision, Synced, Value,
};
use abyss_hadal_app_conformance::process::{is_running, kill, wait_until};
use abyss_hadal_core::{Config, Shell};
use abyss_hadal_port_image::EncodeSpec;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const PROBE: &str = env!("CARGO_BIN_EXE_app-probe");
const PORT: &str = "levels";
const LONG: Duration = Duration::from_secs(60);
/// More than the usual, for a computer that is busy with other tests.
const LIMITS: Limits = Limits { start: Duration::from_secs(30), answer: Duration::from_secs(20) };
/// For the tests that wait for it to pass.
const SHORT: Limits = Limits { answer: Duration::from_secs(2), ..LIMITS };

struct Test {
    app: Arc<AppProgram>,
    dir: TempDir,
}

impl Test {
    /// With documents 1 and 2 open.
    fn new() -> Test {
        Test::within(LIMITS)
    }

    fn within(limits: Limits) -> Test {
        Test::with_images(limits, None)
    }

    fn with_images(limits: Limits, images: Option<Arc<dyn Images>>) -> Test {
        let (app, dir) = (app(Path::new(PROBE), "0.9.0", limits, images).unwrap(), tempfile::tempdir().unwrap());
        for id in [1, 2] {
            std::fs::write(dir.path().join(format!("{id}.probe")), "").unwrap();
        }
        let t = Test { app, dir };
        assert_eq!(t.app.pid(), None, "nothing needed it yet");
        for id in [1, 2] {
            t.app.open(DocId(id), &t.source(id)).unwrap();
        }
        t
    }

    fn source(&self, id: u64) -> PathBuf {
        self.dir.path().join(format!("{id}.probe"))
    }

    fn run(&self, id: u64, command: &str) -> Result<DocState, String> {
        self.with(id, command, None)
    }

    fn with(&self, id: u64, command: &str, file: Option<&Path>) -> Result<DocState, String> {
        let m = self.app.manifest();
        let args = file.map(|f| ("file".to_string(), Value::Text(f.to_str().unwrap().into())));
        let spec = &m.commands.iter().find(|c| c.spec.id == command).unwrap().spec;
        self.app.run(DocId(id), command, &spec.validate(&args.into_iter().collect()).unwrap())
    }

    fn at(&self, docs: &[(u64, Revision)]) -> Vec<DocAt> {
        let at = |(id, revision): &(u64, Revision)| DocAt {
            id: DocId(*id),
            revision: *revision,
            source: self.source(*id),
            name: format!("{id}.probe"),
            kept: None,
            stroke: None,
        };
        docs.iter().map(at).collect()
    }

    fn ask(&self, docs: &[(u64, Revision)]) -> Receiver<Synced> {
        let (reply, answer) = channel();
        self.app.engine(PORT, EngineRequest::Sync { docs: self.at(docs), list: false, reply });
        answer
    }

    fn sync(&self, docs: &[(u64, Revision)]) -> Synced {
        self.ask(docs).recv_timeout(LONG).unwrap()
    }

    fn export(&self, doc: (u64, Revision), to: &Path) -> Receiver<Synced> {
        let (reply, answer) = channel();
        let (docs, path, options) = (self.at(&[doc]), to.into(), ExportOptions::default());
        self.app.engine(PORT, EngineRequest::Export { docs, doc: DocId(doc.0), path, options, reply });
        answer
    }

    fn kill(&self) {
        let pid = self.app.pid().unwrap();
        kill(pid);
        assert!(wait_until(LONG, || self.app.health(PORT).state == EngineState::Down), "Hadal did not notice");
    }
}

fn level(s: &DocState) -> &str {
    s.shown.summary.strip_prefix("level=").unwrap()
}

/// The grey of each document.
fn greys(s: &Synced) -> Vec<(u64, u8)> {
    assert_eq!(s.synced, Ok(()));
    s.pixels.iter().map(|p| (p.doc.0, p.pyramid.pixel(0, 0, 0)[0])).collect()
}

#[test]
fn a_crash_costs_one_command_and_nothing_else() {
    let t = Test::new();
    t.run(1, "probe.up").unwrap();
    let two = t.run(2, "probe.up").unwrap();
    let first = t.app.pid();
    let why = t.run(1, "probe.crash").unwrap_err();
    assert!(why.starts_with("Probe stopped working (it ended") && why.ends_with("The document is as it was before."), "{why}");
    assert_eq!(t.app.health(PORT).last_loss.as_deref(), why.strip_suffix(". The document is as it was before."));
    // It is there again, with the edits from before.
    let one = t.run(1, "probe.up").unwrap();
    assert_eq!(level(&one), "2");
    assert_ne!(t.app.pid(), first);
    let done = t.sync(&[(1, one.revision), (2, two.revision)]);
    assert_eq!(greys(&done), [(1, 2), (2, 1)]);
    assert_eq!(done.notices, vec!["Probe stopped working, so Hadal started it again. Your edits are back."; done.notices.len()]);
    assert!(!done.notices.is_empty());
    assert!(t.sync(&[(1, one.revision)]).notices.is_empty(), "said once");
}

#[test]
fn a_command_gets_a_second_chance() {
    let t = Test::new();
    t.run(1, "probe.up").unwrap();
    let once = t.dir.path().join("once");
    std::fs::write(&once, "once").unwrap();
    assert_eq!(level(&t.with(1, "probe.crash_if", Some(&once)).unwrap()), "2");
    assert!(!once.exists() && t.app.health(PORT).restarts == 1, "it crashed the first time");
}

#[test]
fn a_program_that_hangs_is_ended_after_a_while() {
    let t = Test::within(SHORT);
    let one = t.run(1, "probe.up").unwrap();
    let pid = t.app.pid().unwrap();
    let begin = Instant::now();
    let why = t.run(1, "probe.hang").unwrap_err();
    assert!(begin.elapsed() < SHORT.answer * 3, "it took {:?}", begin.elapsed());
    assert!(why.contains("did not answer for 2 s"), "{why}");
    assert!(!is_running(pid));
    assert_eq!(greys(&t.sync(&[(1, one.revision)])), [(1, 1)]);
    assert_eq!(level(&t.run(1, "probe.up").unwrap()), "2");
}

/// Nothing is asked of it but an engine's work, and it hangs all the same.
#[cfg(unix)]
#[test]
fn a_program_that_stands_still_does_not_hold_up_an_engine_for_ever() {
    let t = Test::within(SHORT);
    let one = t.run(1, "probe.up").unwrap();
    let pid = t.app.pid().unwrap();
    let stopped = std::process::Command::new("kill").args(["-s", "STOP", &pid.to_string()]).status().unwrap();
    assert!(stopped.success());
    assert_eq!(greys(&t.sync(&[(1, one.revision)])), [(1, 1)]);
    assert!(!is_running(pid));
}

#[test]
fn a_program_that_is_killed_comes_back_with_every_state() {
    let t = Test::new();
    let up = t.run(1, "probe.up").unwrap();
    let looked = t.run(1, "probe.look").unwrap();
    let undone = t.run(1, "probe.up").unwrap();
    // An export of a state that undo has left, and one of a document that is closed.
    let two = t.run(2, "probe.up").unwrap();
    let hold = t.app.hold(&[(DocId(1), undone.revision), (DocId(2), two.revision)]);
    assert_eq!(level(&t.app.restore(DocId(1), looked.revision).unwrap()), "101");
    t.app.close(DocId(2));
    t.kill();
    let (a, b) = (t.dir.path().join("a.txt"), t.dir.path().join("b.txt"));
    for (doc, path) in [((1, undone.revision), &a), ((2, two.revision), &b)] {
        assert!(matches!(t.export(doc, path).recv_timeout(LONG).unwrap().export, Some(Ok(_))));
    }
    assert_eq!((text_in(&a), text_in(&b)), ("102".into(), "1".into()));
    t.app.release(hold);
    let again = t.run(1, "probe.up").unwrap();
    assert_eq!(level(&again), "102");
    assert_eq!(greys(&t.sync(&[(1, again.revision)])), [(1, 102)]);
    // The state before `look` was never one of undo's, but the first one is.
    assert!(t.app.restore(DocId(1), up.revision).is_err());
    assert_eq!(level(&t.app.restore(DocId(1), looked.revision).unwrap()), "101");
}

fn text_in(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// The answers come in the order of the requests, each for its own state, whichever process gives them.
#[test]
fn requests_on_their_way_survive() {
    let t = Test::new();
    let states: Vec<_> = (0..20).map(|_| t.run(1, "probe.up").unwrap().revision).collect();
    let waiting: Vec<_> = states
        .iter()
        .enumerate()
        .map(|(i, r)| {
            if i == 10 {
                kill(t.app.pid().unwrap());
            }
            t.ask(&[(1, *r)])
        })
        .collect();
    t.app.restore(DocId(1), states[0]).unwrap();
    for (i, answer) in waiting.iter().enumerate() {
        assert_eq!(greys(&answer.recv_timeout(LONG).unwrap()), [(1, i as u8 + 1)]);
    }
}

#[test]
fn a_document_that_cannot_come_back_is_given_up_and_undo_brings_it_back() {
    let t = Test::new();
    let two = t.run(2, "probe.up").unwrap();
    let before = t.run(1, "probe.up").unwrap();
    let after = t.with(1, "probe.crash_later", Some(&t.dir.path().join("once"))).unwrap();
    assert_eq!(level(&after), "51");
    t.kill();
    // The other one is as it was.
    let done = t.sync(&[(1, after.revision), (2, two.revision)]);
    assert_eq!(greys(&done), [(2, 1)]);
    assert!(done.refused.is_empty() && done.notices[0].contains("could not bring this document back"), "{:?}", done.notices);
    assert_eq!(level(&t.run(2, "probe.up").unwrap()), "2");
    for why in [t.run(1, "probe.up").unwrap_err(), t.app.check(DocId(1), "probe.up").unwrap_err()] {
        assert!(why.contains("Undo the last edit"), "{why}");
    }
    assert_eq!(level(&t.app.restore(DocId(1), before.revision).unwrap()), "1");
    t.app.check(DocId(1), "probe.up").unwrap();
    assert_eq!(level(&t.run(1, "probe.up").unwrap()), "2");
}

/// The processes that died on the way had given numbers to the held states, and the next one gives them again.
#[test]
fn releasing_one_state_keeps_the_others_after_a_crash_on_the_way_back() {
    let t = Test::new();
    let first = t.run(1, "probe.up").unwrap();
    let left = t.run(1, "probe.up").unwrap();
    let hold_left = t.app.hold(&[(DocId(1), left.revision)]);
    t.app.restore(DocId(1), first.revision).unwrap();
    let other = t.run(1, "probe.up").unwrap();
    let hold_other = t.app.hold(&[(DocId(1), other.revision)]);
    t.with(1, "probe.crash_later", Some(&t.dir.path().join("once"))).unwrap();
    t.kill();
    t.run(2, "probe.up").unwrap();
    t.app.release(hold_other);
    let out = t.dir.path().join("out.txt");
    let done = t.export((1, left.revision), &out).recv_timeout(LONG).unwrap();
    assert!(matches!(done.export, Some(Ok(_))), "{:?} {:?}", done.synced, done.export);
    assert_eq!(text_in(&out), "2");
    t.app.release(hold_left);
}

#[test]
fn undo_works_while_the_program_is_gone() {
    let t = Test::new();
    let before = t.run(1, "probe.up").unwrap();
    t.with(1, "probe.crash_later", Some(&t.dir.path().join("once"))).unwrap();
    t.kill();
    // The state that would crash it again is never shown to the new one.
    assert_eq!(level(&t.app.restore(DocId(1), before.revision).unwrap()), "1");
    assert_eq!(t.app.health(PORT).restarts, 1);
}

#[test]
fn an_engine_that_takes_its_program_down_is_tried_again() {
    let t = Test::new();
    let trap = t.dir.path().join("trap");
    std::fs::write(&trap, "once").unwrap();
    let one = t.with(1, "probe.trap", Some(&trap)).unwrap();
    assert_eq!(greys(&t.sync(&[(1, one.revision)])), [(1, 1)]);
    // And given up if that does not help.
    std::fs::write(&trap, "").unwrap();
    let done = t.sync(&[(1, one.revision)]);
    assert!(done.synced.unwrap_err().contains("Probe stopped working"));
    assert!(done.refused.is_empty());
    std::fs::remove_file(&trap).unwrap();
    assert_eq!(greys(&t.sync(&[(1, one.revision)])), [(1, 1)]);
}

/// Hadal closes a document that an engine refuses, with its history.
#[test]
fn a_document_whose_file_has_gone_since_is_not_refused() {
    let t = Test::new();
    let one = t.run(1, "probe.up").unwrap();
    assert_eq!(greys(&t.sync(&[(1, one.revision)])), [(1, 1)]);
    std::fs::remove_file(t.source(1)).unwrap();
    std::fs::remove_file(t.source(2)).unwrap();
    t.kill();
    let done = t.sync(&[(1, one.revision)]);
    assert_eq!((done.synced, done.refused), (Err("the file is not there".into()), vec![]));
    let two = t.run(2, "probe.up").unwrap();
    assert_eq!(t.sync(&[(2, two.revision)]).refused, [DocId(2)], "it never opened");
}

#[test]
fn a_program_that_was_ended_stays_so() {
    let t = Test::new();
    let one = t.run(1, "probe.up").unwrap();
    let pid = t.app.pid().unwrap();
    let last = t.ask(&[(1, one.revision)]);
    t.app.stop();
    assert!(!is_running(pid));
    assert_eq!(greys(&last.recv().unwrap()), [(1, 1)], "it finished its work first");
    assert!(t.run(1, "probe.up").is_err() && t.ask(&[(1, one.revision)]).recv().is_err());
    assert_eq!(t.app.pid(), None);
}

/// A folder with a copy of the probe as an app's program.
fn installed(dir: &Path) -> PathBuf {
    let program = dir.join(format!("{PREFIX}probe{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(PROBE, &program).unwrap();
    program
}

#[test]
fn apps_are_found_by_their_programs() {
    let dir = tempfile::tempdir().unwrap();
    let program = installed(dir.path());
    let broken = dir.path().join(format!("{PREFIX}broken{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(broken, "not a program").unwrap();
    std::fs::write(dir.path().join(format!("{PREFIX}probe.d")), "").unwrap();
    let ids = |found: &(Vec<Arc<dyn Link>>, Vec<String>)| found.0.iter().map(|a| a.manifest().id).collect::<Vec<_>>();
    let found = find(dir.path(), "0.9.0", None);
    assert_eq!(ids(&found), ["probe"]);
    assert!(found.1.len() == 1 && found.1[0].contains("hadal-app-broken"), "{:?}", found.1);

    // A manifest that cannot be read is a problem, and the program is not asked: it may be broken on purpose.
    let manifest = manifest_path(&program);
    assert_eq!(manifest.extension().unwrap(), MANIFEST_EXT);
    std::fs::write(&manifest, "nonsense").unwrap();
    let found = find(dir.path(), "0.9.0", None);
    assert!(found.0.is_empty() && found.1.len() == 2, "{:?}", found.1);
    // An older one is written again.
    let old = std::time::SystemTime::now() - Duration::from_secs(1_000_000);
    std::fs::File::options().write(true).open(&manifest).unwrap().set_modified(old).unwrap();
    assert_eq!(ids(&find(dir.path(), "0.9.0", None)), ["probe"]);
}

#[test]
fn an_app_that_changed_since_is_not_used() {
    let dir = tempfile::tempdir().unwrap();
    let program = installed(dir.path());
    // Hadal has read the manifest of another version of the app.
    app(&program, "0.9.0", LIMITS, None).unwrap();
    let manifest = manifest_path(&program);
    let bytes = std::fs::read(&manifest).unwrap();
    let at = bytes.windows(5).position(|w| w == b"Crash").unwrap();
    std::fs::write(&manifest, [&bytes[..at], b"Smash", &bytes[at + 5..]].concat()).unwrap();
    let app = app(&program, "0.9.0", LIMITS, None).unwrap();
    let why = app.open(DocId(1), Path::new("a.probe")).unwrap_err();
    assert!(why.contains("Probe was changed since Hadal started"), "{why}");
    // It is not even started again.
    assert!(wait_until(LONG, || std::fs::remove_file(&program).is_ok()));
    assert_eq!(app.open(DocId(1), Path::new("a.probe")).unwrap_err(), why);
}

#[test]
fn a_program_that_cannot_start_is_left_alone_for_a_while() {
    let dir = tempfile::tempdir().unwrap();
    let (program, away) = (installed(dir.path()), dir.path().join("away"));
    let t = Test { app: app(&program, "0.9.0", LIMITS, None).unwrap(), dir };
    std::fs::write(t.source(1), "").unwrap();
    t.app.open(DocId(1), &t.source(1)).unwrap();
    t.kill();
    // Windows lets go of it a moment after it has ended.
    assert!(wait_until(LONG, || std::fs::rename(&program, &away).is_ok()));
    // The first pauses are shorter than a second.
    let refused = || t.run(1, "probe.up").unwrap_err();
    let is_long = |why: &str| why.contains("Hadal tries again in ") && !why.ends_with(" in 1 s");
    assert!(wait_until(LONG, || is_long(&refused())));
    std::fs::rename(&away, &program).unwrap();
    assert!(is_long(&refused()), "it was tried again at once");
}

/// Hadal's history and the document must go back together, or redo does an edit twice.
#[test]
fn undo_goes_back_although_the_program_cannot_start() {
    let dir = tempfile::tempdir().unwrap();
    let (program, away, file) = (installed(dir.path()), dir.path().join("away"), dir.path().join("a.probe"));
    std::fs::write(&file, "").unwrap();
    let app = app(&program, "0.9.0", LIMITS, None).unwrap();
    let (mut s, _) = Shell::with_programs(Config::default(), vec![], vec![app.clone()]);
    s.run(&Invocation::new("file.open").arg("path", Value::Text(file.to_str().unwrap().into()))).unwrap();
    for _ in 0..2 {
        s.run(&Invocation::new("probe.up")).unwrap();
    }
    kill(app.pid().unwrap());
    assert!(wait_until(LONG, || app.health(PORT).state == EngineState::Down));
    assert!(wait_until(LONG, || std::fs::rename(&program, &away).is_ok()));
    // The picture cannot follow, which is an error.
    let why = s.run(&Invocation::new("history.undo")).map(drop).unwrap_err().to_string();
    assert!(why.contains("Probe could not start"), "{why}");
    std::fs::rename(&away, &program).unwrap();
    // There is a short pause after a failed start.
    assert!(wait_until(LONG, || s.run(&Invocation::new("history.redo")).is_ok()));
    assert_eq!(s.active_doc().unwrap().shown().summary, "level=2");
    s.run(&Invocation::new("history.undo")).unwrap();
    assert_eq!(s.active_doc().unwrap().shown().summary, "level=1");
}

#[test]
fn connecting_and_saying_hello_share_one_time_limit() {
    let dir = tempfile::tempdir().unwrap();
    let program = installed(dir.path());
    let app = app(&program, "0.9.0", Limits { start: Duration::from_secs(4), ..LIMITS }, None).unwrap();
    std::fs::write(program.with_extension("slow"), "").unwrap();
    let begin = Instant::now();
    let why = app.open(DocId(1), Path::new("a.probe")).unwrap_err();
    assert!(why.contains("within 4 s"), "{why}");
    assert!(begin.elapsed() < Duration::from_secs(6), "it took {:?}", begin.elapsed());
}

#[test]
fn hadal_goes_on_without_an_app_that_clashes() {
    let again = || -> Arc<dyn Link> { app(Path::new(PROBE), "0.9.0", LIMITS, None).unwrap() };
    let (shell, warning) = Shell::with_programs(Config::default(), vec![], vec![again(), again()]);
    assert_eq!(warning.unwrap(), "app `probe` is left out: app `probe` linked twice");
    assert_eq!(shell.registry().specs().filter(|s| s.id == "probe.up").count(), 1);
}

/// The same through the commands, as a window or a file runs them.
#[test]
fn the_shell_survives_its_apps() {
    let dir = tempfile::tempdir().unwrap();
    let (program, file) = (app(Path::new(PROBE), "0.9.0", LIMITS, None).unwrap(), dir.path().join("a.probe"));
    std::fs::write(&file, "").unwrap();
    let (mut s, warning) = Shell::with_programs(Config::default(), vec![], vec![program.clone()]);
    assert_eq!(warning, None);
    let mut run = |inv: Invocation| s.run(&inv).map_err(|e| e.to_string());
    run(Invocation::new("file.open").arg("path", Value::Text(file.to_str().unwrap().into()))).unwrap();
    run(Invocation::new("probe.up")).unwrap();
    assert!(run(Invocation::new("probe.crash")).unwrap_err().contains("Probe stopped working"));
    kill(program.pid().or_else(|| run(Invocation::new("probe.up")).ok().and(program.pid())).unwrap());
    run(Invocation::new("probe.up")).unwrap();
    run(Invocation::new("history.undo")).unwrap();
    let out = dir.path().join("out.txt");
    run(Invocation::new("file.export").arg("path", Value::Text(out.to_str().unwrap().into()))).unwrap();
    assert_eq!(text_in(&out), "2");
    let pid = program.pid().unwrap();
    drop(s);
    assert!(!is_running(pid), "it ends with Hadal");
}

/// Images that take their time, as on a slow network drive.
struct Slow(Duration);

impl Images for Slow {
    fn file_types(&self) -> &'static [&'static str] {
        &[]
    }
    fn read(&self, _: &Path) -> Result<ImageData, String> {
        Err("not here".into())
    }
    fn size(&self, _: &Path) -> Result<(u32, u32), String> {
        std::thread::sleep(self.0);
        Ok((42, 1))
    }
    fn write(&self, _: &Path, _: EncodeSpec, _: &mut Fill<'_>) -> Result<u64, String> {
        Err("not here".into())
    }
    fn version(&self) -> Result<String, String> {
        Err("not here".into())
    }
}

/// A command may ask Hadal for an image's size, and waiting for Hadal is not hanging.
#[test]
fn a_command_that_waits_for_hadal_does_not_count_as_hanging() {
    let t = Test::with_images(SHORT, Some(Arc::new(Slow(SHORT.answer + Duration::from_secs(1)))));
    let pid = t.app.pid();
    assert_eq!(level(&t.with(1, "probe.measure", Some(Path::new("a.png"))).unwrap()), "42");
    assert_eq!(t.app.pid(), pid);
}
