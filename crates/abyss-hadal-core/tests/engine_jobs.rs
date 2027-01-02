// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! ADR-012: engine calls run off the caller's thread. A gated engine shows that a submitted
//! command returns while its engine is still working, that edits made meanwhile coalesce into
//! one sync of the latest state, that an export holds the edits made before it and none after,
//! and that an engine which panics reports an error instead of hanging the shell.

use abyss_hadal_app::{
    App, CommandSpec, Commands, DeviceChoice, DocId, EngineDocs, EngineHealth, EngineState, ExportTo, Kind, Outline, ParamKind, ParamSpec,
    PortEngine, Pyramid, Shown, Thumbnail, link,
};
use abyss_hadal_core::{Config, Done, Invocation, Job, Shell, Value};
use brush_model::commands::Target;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Closed: every engine call waits until the test opens it.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn closed() -> Gate {
        Gate::default()
    }
    fn open(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
    fn wait(&self) {
        let (m, c) = &*self.0;
        let _g = c.wait_while(m.lock().unwrap(), |open| !*open).unwrap();
    }
}

#[derive(Clone)]
struct Probe {
    gate: Gate,
    /// The counts the engine saw, one entry per sync.
    syncs: Arc<Mutex<Vec<BTreeMap<DocId, u32>>>>,
    dropped: Arc<AtomicBool>,
    /// What else the shell asked the engine, in order.
    asked: Arc<Mutex<Vec<&'static str>>>,
    cannot_warm_up: Arc<AtomicBool>,
}

struct Counter(Probe);

impl App for Counter {
    type Doc = u32;

    fn id(&self) -> &'static str {
        "counter"
    }
    fn commands(&self, r: &mut Commands<u32>) {
        r.register(
            CommandSpec::new("counter.bump", "Bump", Kind::Edit).needs_document().param(ParamSpec::required(
                "by",
                ParamKind::Int { min: Some(1), max: None },
                "Step",
            )),
            |n, a| {
                *n += a.int("by") as u32;
                if *n > 1000 { Err("over 1000".into()) } else { Ok(()) }
            },
        );
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["cnt"]
    }
    fn show(&self, doc: &u32) -> Shown {
        Shown { summary: doc.to_string(), panels: vec![] }
    }
    fn new_doc(&self, source: &Path) -> u32 {
        std::fs::read_to_string(source).ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0)
    }
    fn engines(&mut self) -> Vec<Box<dyn PortEngine<u32>>> {
        vec![Box::new(Engine { probe: self.0.clone(), held: BTreeMap::new() })]
    }
}

const LAYER: Target = Target { layer: 1, mask: None };

struct Engine {
    probe: Probe,
    held: BTreeMap<DocId, u32>,
}

