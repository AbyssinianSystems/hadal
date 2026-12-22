// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tide queue run`: the export queue's runner (ADR-020). Takes pending entries in order, one at
//! a time, and runs each with [`apply::build`], the code `tide build` runs, so a queued run
//! writes what `tide build` writes. The store is `abyss_hadal_core::queue`.
//!
//! Per entry:
//! - The plan and the command check are `tide build`'s; an error there fails the entry.
//! - `runs/<id>.toml` gets every input and row (steps, pauses, post-processors) with its state,
//!   written as the build reports changes (at most every [`WRITE_EVERY`], and at the end).
//! - `runs/<id>.log` gets the build's text output, as `tide build` prints it.
//! - Approvals given through the queue go to the build as `-approve` flags, once: the build binds
//!   them to the inputs as they are (ADR-022), and a later run must not approve newer content.
//! - A cancel flag on the entry stops the build ([`apply::Options::cancel`]).
//!
//! The entry ends `complete`, `waiting` (at a pause: the runner moves on to the next entry), or
//! `failed` with the error `tide build` would print, or [`CANCELLED`].
//!
//! On start the runner takes `runner.lock`; a second runner refuses. An entry still marked
//! `running` was being run by a runner that died: it is run again, and Tide's state skips the
//! inputs that finished.
//!
//! With `watch` the runner also looks at the watch folders between entries ([`crate::watch`]).

use crate::apply::{self, Event, Options, Outcome, Sink};
use crate::plan::{Approval, BuildPlan, Plan};
use crate::state::State as BuildState;
use abyss_hadal_core::paths::portable;
use abyss_hadal_core::queue::{CANCELLED, Entry, Queue, Run, RunBuild, RunInput, RunPause, RunStep, Seen, State, Watch};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How often a run's status file is rewritten while it runs. Each write is the whole file, so
/// writing on every event would grow with the square of the batch (the state file's lesson,
/// issue #47).
pub const WRITE_EVERY: Duration = Duration::from_millis(250);

/// How often the runner looks for a cancel of the entry it runs.
const CANCEL_LOOK: Duration = Duration::from_millis(200);

/// How often a runner with `watch` looks for new entries once the queue is empty.
const IDLE_LOOK: Duration = Duration::from_secs(1);

pub struct RunnerOptions {
    pub hadal: PathBuf,
    pub request_timeout: Option<Duration>,
    /// Keep running once nothing is pending, waiting for new entries and queueing runs for files
    /// that land in watch folders. Otherwise the runner
    /// returns when no entry is pending.
    pub watch: bool,
}

/// What became of one entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    pub id: u64,
    pub status: State,
    pub reason: String,
}

/// Runs the queue until nothing is pending (or for ever with `watch`). `say` gets one line per
/// entry as it ends. Errors only when the queue itself cannot be used (another runner, an
/// unreadable store); an entry's failure is the entry's.
pub fn run(queue: &Queue, opts: &RunnerOptions, say: &mut dyn FnMut(&Ran)) -> Result<(), String> {
    let Some(_lock) = queue.runner_lock()? else {
        return Err(format!("another runner is already running the queue in {}", queue.dir().display()));
    };
    // Entries a dead runner left running go back in line, unless they were being cancelled.
    queue.update(|entries| {
        for e in entries.iter_mut().filter(|e| e.status == State::Running) {
            if e.cancel {
                e.status = State::Failed;
                e.reason = CANCELLED.into();
                e.cancel = false;
            } else {
                e.status = State::Pending;
            }
        }
        Ok(())
    })?;
    let mut watcher = opts.watch.then(crate::watch::Watcher::default);
    loop {
        if let Some(w) = &mut watcher {
            for e in w.look(queue, &|| crate::check::shell(&opts.hadal))? {
                tracing::info!(entry = e.id, watch = e.watch, files = e.files.len(), "queued for a watch folder");
            }
        }
        let next = queue.update(|entries| {
            Ok(entries.iter_mut().find(|e| e.status == State::Pending).map(|e| {
                e.status = State::Running;
                e.reason.clear();
                // Handed to this run only. A runner that dies before the build has recorded them
                // loses them, and the pause asks again.
                let run = e.clone();
                e.approve.clear();
                run
            }))
        })?;
        let Some(entry) = next else {
            if !opts.watch {
                return Ok(());
            }
            std::thread::sleep(IDLE_LOOK);
            continue;
        };
        let (status, reason) = run_entry(queue, &entry, opts);
        let ran = queue.update(|entries| {
            // Removed while it ran (only possible once its runner was gone): nothing to record.
            let Some(e) = entries.iter_mut().find(|e| e.id == entry.id) else { return Ok(None) };
            e.status = status;
            e.reason = reason.clone();
            e.cancel = false;
            Ok(Some(Ran { id: e.id, status, reason: reason.clone() }))
        })?;
        if let Some(r) = ran {
            say(&r);
        }
    }
}

