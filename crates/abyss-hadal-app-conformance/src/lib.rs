// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Hadal expects of an app's program (`docs/design-app-interface.md`), checked from outside: with the
//! program, a document it opens and some edits, and nothing of the app's code. An app's repository runs it in
//! a test:
//!
//! ```no_run
//! use abyss_hadal_app::Invocation;
//! abyss_hadal_app_conformance::Subject {
//!     program: "target/debug/hadal-app-stub".into(),
//!     document: "photo.hstb".into(),
//!     edits: vec![Invocation::new("stub.invert")],
//!     images: None,
//! }
//! .check();
//! ```

pub mod process;

use abyss_hadal_app::program::{AppProgram, Limits, app, manifest_path, read_manifest};
use abyss_hadal_app::wire::messages::{self as m, Ask, Say};
use abyss_hadal_app::wire::{VERSION, receive, send};
use abyss_hadal_app::{DocAt, DocId, DocState, EngineRequest, ExportOptions, Images, Invocation, Link, Manifest, Revision, Synced};
use gpu_canvas::TileKey;
use port_harness::pool::HostPool;
use port_harness::program::{Started, start};
use process::{is_running, kill, wait_until};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

/// Every wait of the suite. Far more than a program needs, and it ends one that hangs.
const LONG: Duration = Duration::from_secs(30);

const DOC: DocId = DocId(1);

/// The version of the Hadal that the suite plays.
const HADAL: &str = "0.0.0-conformance";

/// The program under test, and what to do with it.
pub struct Subject {
    /// Its adapters are where it finds them itself.
    pub program: PathBuf,
    /// A file that the app opens.
    pub document: PathBuf,
    /// Commands of the app that change that document, each in the state that the one before it left.
    pub edits: Vec<Invocation>,
    /// What reads and writes image files for it, if it has any.
    pub images: Option<Arc<dyn Images>>,
}

type Check = fn(&Subject);

/// Every check, by what it says about the program.
pub const CHECKS: &[(&str, Check)] = &[
    ("it prints its version, and does nothing without being asked", prints_its_version),
    ("it writes a manifest that is valid and the same each time", writes_its_manifest),
    ("it ends when Hadal refuses it", ends_when_refused),
    ("it ends when the connection closes", ends_with_the_connection),
    ("it answers what it does not know, and a ping", answers_what_it_does_not_know),
    ("its documents change, go back and close", documents_change_and_go_back),
    ("its engines draw and export", engines_draw_and_export),
    ("it ends when it is told to, with its engines", ends_with_its_engines),
    ("its documents survive when it is killed", documents_survive),
];

impl Subject {
    /// Runs every check. Panics with the first that fails, after its name.
    pub fn check(&self) {
        for (name, check) in CHECKS {
            println!("{name}");
            check(self);
        }
    }

    fn app(&self) -> Arc<AppProgram> {
        app(&self.program, HADAL, Limits::default(), self.images.clone()).unwrap()
    }

    fn manifest(&self) -> Manifest {
        self.app().manifest()
    }

    fn start(&self) -> (Started, HostPool) {
        let pool = HostPool::create("hadal", 8, 256 * 1024).unwrap();
        (start("conformance", &self.program, &pool, LONG).unwrap(), pool)
    }

    /// The document, open and with all edits made.
    fn edited(&self, app: &dyn Link) -> DocState {
        let first = app.open(DOC, &self.document).unwrap();
        self.edits.iter().fold(first, |_, e| run(app, e))
    }

    fn at(&self, revision: Revision) -> Vec<DocAt> {
        vec![DocAt { id: DOC, revision, source: self.document.clone(), name: "document".into(), kept: None, stroke: None }]
    }

    fn sync(&self, app: &dyn Link, port: &str, revision: Revision) -> Synced {
        let (reply, answer) = channel();
        app.engine(port, EngineRequest::Sync { docs: self.at(revision), list: false, reply });
        answer.recv_timeout(LONG).unwrap_or_else(|e| panic!("the engine for port `{port}` gave no answer: {e}"))
    }

    /// What the engines show of the document in this state, by port.
    fn pictures(&self, app: &dyn Link, revision: Revision) -> BTreeMap<&'static str, Vec<Vec<u8>>> {
        let ports = app.manifest().engines;
        let of = |port| {
            let done = self.sync(app, port, revision);
            done.synced.unwrap_or_else(|why| panic!("the engine for port `{port}` failed: {why}"));
            assert!(done.refused.is_empty(), "the engine for port `{port}` refused the document");
            // Level 0 has every pixel.
            let tiles = |p: &gpu_canvas::Pyramid| -> Vec<Vec<u8>> {
                let grid = &p.levels[0];
                let all = (0..grid.tiles_y).flat_map(|y| (0..grid.tiles_x).map(move |x| TileKey { level: 0, x, y }));
                all.map(|key| p.tile(key).to_vec()).collect()
            };
            done.pixels.iter().find(|p| p.doc == DOC).map(|p| tiles(&p.pyramid))
        };
        ports.iter().filter_map(|e| Some((e.port, of(e.port)?))).collect()
    }
}