impl PortEngine<u32> for Engine {
    fn port(&self) -> &'static str {
        "counter"
    }
    fn sync(&mut self, docs: &mut EngineDocs<u32>) -> Result<(), String> {
        self.probe.gate.wait();
        self.held.retain(|id, _| docs.get(*id).is_some());
        let want: Vec<(DocId, u32)> = docs.iter().map(|d| (d.id(), *d.state())).collect();
        for (id, n) in want {
            assert!(n != 99, "99 crashes this engine");
            if n == 50 {
                return Err("50 is out of range".into());
            }
            if self.held.get(&id) != Some(&n) {
                let v = (n % 256) as u8;
                docs.set_pixels(id, Pyramid::from_rgba8(1, 1, &[v, v, v, 255]));
                if n != 7 {
                    docs.set_outline(id, Outline::new(vec![vec![[n as i32, 0], [0, 1], [1, 1]]]));
                    docs.set_thumbnails(id, [(LAYER, Thumbnail::new(1, 1, [v, v, v, 255]))].into());
                }
                self.held.insert(id, n);
            }
        }
        self.probe.syncs.lock().unwrap().push(self.held.clone());
        Ok(())
    }
    fn export(&mut self, doc: DocId, to: &mut ExportTo) -> Result<u64, String> {
        let path = to.path();
        let text = self.held.get(&doc).ok_or("not held")?.to_string();
        std::fs::write(path, &text).map_err(|e| e.to_string())?;
        Ok(text.len() as u64)
    }
    fn warm_up(&mut self) -> Result<(), String> {
        self.probe.asked.lock().unwrap().push("warm up");
        self.probe.gate.wait();
        if self.probe.cannot_warm_up.load(Ordering::SeqCst) { Err("no engine".into()) } else { Ok(()) }
    }
    fn has_devices(&self) -> bool {
        true
    }
    fn set_device(&mut self, _: &DeviceChoice) {
        self.probe.asked.lock().unwrap().push("device");
    }
    fn health(&self) -> EngineHealth {
        let state = if self.probe.cannot_warm_up.load(Ordering::SeqCst) { EngineState::Down } else { EngineState::Up };
        EngineHealth { state, ..EngineHealth::default() }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.probe.dropped.store(true, Ordering::SeqCst);
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("hadal-jobs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn shell(gate: Gate) -> (Shell, Probe) {
    let probe = Probe {
        gate,
        syncs: Default::default(),
        dropped: Default::default(),
        asked: Default::default(),
        cannot_warm_up: Default::default(),
    };
    let (s, warn) = Shell::new(Config::default(), vec![link(Counter(probe.clone()))]);
    assert!(warn.is_none());
    (s, probe)
}

fn open(p: &Path) -> Invocation {
    Invocation::new("file.open").arg("path", Value::Text(p.display().to_string()))
}

fn bump(by: i64) -> Invocation {
    Invocation::new("counter.bump").arg("by", Value::Int(by))
}

fn count(s: &Shell) -> u32 {
    s.active_doc().unwrap().shown().summary.parse().unwrap()
}

fn pixel(s: &Shell) -> Option<u8> {
    s.active_doc().unwrap().image().map(|i| i.pyramid.pixel(0, 0, 0)[0])
}

/// Runs a job on its own thread, as the GUI does.
fn spawn(job: Job) -> std::thread::JoinHandle<Done> {
    std::thread::spawn(move || job.run())
}

/// Finishes every job, the way the GUI does, one at a time; returns the status lines.
fn drain(s: &mut Shell, mut jobs: Vec<Job>) -> Vec<Result<Option<String>, String>> {
    let mut lines = vec![];
    while !jobs.is_empty() {
        let (r, more) = s.finish(jobs.remove(0).run());
        lines.push(r.map_err(|e| e.to_string()));
        jobs.extend(more);
    }
    lines
}

#[test]
fn a_submitted_command_returns_while_its_engine_works() {
    let d = TempDir::new("busy");
    let c = d.file("a.cnt", "1");
    let gate = Gate::closed();
    let (mut s, probe) = shell(gate.clone());

    let (r, mut jobs) = s.submit(&open(&c));
    assert_eq!(r.unwrap(), "Open file");
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].label, "Waiting for counter engine");
    // The document is open at once, without pixels until the engine renders it.
    assert_eq!(count(&s), 1);
    assert_eq!(pixel(&s), None);
    let first = spawn(jobs.remove(0));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!first.is_finished(), "the engine is held at the gate");

    // Edits land in the document while the engine is busy; they queue nothing yet.
    for by in [1, 2, 3] {
        let (r, jobs) = s.submit(&bump(by));
        r.unwrap();
        assert!(jobs.is_empty(), "one request at a time per engine");
    }
    assert_eq!(count(&s), 7);

    gate.open();
    let (r, more) = s.finish(first.join().unwrap());
    assert_eq!(r.unwrap(), None);
    assert_eq!(pixel(&s), Some(1), "the first sync's pixels");
    // The three edits coalesce into one sync of the latest state.
    assert_eq!(more.len(), 1);
    assert_eq!(drain(&mut s, more), vec![Ok(None)]);
    assert_eq!(pixel(&s), Some(7));
    let seen: Vec<u32> = probe.syncs.lock().unwrap().iter().map(|m| *m.values().next().unwrap()).collect();
    assert_eq!(seen, [1, 7]);

    // Nothing changed for the engine: a view or palette command sends it nothing.
    let (_, jobs) = s.submit(&Invocation::new("palette.open"));
    assert!(jobs.is_empty());
}

