// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! ADR-012: engine calls run off the caller's thread. A gated engine shows that a submitted
//! command returns while its engine is still working, that edits made meanwhile coalesce into
//! one sync of the latest state, that an export holds the edits made before it and none after,
//! and that an engine which panics reports an error instead of hanging the shell.

use abyss_hadal_core::{
    App, AppCommands, Args, CommandSpec, Config, DocId, DocState, Done, EngineDocs, Invocation, Job, Kind, ParamKind, ParamSpec,
    PortEngine, Pyramid, Shell, Value,
};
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
}

struct Counter(Probe);

impl App for Counter {
    fn id(&self) -> &'static str {
        "counter"
    }
    fn commands(&self, r: &mut AppCommands<'_>) {
        r.register(
            CommandSpec::new("counter.bump", 1, "Bump", Kind::Edit).needs_document().param(ParamSpec::required(
                "by",
                ParamKind::Int { min: Some(1), max: None },
                "Step",
            )),
            |ctx, a: &Args| {
                let by = a.int("by") as u32;
                ctx.edit_active(move |n: &mut u32| {
                    *n += by;
                    Box::new(move |n: &mut u32| *n -= by)
                })
            },
        );
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["cnt"]
    }
    fn new_doc(&self, source: &Path) -> Box<dyn DocState> {
        Box::new(std::fs::read_to_string(source).ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0))
    }
    fn engines(&mut self) -> Vec<Box<dyn PortEngine>> {
        vec![Box::new(Engine { probe: self.0.clone(), held: BTreeMap::new() })]
    }
}

struct Engine {
    probe: Probe,
    held: BTreeMap<DocId, u32>,
}

impl PortEngine for Engine {
    fn port(&self) -> &'static str {
        "counter"
    }
    fn sync(&mut self, docs: &mut EngineDocs) -> Result<(), String> {
        self.probe.gate.wait();
        self.held.retain(|id, _| docs.get(*id).is_some());
        let want: Vec<(DocId, u32)> = docs.iter().filter_map(|d| d.state_as::<u32>().map(|n| (d.id(), *n))).collect();
        for (id, n) in want {
            assert!(n != 99, "99 crashes this engine");
            if n == 50 {
                return Err("50 is out of range".into());
            }
            if self.held.get(&id) != Some(&n) {
                let v = (n % 256) as u8;
                docs.set_pixels(id, Pyramid::from_rgba8(1, 1, &[v, v, v, 255]));
                self.held.insert(id, n);
            }
        }
        self.probe.syncs.lock().unwrap().push(self.held.clone());
        Ok(())
    }
    fn export(&mut self, doc: DocId, path: &Path) -> Result<u64, String> {
        let text = self.held.get(&doc).ok_or("not held")?.to_string();
        std::fs::write(path, &text).map_err(|e| e.to_string())?;
        Ok(text.len() as u64)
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
    let probe = Probe { gate, syncs: Default::default(), dropped: Default::default() };
    let (s, warn) = Shell::new(Config::default(), vec![Box::new(Counter(probe.clone()))]);
    assert!(warn.is_none());
    (s, probe)
}

fn open(p: &Path) -> Invocation {
    Invocation::new("file.open", 1).arg("path", Value::Text(p.display().to_string()))
}

fn bump(by: i64) -> Invocation {
    Invocation::new("counter.bump", 1).arg("by", Value::Int(by))
}

fn count(s: &Shell) -> u32 {
    *s.active_doc().unwrap().state_as::<u32>().unwrap()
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
    let (_, jobs) = s.submit(&Invocation::new("palette.open", 1));
    assert!(jobs.is_empty());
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
    let (r, more) = s.submit(&Invocation::new("file.export", 1).arg("path", Value::Text(out.display().to_string())));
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
                "command \"file.open\" {{\n  version = 1\n  path = \"{}\"\n}}\ncommand \"counter.bump\" {{\n  version = 1\n  by = 3\n}}\ncommand \"file.export\" {{\n  version = 1\n  path = \"{}\"\n}}\n",
                c.display().to_string().replace('\\', "\\\\"),
                out.display().to_string().replace('\\', "\\\\"),
            ),
            None,
        )
        .unwrap();
    assert_eq!(log.last().unwrap(), &format!("ok   file.export v1: Exported {} (1 bytes)", out.display()));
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

#[test]
fn a_failing_engine_reports_once_and_retries_on_the_next_command() {
    let d = TempDir::new("fail");
    let c = d.file("a.cnt", "49");
    let gate = Gate::closed();
    gate.open();
    let (mut s, probe) = shell(gate);
    s.run(&open(&c)).unwrap();
    // Finishing the failed sync does not retry it, so this returns instead of looping.
    let e = s.run(&bump(1)).unwrap_err().to_string();
    assert!(e.contains("out of range"), "{e}");
    assert_eq!(count(&s), 50, "the edit stands; rollback is issue #42");
    // The next command retries, even one that changes nothing the engine sees.
    let before = probe.syncs.lock().unwrap().len();
    let e = s.run(&Invocation::new("palette.open", 1)).unwrap_err().to_string();
    assert!(e.contains("out of range"), "{e}");
    s.run(&bump(1)).unwrap();
    assert_eq!(pixel(&s), Some(51));
    assert_eq!(probe.syncs.lock().unwrap().len(), before + 1);
}