#[track_caller]
fn run(app: &dyn Link, edit: &Invocation) -> DocState {
    let commands = app.manifest().commands;
    let spec = &commands.iter().find(|c| c.spec.id == edit.id).unwrap_or_else(|| panic!("the app has no command `{}`", edit.id)).spec;
    let args = spec.validate(&edit.args).unwrap();
    app.check(DOC, spec.id).unwrap_or_else(|why| panic!("`{}` cannot run: {why}", edit.id));
    app.run(DOC, spec.id, &args).unwrap_or_else(|why| panic!("`{}` failed: {why}", edit.id))
}

fn prints_its_version(s: &Subject) {
    let run = |args: &[&str]| Command::new(&s.program).args(args).stdin(Stdio::null()).output().unwrap();
    let version = run(&["--version"]);
    let line = String::from_utf8(version.stdout).unwrap();
    assert!(version.status.success() && line.trim().lines().count() == 1, "--version printed {line:?}");
    assert!(!run(&[]).status.success(), "without arguments it has nothing to do");
}

fn writes_its_manifest(s: &Subject) {
    let dir = tempfile::tempdir().unwrap();
    let written = |name: &str| {
        let file = dir.path().join(name);
        let status = Command::new(&s.program).arg("--manifest").arg(&file).stdin(Stdio::null()).status().unwrap();
        assert!(status.success(), "--manifest ended with {status}");
        (std::fs::read(&file).unwrap(), file)
    };
    let (first, file) = written("a");
    let (name, version, manifest) = read_manifest(&file, HADAL).unwrap();
    assert!(!name.is_empty() && !version.is_empty(), "it has no name or version");
    assert_eq!(first, written("b").0, "it wrote another manifest the second time");
    // And it is the one that Hadal finds.
    drop(s.app());
    assert_eq!(format!("{manifest:?}"), format!("{:?}", read_manifest(&manifest_path(&s.program), HADAL).unwrap().2));
}

fn hello(started: &mut Started) {
    match receive::<m::ToHadal>(&mut started.from).unwrap().and_then(|m| m.say) {
        Some(Say::Hello(h)) => assert_eq!(h.major, VERSION.major),
        other => panic!("it did not start with a hello: {other:?}"),
    }
}

fn ask(started: &mut Started, id: u64, ask: Option<Ask>) {
    send(&mut started.to, &m::ToApp { id, ask }).unwrap();
}

fn ends_when_refused(s: &Subject) {
    let (mut started, _pool) = s.start();
    hello(&mut started);
    ask(&mut started, 0, Some(Ask::Refused(m::Refused { why: "this is a test".into() })));
    assert!(started.program.end(LONG).is_some(), "it still runs");
}

fn welcome(started: &mut Started) {
    let pool = m::Pool { name: started.pool.id.clone(), slot_bytes: started.pool.slot_bytes, slots: started.pool.slots };
    let welcome = m::Welcome { major: VERSION.major, minor: VERSION.minor, version: HADAL.into(), pool: Some(pool), free: None };
    ask(started, 0, Some(Ask::Welcome(welcome)));
    match receive::<m::ToHadal>(&mut started.from).unwrap().and_then(|m| m.say) {
        Some(Say::Manifest(_)) => {}
        other => panic!("it did not say what it has: {other:?}"),
    }
}

fn ends_with_the_connection(s: &Subject) {
    let (mut started, _pool) = s.start();
    hello(&mut started);
    welcome(&mut started);
    let Started { program, mut from, to, .. } = started;
    // A thread waits for more to read, as in Hadal.
    let reader = std::thread::spawn(move || std::io::copy(&mut from, &mut std::io::sink()));
    std::thread::sleep(Duration::from_millis(50));
    drop(to);
    assert!(program.end(LONG).is_some(), "it still runs");
    reader.join().unwrap().unwrap();
}