#[test]
fn thumbnails_reach_the_document_and_stay_until_replaced() {
    let d = TempDir::new("thumbnails");
    let gate = Gate::default();
    gate.open();
    let (mut s, _) = shell(gate);
    let shown = |s: &Shell| {
        let doc = s.active_doc().unwrap();
        let n = doc.thumbnail(LAYER).map(|t| t.rgba()[0]);
        assert_eq!(doc.outline().loops().first().map(|l| l[0][0] as u8), n, "the outline comes and stays with them");
        n
    };
    let run = |s: &mut Shell, inv: &Invocation| {
        let (r, jobs) = s.submit(inv);
        r.unwrap();
        drain(s, jobs);
    };

    let (r, jobs) = s.submit(&open(&d.file("a.cnt", "1")));
    r.unwrap();
    assert_eq!(shown(&s), None, "none before the engine has worked");
    drain(&mut s, jobs);
    assert_eq!(shown(&s), Some(1));
    assert_eq!(s.active_doc().unwrap().thumbnail(Target { mask: Some(0), ..LAYER }), None);

    // The engine says nothing about them at 7, so the document keeps those it has.
    for (by, want) in [(4, 5), (2, 5), (1, 8)] {
        run(&mut s, &bump(by));
        assert_eq!(shown(&s), Some(want), "after {by}");
    }
    run(&mut s, &Invocation::new("history.undo"));
    assert_eq!((count(&s), shown(&s)), (7, Some(8)));
}

#[test]
fn an_export_holds_the_edits_before_it_and_none_after() {
    let d = TempDir::new("export");
    let c = d.file("a.cnt", "10");
    let out = d.0.join("out").join("a.txt");
    let gate = Gate::closed();
    let (mut s, _) = shell(gate.clone());

    let (_, mut jobs) = s.submit(&open(&c));
    s.submit(&bump(5)).0.unwrap();
    let (r, more) = s.submit(&Invocation::new("file.export").arg("path", Value::Text(out.display().to_string())));
    assert_eq!(r.unwrap(), format!("Exporting {}", out.display()));
    assert!(more.is_empty(), "queued behind the open");
    s.submit(&bump(100)).0.unwrap();

    gate.open();
    jobs.extend(more);
    let lines = drain(&mut s, jobs);
    assert_eq!(lines, vec![Ok(None), Ok(Some(format!("Exported {} (2 bytes)", out.display()))), Ok(None)]);
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "15");
    assert_eq!(pixel(&s), Some(115));
}

#[test]
fn headless_runs_wait_for_each_job() {
    let d = TempDir::new("headless");
    let c = d.file("a.cnt", "2");
    let out = d.0.join("a.txt");
    let gate = Gate::closed();
    gate.open();
    let (mut s, _) = shell(gate);
    let log = s
        .run_text(
            &format!(
                "hadal {{\n  required_commands {{\n    counter = 1\n    hadal   = 1\n  }}\n}}\ncommand \"file.open\" {{\n  path = \"{}\"\n}}\ncommand \"counter.bump\" {{\n  by = 3\n}}\ncommand \"file.export\" {{\n  path = \"{}\"\n}}\n",
                c.display().to_string().replace('\\', "\\\\"),
                out.display().to_string().replace('\\', "\\\\"),
            ),
            None,
        )
        .unwrap();
    assert_eq!(log.last().unwrap(), &format!("ok   file.export: Exported {} (1 bytes)", out.display()));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "5");
    assert_eq!(pixel(&s), Some(5));
}

#[test]
fn an_engine_that_panics_reports_instead_of_hanging() {
    let d = TempDir::new("panic");
    let c = d.file("a.cnt", "99");
    let gate = Gate::closed();
    gate.open();
    let (mut s, _) = shell(gate);
    let e = s.run(&open(&c)).unwrap_err().to_string();
    assert!(e.contains("counter engine stopped"), "{e}");
    // Later requests fail at once with the same reason.
    let e = s.run(&bump(1)).unwrap_err().to_string();
    assert!(e.contains("counter engine stopped"), "{e}");
}

#[test]
fn dropping_the_shell_shuts_its_engines_down() {
    let gate = Gate::closed();
    gate.open();
    let (s, probe) = shell(gate);
    assert!(!probe.dropped.load(Ordering::SeqCst));
    drop(s);
    assert!(probe.dropped.load(Ordering::SeqCst), "the worker dropped its engine before the shell finished dropping");
}