/// Runs one entry to its end. Never fails: what goes wrong is the entry's status.
fn run_entry(queue: &Queue, entry: &Entry, opts: &RunnerOptions) -> (State, String) {
    let mut log = match open_log(queue, entry.id) {
        Ok(f) => f,
        Err(e) => return (State::Failed, e),
    };
    let _ = writeln!(log, "== run of entry {} ({})", entry.id, entry.workflow);
    let fail = |log: &mut dyn Write, e: String| {
        let _ = writeln!(log, "error: {e}");
        (State::Failed, e)
    };
    let file = PathBuf::from(&entry.workflow);
    let state_path = if entry.state_file.is_empty() { crate::default_state_path(&file) } else { PathBuf::from(&entry.state_file) };
    let mut state = match BuildState::load(&state_path, &crate::workflow_dir(&file)) {
        Ok(s) => s,
        Err(e) => return fail(&mut log, e),
    };
    let shell = match crate::check::shell(&opts.hadal) {
        Ok(s) => s,
        Err(errs) => return fail(&mut log, errs.join("\n")),
    };
    let base = crate::workflow_dir(&file);
    let only: BTreeSet<PathBuf> = entry.files.iter().map(|f| crate::plan::normalize(&base.join(f))).collect();
    let only = Some(&only).filter(|o| !o.is_empty());
    let plan = match crate::load_files(&file, &entry.vars, &state, &shell, only) {
        Ok(p) => p,
        Err(errs) => return fail(&mut log, errs.join("\n")),
    };
    if let Err(errs) = crate::check::commands(&plan, &opts.hadal) {
        return fail(&mut log, errs.join("\n"));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let mut status = Status::new(queue, entry.id, &plan);
    status.flush();
    let options = Options {
        hadal: opts.hadal.clone(),
        approve: entry.approve.iter().cloned().collect::<BTreeSet<_>>(),
        request_timeout: opts.request_timeout,
        cancel: Some(Arc::clone(&cancel)),
    };
    let result = {
        let watcher = Watcher::start(queue, entry.id, &cancel);
        let r = apply::build(&plan, &mut state, &state_path, &options, &mut log, &mut status);
        drop(watcher);
        r
    };
    let cancelled = cancel.load(Ordering::SeqCst);
    let ended = match result {
        Ok(outcome) => {
            let (line, _) = apply::outcome_line(&outcome, &state_path);
            let _ = log.write_all(line.as_bytes());
            match outcome {
                Outcome::Done => (State::Complete, String::new()),
                Outcome::Waiting { .. } => (State::Waiting, line.trim_end().to_string()),
            }
        }
        Err(_) if cancelled => fail(&mut log, CANCELLED.into()),
        Err(e) => fail(&mut log, e),
    };
    if ended.0 == State::Failed {
        status.fail_running();
    }
    status.flush();
    ended
}

fn open_log(queue: &Queue, id: u64) -> Result<std::fs::File, String> {
    let dir = queue.dir().join("runs");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let p = dir.join(format!("{id}.log"));
    std::fs::File::options().create(true).append(true).open(&p).map_err(|e| format!("{}: {e}", p.display()))
}

/// Looks at the entry's cancel flag on a thread until dropped.
struct Watcher {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watcher {
    fn start(queue: &Queue, id: u64, cancel: &Arc<AtomicBool>) -> Watcher {
        let stop = Arc::new(AtomicBool::new(false));
        let (q, flag, done) = (queue.clone(), Arc::clone(cancel), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                // A removed entry counts as cancelled; an unreadable store does not.
                match q.get(id) {
                    Ok(e) if e.cancel => flag.store(true, Ordering::SeqCst),
                    Err(e) if e.starts_with("no queue entry") => flag.store(true, Ordering::SeqCst),
                    _ => {}
                }
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(CANCEL_LOOK);
            }
        });
        Watcher { stop, thread: Some(thread) }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The entry's run as the build reports it, written to `runs/<id>.toml`.
struct Status<'q> {
    queue: &'q Queue,
    id: u64,
    run: Run,
    base: PathBuf,
    last: Instant,
    dirty: bool,
}

impl<'q> Status<'q> {
    /// Every input planned, or cached when the plan says so.
    fn new(queue: &'q Queue, id: u64, plan: &Plan) -> Status<'q> {
        let builds = plan.builds.iter().map(|b| RunBuild { name: b.name.clone(), inputs: planned(&plan.base_dir, b) }).collect();
        Status { queue, id, run: Run::new(builds), base: plan.base_dir.clone(), last: Instant::now(), dirty: true }
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        if let Err(e) = self.queue.write_run(self.id, &self.run) {
            tracing::warn!("queue entry {}: {e}", self.id);
        }
        self.last = Instant::now();
        self.dirty = false;
    }

    /// Whatever was running when the build failed failed with it.
    fn fail_running(&mut self) {
        for i in self.run.builds.iter_mut().flat_map(|b| b.inputs.iter_mut()) {
            for s in i.steps.iter_mut().filter(|s| s.state == State::Running) {
                s.state = State::Failed;
            }
            if i.state == State::Running {
                i.state = State::Failed;
            }
        }
        self.dirty = true;
    }
}

impl Sink for Status<'_> {
    fn event(&mut self, e: &Event<'_>) {
        let path = portable(&self.base, e.input);
        let Some(input) = self.run.builds.iter_mut().find(|b| b.name == e.build).and_then(|b| b.inputs.iter_mut().find(|i| i.path == path))
        else {
            return;
        };
        match e.row {
            None => input.state = e.state,
            Some(r) => {
                if let Some(s) = input.steps.get_mut(r) {
                    s.state = e.state;
                }
            }
        }
        self.dirty = true;
        if self.last.elapsed() >= WRITE_EVERY {
            self.flush();
        }
    }
}

fn planned(base: &Path, b: &BuildPlan) -> Vec<RunInput> {
    b.inputs
        .iter()
        .map(|i| {
            let state = if i.cached { State::Cached } else { State::Planned };
            RunInput {
                path: portable(base, &i.path),
                state,
                steps: apply::rows(b, i).into_iter().map(|name| RunStep { pause: pause(b, &name), name, state }).collect(),
            }
        })
        .collect()
}

/// The pause behind a row of [`apply::rows`], as an approval names it. Step rows are command ids,
/// which hold no space, so only a pause's row starts with `pause `.
fn pause(b: &BuildPlan, row: &str) -> Option<RunPause> {
    let p = row.strip_prefix("pause ").and_then(|n| b.pauses.iter().find(|p| p.name == n))?;
    Some(RunPause { name: format!("{}.{}", b.name, p.name), per_file: matches!(p.approval, Approval::PerFile) })
}

/// `tide queue list`: one line per entry.
pub fn render_list(entries: &[Entry]) -> String {
    let mut out = format!("{:<5} {:<9} {:<40} {}\n", "ID", "STATUS", "WORKFLOW", "REASON");
    for e in entries {
        let flag = if e.cancel { " (cancelling)" } else { "" };
        let reason = e.reason.lines().next().unwrap_or("");
        out += format!("{:<5} {:<9} {:<40} {reason}{flag}\n", e.id, e.status, e.workflow).trim_end();
        out.push('\n');
    }
    out
}

/// `tide queue watches`: one line per watch, then what stops it from working.
pub fn render_watches(watches: &[(Watch, Seen)]) -> String {
    let mut out = format!("{:<5} {}\n", "ID", "WORKFLOW");
    for (w, seen) in watches {
        out += &format!("{:<5} {}\n", w.id, w.workflow);
        for (k, v) in &w.vars {
            out += &format!("      var {k} = {v}\n");
        }
        for l in seen.problem.lines() {
            out += &format!("      problem: {l}\n");
        }
    }
    out
}

/// `tide queue show ID`: the entry, then each input and its rows.
pub fn render_show(e: &Entry, run: Option<&Run>) -> String {
    let mut out = format!("entry {}: {}\n  workflow: {}\n", e.id, e.status, e.workflow);
    if !e.state_file.is_empty() {
        out += &format!("  state: {}\n", e.state_file);
    }
    for (k, v) in &e.vars {
        out += &format!("  var {k} = {v}\n");
    }
    if let Some(w) = e.watch {
        out += &format!("  watch {w}\n");
    }
    for f in &e.files {
        out += &format!("  file {f}\n");
    }
    for a in &e.approve {
        out += &format!("  approve {a}\n");
    }
    if e.cancel {
        out += "  cancelling\n";
    }
    for l in e.reason.lines() {
        out += &format!("  {l}\n");
    }
    let Some(run) = run else {
        out += "  not planned yet\n";
        return out;
    };
    for b in &run.builds {
        out += &format!("build \"{}\"\n", b.name);
        for i in &b.inputs {
            out += &format!("  {:<9} {}\n", i.state, i.path);
            for s in &i.steps {
                out += &format!("    {:<9} {}\n", s.state, s.name);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn list_and_show_name_every_state_and_reason() {
        let e = Entry {
            id: 7,
            workflow: "/w/a.tide.hcl".into(),
            state_file: String::new(),
            status: State::Failed,
            reason: "in/a.hstb: step stub.broken: nothing to redo\nsecond line".into(),
            approve: BTreeSet::from(["review=a.hstb".to_string()]),
            cancel: false,
            watch: Some(2),
            files: vec!["in/a.hstb".into()],
            vars: BTreeMap::from([("tint".to_string(), "#ff8800".to_string())]),
        };
        let list = render_list(std::slice::from_ref(&e));
        assert!(list.lines().nth(1).unwrap().starts_with("7     failed    /w/a.tide.hcl"), "{list}");
        assert!(list.contains("nothing to redo") && !list.contains("second line"), "{list}");
        let run = Run::new(vec![RunBuild {
            name: "b".into(),
            inputs: vec![RunInput {
                path: "in/a.hstb".into(),
                state: State::Failed,
                steps: vec![RunStep { name: "stub.broken".into(), state: State::Failed, pause: None }],
            }],
        }]);
        let show = render_show(&e, Some(&run));
        for want in [
            "entry 7: failed",
            "var tint = #ff8800",
            "approve review=a.hstb",
            "second line",
            "failed    in/a.hstb",
            "failed    stub.broken",
        ] {
            assert!(show.contains(want), "{want}:\n{show}");
        }
        assert!(render_show(&e, None).contains("not planned yet"));
    }
}