fn answers_what_it_does_not_know(s: &Subject) {
    let (mut started, _pool) = s.start();
    hello(&mut started);
    welcome(&mut started);
    ask(&mut started, 1, None);
    ask(&mut started, 0, None);
    ask(&mut started, 2, Some(Ask::Ping(m::Ping {})));
    ask(&mut started, 3, Some(Ask::Close(m::Close { doc: 77 })));
    ask(&mut started, 4, Some(Ask::Run(m::Run { doc: 77, run: Some(Invocation::new("no.such").into()) })));
    let mut answers = BTreeMap::new();
    while answers.len() < 3 {
        let message = receive::<m::ToHadal>(&mut started.from).unwrap().expect("it closed the connection");
        if message.id != 0 {
            answers.insert(message.id, matches!(message.say, Some(Say::Failed(_))));
        }
    }
    let failed = |id| answers.get(&id).copied();
    assert_eq!((failed(1), failed(4)), (Some(true), Some(true)), "what it cannot do has to fail");
    assert_eq!(failed(2), Some(false), "a ping is answered");
}

fn documents_change_and_go_back(s: &Subject) {
    let app = &*s.app();
    let first = app.open(DOC, &s.document).unwrap();
    let mut states = vec![first];
    for e in &s.edits {
        let new = run(app, e);
        assert_ne!(new.revision, states.last().unwrap().revision, "`{}` changed nothing", e.id);
        states.push(new);
    }
    for before in states[..states.len() - 1].iter().rev() {
        let back = app.restore(DOC, before.revision).unwrap();
        assert_eq!((back.revision, &back.shown), (before.revision, &before.shown), "undo shows something else");
    }
    // Redo runs the commands again.
    for (e, was) in s.edits.iter().zip(&states[1..]) {
        assert_eq!(run(app, e).shown, was.shown, "`{}` gives something else the second time", e.id);
    }
    app.close(DOC);
    assert!(app.restore(DOC, states[0].revision).is_err(), "a closed document has no states");
}

fn engines_draw_and_export(s: &Subject) {
    let app = &*s.app();
    let first = app.open(DOC, &s.document).unwrap().revision;
    let before = s.pictures(app, first);
    let now = s.edits.iter().fold(first, |_, e| run(app, e).revision);
    let after = s.pictures(app, now);
    let manifest = app.manifest();
    assert!(manifest.engines.is_empty() || !after.is_empty(), "no engine shows anything");
    app.restore(DOC, first).unwrap();
    for (port, tiles) in s.pictures(app, first) {
        assert!(before.get(port) == Some(&tiles), "after undo, port `{port}` shows something else");
    }
    let dir = tempfile::tempdir().unwrap();
    for ext in manifest.exports.iter().flat_map(|e| e.extensions) {
        let path = dir.path().join("out").with_extension(ext);
        let mut why = vec![];
        for e in &manifest.engines {
            let (reply, answer) = channel();
            let options = ExportOptions::default();
            let export = EngineRequest::Export { docs: s.at(first), doc: DOC, path: path.clone(), options, reply };
            app.engine(e.port, export);
            let done = answer.recv_timeout(LONG).unwrap();
            match done.synced.clone().and_then(|()| done.export.unwrap_or_else(|| Err("no result".into()))) {
                Ok(bytes) => {
                    assert_eq!(path.metadata().unwrap().len(), bytes, ".{ext} has another size than it says");
                    why.clear();
                    break;
                }
                Err(e) => why.push(e),
            }
        }
        assert!(why.is_empty() && path.is_file(), "no engine writes .{ext}: {why:?}");
    }
}

fn ends_with_its_engines(s: &Subject) {
    let app = s.app();
    let now = s.edited(&*app).revision;
    s.pictures(&*app, now);
    let mut pids = vec![app.pid().unwrap()];
    pids.extend(s.manifest().engines.iter().filter_map(|e| app.health(e.port).pid));
    assert!(pids.iter().all(|p| is_running(*p)));
    app.stop();
    assert!(wait_until(LONG, || !pids.iter().any(|p| is_running(*p))), "something still runs");
}

fn documents_survive(s: &Subject) {
    let app = s.app();
    let first = app.open(DOC, &s.document).unwrap();
    let now = s.edits.iter().fold(first.clone(), |_, e| run(&*app, e));
    let pictures = s.pictures(&*app, now.revision);
    let engines: Vec<u32> = app.manifest().engines.iter().filter_map(|e| app.health(e.port).pid).collect();
    let killed = app.pid().unwrap();
    kill(killed);
    assert!(wait_until(LONG, || !engines.iter().any(|p| is_running(*p))), "an engine outlived its app");
    assert!(s.pictures(&*app, now.revision) == pictures, "it shows something else after it was killed");
    assert_ne!(app.pid(), Some(killed));
    let back = app.restore(DOC, first.revision).unwrap();
    assert_eq!((back.revision, &back.shown), (first.revision, &first.shown), "undo works after it was killed");
    let again = s.edits.iter().fold(back.shown, |_, e| run(&*app, e).shown);
    assert_eq!(again, now.shown, "and so do edits");
}