/// Writes a recipe of bumps by building them in a scratch shell and exporting its history.
fn recipe(d: &TempDir, name: &str, bumps: &[i64]) -> PathBuf {
    let gate = Gate::closed();
    gate.open();
    let (mut s, _) = shell(gate);
    s.run(&open(&d.file("scratch.cnt", "0"))).unwrap();
    for by in bumps {
        s.run(&bump(*by)).unwrap();
    }
    let p = d.0.join(name);
    s.run(&Invocation::new("history.export_recipe").arg("path", Value::Text(p.display().to_string()))).unwrap();
    p
}

fn apply(p: &Path) -> Invocation {
    Invocation::new("recipe.apply").arg("path", Value::Text(p.display().to_string()))
}

fn titles(s: &Shell) -> (usize, usize) {
    let (done, undone) = s.history();
    (done.len(), undone.len())
}

// ADR-016: a headless caller gets the refused edit taken back.
#[test]
fn a_headless_edit_the_engine_refuses_is_rolled_back() {
    let d = TempDir::new("fail");
    let c = d.file("a.cnt", "47");
    let gate = Gate::closed();
    gate.open();
    let (mut s, probe) = shell(gate);
    s.run(&open(&c)).unwrap();
    s.run(&bump(1)).unwrap();
    s.run(&bump(1)).unwrap();
    s.run(&Invocation::new("history.undo")).unwrap();
    assert_eq!((count(&s), titles(&s)), (48, (1, 1)));

    let e = s.run(&bump(2)).unwrap_err().to_string();
    assert!(e.contains("out of range") && e.ends_with("; rolled back"), "{e}");
    // The document, its history (redo list included) and the engine are as before the edit.
    assert_eq!((count(&s), titles(&s)), (48, (1, 1)));
    assert_eq!(pixel(&s), Some(48));
    assert!(!s.out_of_sync(s.active_doc().unwrap().id()));
    assert_eq!(probe.syncs.lock().unwrap().last().unwrap().values().copied().collect::<Vec<_>>(), vec![48]);
    // Nothing is left to retry: the next command is clean, and Redo still works.
    s.run(&Invocation::new("palette.open")).unwrap();
    s.run(&Invocation::new("history.redo")).unwrap();
    assert_eq!((count(&s), pixel(&s)), (49, Some(49)));

    // A command file stops at the refused edit; the commands before it stand.
    let e = s.run_text("hadal {\n  required_commands {\n    counter = 1\n    hadal   = 1\n  }\n}\ncommand \"counter.bump\" {\n  by = 2\n}\ncommand \"history.undo\" {}\ncommand \"counter.bump\" {\n  by = 1\n}\n", None);
    let e = e.unwrap_err();
    assert!(e.contains("FAIL counter.bump") && e.contains("rolled back") && e.ends_with("command 3 of 3 failed"), "{e}");
    assert_eq!((count(&s), pixel(&s), titles(&s)), (49, Some(49), (2, 1)));
}

#[test]
fn a_recipe_is_all_or_nothing() {
    let d = TempDir::new("recipe");
    let gate = Gate::closed();
    gate.open();
    let (mut s, _) = shell(gate);
    s.run(&open(&d.file("a.cnt", "47"))).unwrap();
    s.run(&bump(1)).unwrap();
    s.run(&Invocation::new("history.undo")).unwrap();

    // The engine refuses the state the recipe ends in: every edit comes back out.
    let e = s.run(&apply(&recipe(&d, "to50.recipe.hcl", &[1, 2]))).unwrap_err().to_string();
    assert!(e.contains("out of range") && e.ends_with("; rolled back"), "{e}");
    assert_eq!((count(&s), pixel(&s), titles(&s)), (47, Some(47), (0, 1)));

    // An edit fails part way (the third pushes the count over 1000): the two before it come
    // back out, in the GUI path too, where nothing reaches the engine.
    s.run(&open(&d.file("b.cnt", "200"))).unwrap();
    s.run(&bump(5)).unwrap();
    let big = recipe(&d, "big.recipe.hcl", &[300, 300, 300]);
    let e = s.run(&apply(&big)).unwrap_err().to_string();
    assert!(e.contains("edit 3 of 3 (`counter.bump`)") && e.contains("over 1000") && e.ends_with("nothing applied"), "{e}");
    assert_eq!((count(&s), pixel(&s), titles(&s)), (205, Some(205), (1, 0)));
    let (r, jobs) = s.submit(&apply(&big));
    assert!(r.is_err() && jobs.is_empty(), "{jobs:?}");
    assert_eq!((count(&s), titles(&s)), (205, (1, 0)));
    s.run(&Invocation::new("file.close")).unwrap();

    // A recipe the engine accepts lands whole.
    s.run(&apply(&recipe(&d, "ok.recipe.hcl", &[1, 1]))).unwrap();
    assert_eq!((count(&s), pixel(&s), titles(&s)), (49, Some(49), (2, 0)));
}

