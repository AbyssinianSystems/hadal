// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tide build`: runs a plan against a headless shell (`hadal serve`) over local IPC, the same
//! commands the GUI runs.
//!
//! Per build: one shell process. Inputs that are cached are skipped.
//!
//! A build with no pause runs file by file: each input opens, runs every step, runs its
//! post-processors, is recorded in state and closes before the next one opens. Only one document
//! is open at a time, so peak memory does not grow with the batch. The log groups each file's
//! lines together, in input order.
//!
//! A build with pauses runs segment by segment instead: the inputs open in order and every file
//! finishes the steps before a pause, then:
//! - `approval = "shared"` (default): one approval continues every file; without it the build
//!   stops.
//! - `approval = "per_file"`: approved files continue; the rest wait, and the build ends waiting
//!   once the approved files are done.
//!
//! Approvals come from `-approve` and are remembered in state. Post-processors run per file at
//! the end; each finished file is recorded in state at once.
//!
//! A file closes as soon as it is done with this run: after its post-processors, or when it
//! starts waiting at a per-file pause. Files still running stay open, so a build with pauses
//! holds every input until the first of them reaches its post-processors, and its log
//! interleaves the files step by step.

use crate::plan::{Approval, BuildPlan, InputPlan, Plan, PostPlan, StepPlan};
use crate::state::{OutputState, State, sha256_file};
use abyss_hadal_core::ipc::Client;
use abyss_hadal_core::recipe::encode_commands;
use command_registry::{Invocation, Value as Arg};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub struct Options {
    /// The `hadal` binary.
    pub hadal: PathBuf,
    /// Approvals given on this run: `NAME` or `BUILD.NAME` approves the pause for every file;
    /// `NAME=FILE` (or `BUILD.NAME=FILE`) one file, by file name or by path from the workflow's
    /// folder.
    pub approve: BTreeSet<String>,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// Stopped at an unapproved pause. `files` lists the inputs still waiting at a per-file
    /// pause; it is empty for a shared one.
    Waiting {
        build: String,
        pause: String,
        message: String,
        files: Vec<PathBuf>,
    },
}

/// What a build drives: `hadal serve` in real runs, a fake in unit tests.
trait Shell {
    /// Runs commands; `Err` carries the shell's log for a failed command.
    fn run(&mut self, commands: &[Invocation]) -> Result<Vec<String>, String>;
    /// The workflow's folder: relative paths in commands resolve against it.
    fn base(&self) -> &Path;
}

/// A `hadal serve` child and a connection to it. Dropping it asks the shell to quit, then kills
/// it if it does not.
struct Server {
    child: Child,
    client: Client,
    base: PathBuf,
}

impl Server {
    fn start(hadal: &Path, base: &Path) -> Result<Server, String> {
        let name = socket_name();
        let mut child = Command::new(hadal)
            .args(["serve", &name])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("starting {}: {e}", hadal.display()))?;
        // Wait for the shell to listen; it prints one line, then nothing more on stdout.
        let mut line = String::new();
        let out = child.stdout.take().expect("piped");
        let read = BufReader::new(out).read_line(&mut line);
        if !matches!(read, Ok(n) if n > 0) || !line.starts_with("listening on") {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{} serve did not start (got {line:?})", hadal.display()));
        }
        let client = match Client::connect(&name) {
            Ok(c) => c,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("connecting to {name}: {e}"));
            }
        };
        Ok(Server { child, client, base: base.to_path_buf() })
    }
}

/// A fresh, unguessable socket name for one build's shell. Unix sockets already sit in a
/// private folder; on Windows pipe names are global, so a guessable one could be taken first by
/// another user (the shell would then fail to start, and the peer check stops `Client` from
/// talking to the squatter). 64 bits from std's randomly seeded SipHash keys; a counter keeps
/// names within one process distinct.
fn socket_name() -> String {
    use std::hash::{BuildHasher, RandomState};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("tide-{:016x}-{n}", RandomState::new().hash_one((std::process::id(), n)))
}