// ADR-016: the GUI keeps the edit and the document reads as out of sync until the engine
// accepts a later state.
#[test]
fn a_submitted_edit_the_engine_refuses_stays_and_flags_the_document() {
    let d = TempDir::new("flag");
    let gate = Gate::closed();
    gate.open();
    let (mut s, probe) = shell(gate);
    s.run(&open(&d.file("a.cnt", "49"))).unwrap();
    let id = s.active_doc().unwrap().id();
    assert!(!s.out_of_sync(id));

    let (r, jobs) = s.submit(&bump(1));
    r.unwrap();
    let lines = drain(&mut s, jobs);
    assert_eq!(lines.len(), 1, "finishing the refused sync does not retry it");
    assert!(lines[0].as_ref().unwrap_err().contains("out of range"), "{lines:?}");
    assert_eq!((count(&s), pixel(&s), titles(&s)), (50, Some(49), (1, 0)), "the edit stands; the pixels are the engine's last");
    assert!(s.out_of_sync(id));

    // Any command retries the engine, even one that changes nothing it sees.
    let before = probe.syncs.lock().unwrap().len();
    let (r, jobs) = s.submit(&Invocation::new("palette.open"));
    r.unwrap();
    assert!(drain(&mut s, jobs)[0].is_err());
    assert!(s.out_of_sync(id));
    assert_eq!(probe.syncs.lock().unwrap().len(), before, "a refused sync is not counted");

    // Undo takes the edit back; the engine accepts that and the flag clears.
    let (r, jobs) = s.submit(&Invocation::new("history.undo"));
    r.unwrap();
    assert_eq!(drain(&mut s, jobs), vec![Ok(None)]);
    assert!(!s.out_of_sync(id));
    assert_eq!((count(&s), pixel(&s)), (49, Some(49)));
}

#[test]
fn warming_up_returns_at_once_and_a_document_opened_meanwhile_waits_for_it() {
    let d = TempDir::new("warm");
    let c = d.file("a.cnt", "1");
    let gate = Gate::closed();
    let (mut s, probe) = shell(gate.clone());
    s.warm_up();
    let (r, jobs) = s.submit(&open(&c));
    r.unwrap();
    assert_eq!(pixel(&s), None);
    gate.open();
    assert!(drain(&mut s, jobs).iter().all(Result::is_ok));
    assert_eq!(pixel(&s), Some(1));
    // The device setting goes out once: a second time would start the GPU again.
    assert_eq!(*probe.asked.lock().unwrap(), ["device", "warm up"]);
}

#[test]
fn an_engine_that_cannot_warm_up_is_not_reported_until_it_is_needed() {
    let d = TempDir::new("cold");
    let c = d.file("a.cnt", "1");
    let gate = Gate::closed();
    let (mut s, probe) = shell(gate.clone());
    probe.cannot_warm_up.store(true, Ordering::SeqCst);
    s.warm_up();
    gate.open();
    while probe.asked.lock().unwrap().len() < 2 {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(s.engines()[0].health.state, EngineState::Up);
    let (r, jobs) = s.submit(&open(&c));
    r.unwrap();
    assert!(drain(&mut s, jobs).iter().all(Result::is_ok), "the document still opens");
    assert_eq!(pixel(&s), Some(1));
    assert_eq!(s.engines()[0].health.state, EngineState::Down);
}