impl Shell for Server {
    fn run(&mut self, commands: &[Invocation]) -> Result<Vec<String>, String> {
        let text = encode_commands(commands);
        match self.client.request(Some(&self.base), &text) {
            Ok((true, log)) => Ok(log),
            Ok((false, log)) => Err(log.join("\n")),
            Err(e) => Err(format!("lost the shell: {e}")),
        }
    }

    fn base(&self) -> &Path {
        &self.base
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.client.request(None, &encode_commands(&[Invocation::new("app.quit", 1)]));
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text(k: &str, v: impl Into<String>) -> (String, Arg) {
    (k.to_string(), Arg::Text(v.into()))
}

fn inv(id: &str, args: impl IntoIterator<Item = (String, Arg)>) -> Invocation {
    args.into_iter().fold(Invocation::new(id, 1), |i, (k, v)| i.arg(&k, v))
}

fn run_step(server: &mut impl Shell, input: &Path, step: &StepPlan, out: &mut impl Write) -> Result<(), String> {
    let name = input.file_name().unwrap_or_default().to_string_lossy();
    for attempt in 0..=step.attempts {
        match server.run(&step.commands) {
            Ok(log) => {
                let _ = writeln!(out, "  + {name:<24} {:<20} ok", step.label);
                for l in log {
                    let _ = writeln!(out, "      {l}");
                }
                return Ok(());
            }
            Err(e) if attempt < step.attempts => {
                let _ = writeln!(
                    out,
                    "  ! {name:<24} {:<20} failed, restart {} of {}:\n      {}",
                    step.label,
                    attempt + 1,
                    step.attempts,
                    e.replace('\n', "\n      ")
                );
            }
            Err(e) => return Err(format!("{}: step {}: {e}", input.display(), step.label)),
        }
    }
    unreachable!("the last attempt returns")
}

fn post(server: &mut impl Shell, index: usize, input: &InputPlan, out: &mut impl Write) -> Result<Vec<OutputState>, String> {
    server
        .run(&[inv("doc.select", [("index".to_string(), Arg::Int(index as i64))])])
        .map_err(|e| format!("{}: {e}", input.path.display()))?;
    let mut outputs: Vec<OutputState> = vec![];
    let mut last: Option<PathBuf> = None;
    for p in &input.post {
        match p {
            PostPlan::Export { path } => {
                server
                    .run(&[inv("file.export", [text("path", path.display().to_string())])])
                    .map_err(|e| format!("{}: export: {e}", input.path.display()))?;
                let sha = sha256_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
                let _ = writeln!(
                    out,
                    "  > {:<24} export -> {} sha256:{}",
                    name(&input.path),
                    crate::plan::relative(server.base(), path).display(),
                    &sha[..12]
                );
                outputs.push(OutputState { path: path.display().to_string(), sha256: sha });
                last = Some(path.clone());
            }
            PostPlan::Checksum => {
                let target = last.as_ref().ok_or("checksum needs an export before it")?;
                let sha = sha256_file(target).map_err(|e| format!("{}: {e}", target.display()))?;
                let mut sum = target.as_os_str().to_owned();
                sum.push(".sha256");
                let sum = PathBuf::from(sum);
                std::fs::write(&sum, format!("{sha}  {}\n", name(target))).map_err(|e| format!("{}: {e}", sum.display()))?;
                let _ = writeln!(out, "  > {:<24} checksum -> {}", name(&input.path), crate::plan::relative(server.base(), &sum).display());
                let sha2 = sha256_file(&sum).map_err(|e| format!("{}: {e}", sum.display()))?;
                outputs.push(OutputState { path: sum.display().to_string(), sha256: sha2 });
            }
        }
    }
    Ok(outputs)
}

/// Which inputs still have a document tab. Inputs open in order, so input `i`'s tab is the
/// number of open inputs before it.
struct Tabs(Vec<bool>);

impl Tabs {
    fn tab(&self, i: usize) -> usize {
        debug_assert!(self.0[i], "input {i} is closed");
        self.0[..i].iter().filter(|&&o| o).count()
    }

    /// Closes input `i`'s document.
    fn close(&mut self, server: &mut impl Shell, i: usize, input: &Path, out: &mut impl Write) -> Result<(), String> {
        let tab = self.tab(i);
        server
            .run(&[inv("doc.select", [("index".to_string(), Arg::Int(tab as i64))]), Invocation::new("file.close", 1)])
            .map_err(|e| format!("{}: close: {e}", input.display()))?;
        self.0[i] = false;
        let _ = writeln!(out, "  - {:<24} closed", name(input));
        Ok(())
    }
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Applies `-approve` flags for this build to state.
fn record_approvals(b: &BuildPlan, base: &Path, state: &mut State, approve: &BTreeSet<String>) -> Result<(), String> {
    for a in approve {
        let (target, file) = match a.split_once('=') {
            Some((t, f)) => (t, Some(f)),
            None => (a.as_str(), None),
        };
        let pause = target.strip_prefix(&format!("{}.", b.name)).unwrap_or(target);
        if target.contains('.') && pause == target {
            continue; // `OTHER_BUILD.NAME`
        }
        let Some(p) = b.pauses.iter().find(|p| p.name == pause) else { continue };
        match file {
            None => state.approve(&b.name, &p.name),
            Some(f) => {
                let full = crate::plan::normalize(&base.join(f));
                let hits: Vec<&InputPlan> =
                    b.inputs.iter().filter(|i| i.path == full || i.path.file_name().is_some_and(|n| n == f)).collect();
                match hits.as_slice() {
                    [i] => state.approve_file(&b.name, &p.name, &i.path),
                    [] => return Err(format!("-approve {a}: no input `{f}` in build `{}`", b.name)),
                    _ => return Err(format!("-approve {a}: `{f}` matches more than one input; give its path")),
                }
            }
        }
    }
    Ok(())
}

fn build_one(
    b: &BuildPlan,
    base: &Path,
    state: &mut State,
    state_path: &Path,
    opts: &Options,
    out: &mut impl Write,
) -> Result<Outcome, String> {
    let _ = writeln!(out, "build \"{}\"", b.name);
    record_approvals(b, base, state, &opts.approve)?;
    let run: Vec<&InputPlan> = b.inputs.iter().filter(|i| !i.cached).collect();
    for i in b.inputs.iter().filter(|i| i.cached) {
        let _ = writeln!(out, "  = {:<24} cached", name(&i.path));
    }
    if run.is_empty() {
        return Ok(Outcome::Done);
    }
    let mut server = Server::start(&opts.hadal, base)?;
    run_inputs(b, &run, &mut server, state, state_path, out)
}

/// Runs the inputs that are not cached through one shell.
fn run_inputs(
    b: &BuildPlan,
    run: &[&InputPlan],
    server: &mut impl Shell,
    state: &mut State,
    state_path: &Path,
    out: &mut impl Write,
) -> Result<Outcome, String> {
    if b.pauses.is_empty() {
        return run_file_by_file(b, run, server, state, state_path, out);
    }
    // `active[i]` turns false once input i waits at a per-file pause.
    let mut active = vec![true; run.len()];
    let mut tabs = Tabs(vec![true; run.len()]);
    let mut waiting: Option<Outcome> = None;
    for seg in 0..=b.pauses.len() {
        if seg > 0 {
            let p = &b.pauses[seg - 1];
            match p.approval {
                Approval::Shared if !state.approved(&b.name, &p.name) => {
                    let _ =
                        writeln!(out, "  || pause {}: {}\n     waiting: run again with -approve {} to continue", p.name, p.message, p.name);
                    state.save(state_path)?;
                    return Ok(Outcome::Waiting {
                        build: b.name.clone(),
                        pause: p.name.clone(),
                        message: p.message.clone(),
                        files: vec![],
                    });
                }
                Approval::Shared => {
                    let _ = writeln!(out, "  || pause {}: approved", p.name);
                }
                Approval::PerFile => {
                    let mut files = vec![];
                    for (i, input) in run.iter().enumerate() {
                        if !active[i] {
                            continue;
                        }
                        if state.approved_file(&b.name, &p.name, &input.path) {
                            let _ = writeln!(out, "  || pause {} {:<18} approved", p.name, name(&input.path));
                        } else {
                            let _ = writeln!(
                                out,
                                "  || pause {} {:<18} waiting: -approve {}={}",
                                p.name,
                                name(&input.path),
                                p.name,
                                name(&input.path)
                            );
                            active[i] = false;
                            files.push(input.path.clone());
                            tabs.close(server, i, &input.path, out)?;
                        }
                    }
                    if !files.is_empty() && waiting.is_none() {
                        let _ = writeln!(out, "     {}", p.message);
                        waiting =
                            Some(Outcome::Waiting { build: b.name.clone(), pause: p.name.clone(), message: p.message.clone(), files });
                    }
                }
            }
        }
        for (i, input) in run.iter().enumerate() {
            if !active[i] {
                continue;
            }
            let first = if seg == 0 {
                inv("file.open", [text("path", input.path.display().to_string())])
            } else {
                inv("doc.select", [("index".to_string(), Arg::Int(tabs.tab(i) as i64))])
            };
            server.run(&[first]).map_err(|e| format!("{}: {e}", input.path.display()))?;
            for step in input.steps.iter().filter(|s| s.segment == seg) {
                run_step(server, &input.path, step, out)?;
            }
        }
    }
    for (i, input) in run.iter().enumerate() {
        if !active[i] {
            continue;
        }
        // A file whose post-processing fails stays out of state, so it reruns next time.
        state.forget(&b.name, &input.path);
        let outputs = post(server, tabs.tab(i), input, out)?;
        state.record(&b.name, &input.path, &input.key, outputs);
        state.save(state_path)?;
        tabs.close(server, i, &input.path, out)?;
    }
    state.save(state_path)?;
    Ok(waiting.unwrap_or(Outcome::Done))
}

/// A build with no pause: each input runs start to finish, then closes before the next opens.
fn run_file_by_file(
    b: &BuildPlan,
    run: &[&InputPlan],
    server: &mut impl Shell,
    state: &mut State,
    state_path: &Path,
    out: &mut impl Write,
) -> Result<Outcome, String> {
    let mut tabs = Tabs(vec![false; run.len()]);
    for (i, input) in run.iter().enumerate() {
        server
            .run(&[inv("file.open", [text("path", input.path.display().to_string())])])
            .map_err(|e| format!("{}: {e}", input.path.display()))?;
        tabs.0[i] = true;
        for step in &input.steps {
            run_step(server, &input.path, step, out)?;
        }
        // A file whose post-processing fails stays out of state, so it reruns next time.
        state.forget(&b.name, &input.path);
        let outputs = post(server, tabs.tab(i), input, out)?;
        state.record(&b.name, &input.path, &input.key, outputs);
        state.save(state_path)?;
        tabs.close(server, i, &input.path, out)?;
    }
    state.save(state_path)?;
    Ok(Outcome::Done)
}

/// Runs every build in order. Stops at the first failure or unapproved pause; the state file
/// keeps what finished.
pub fn build(plan: &Plan, state: &mut State, state_path: &Path, opts: &Options, out: &mut impl Write) -> Result<Outcome, String> {
    for b in &plan.builds {
        match build_one(b, &plan.base_dir, state, state_path, opts, out) {
            Ok(Outcome::Done) => {}
            Ok(w) => return Ok(w),
            Err(e) => {
                let _ = state.save(state_path);
                return Err(e);
            }
        }
    }
    state.save(state_path)?;
    Ok(Outcome::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for `hadal serve`: keeps document tabs the way the shell does and records the
    /// most documents ever open at once.
    struct FakeShell {
        base: PathBuf,
        docs: Vec<PathBuf>,
        active: Option<usize>,
        most_open: usize,
    }

    impl Shell for FakeShell {
        fn run(&mut self, commands: &[Invocation]) -> Result<Vec<String>, String> {
            for c in commands {
                let text = |k: &str| match c.args.get(k) {
                    Some(Arg::Text(t)) => t.clone(),
                    other => panic!("{}: {k} = {other:?}", c.id),
                };
                match c.id.as_str() {
                    "file.open" => {
                        self.docs.push(PathBuf::from(text("path")));
                        self.active = Some(self.docs.len() - 1);
                    }
                    "doc.select" => {
                        let Some(Arg::Int(i)) = c.args.get("index") else { panic!("doc.select index") };
                        let i = *i as usize;
                        if i >= self.docs.len() {
                            return Err(format!("no document tab {i}"));
                        }
                        self.active = Some(i);
                    }
                    "file.close" => {
                        let i = self.active.ok_or("no document")?;
                        self.docs.remove(i);
                        self.active = if self.docs.is_empty() { None } else { Some(i.min(self.docs.len() - 1)) };
                    }
                    "file.export" => {
                        // The export names its source, so a test can see which tab was active.
                        let src = &self.docs[self.active.ok_or("no document")?];
                        std::fs::write(text("path"), src.display().to_string()).map_err(|e| e.to_string())?;
                    }
                    _ => {
                        self.active.ok_or("no document")?;
                    }
                }
                self.most_open = self.most_open.max(self.docs.len());
            }
            Ok(vec![])
        }

        fn base(&self) -> &Path {
            &self.base
        }
    }

    /// Builds the workflow over three inputs with the fake shell. Returns the most documents open
    /// at once and the log.
    fn build_with(name: &str, extra: &str, approve: &[&str]) -> (usize, String) {
        let dir = std::env::temp_dir().join(format!("hadal-tide-unit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("in")).unwrap();
        for n in ["a", "b", "c"] {
            std::fs::write(dir.join(format!("in/{n}.hstb")), n).unwrap();
        }
        let wf = format!(
            r##"
source "folder" "in" {{
  path = "in"
  glob = "*.hstb"
}}
build "unit" {{
  sources = ["source.folder.in"]
  step "stub" "invert" {{
    command "stub.invert" {{
      version = 1
    }}
  }}
{extra}
  step "stub" "tint" {{
    command "stub.set_tint" {{
      version = 1
      color   = "#ff8800"
    }}
  }}
  post-processor "export" {{
    path = "out/${{input.stem}}.txt"
  }}
}}
"##
        );
        let file = dir.join("w.tide.hcl");
        std::fs::write(&file, wf).unwrap();
        std::fs::create_dir_all(dir.join("out")).unwrap();
        let mut state = State::default();
        let plan = crate::load(&file, &Default::default(), &state).unwrap();
        let b = &plan.builds[0];
        let state_path = dir.join("w.tidestate.toml");
        let approve: BTreeSet<String> = approve.iter().map(|s| s.to_string()).collect();
        record_approvals(b, &plan.base_dir, &mut state, &approve).unwrap();
        let run: Vec<&InputPlan> = b.inputs.iter().collect();
        let mut shell = FakeShell { base: plan.base_dir.clone(), docs: vec![], active: None, most_open: 0 };
        let mut log = vec![];
        assert_eq!(run_inputs(b, &run, &mut shell, &mut state, &state_path, &mut log).unwrap(), Outcome::Done);
        assert!(shell.docs.is_empty(), "every file closed: {:?}", shell.docs);
        for n in ["a", "b", "c"] {
            let exported = std::fs::read_to_string(dir.join(format!("out/{n}.txt"))).unwrap();
            assert!(exported.ends_with(&format!("{n}.hstb")), "{n} exported from {exported}");
        }
        for i in &b.inputs {
            assert!(state.is_cached("unit", &i.path, &i.key), "{} recorded", i.path.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
        (shell.most_open, String::from_utf8(log).unwrap())
    }

    #[test]
    fn a_build_without_pauses_opens_one_document_at_a_time() {
        let (most, log) = build_with("seq", "", &[]);
        assert_eq!(most, 1, "{log}");
        // Each file's lines come together, in input order.
        let files: Vec<char> = log
            .lines()
            .filter_map(|l| ["a", "b", "c"].iter().find(|n| l.contains(&format!("{n}.hstb"))).and_then(|n| n.chars().next()))
            .collect();
        let mut grouped = files.clone();
        grouped.dedup();
        assert_eq!(grouped, ['a', 'b', 'c'], "{log}");
    }

    /// The counter can see more than one: a build with a pause still opens the whole batch.
    #[test]
    fn a_build_with_a_shared_pause_keeps_the_batch_open() {
        let pause = r#"
  pause "review" {
    message = "look"
  }
"#;
        let (most, log) = build_with("shared", pause, &["review"]);
        assert_eq!(most, 3, "{log}");
    }
}
