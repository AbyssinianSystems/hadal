// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tide`: the workflow orchestrator.
//!
//! ```text
//! tide validate FILE [-var NAME=VALUE]... [-hadal PATH]
//! tide plan FILE [-var NAME=VALUE]... [-state PATH] [-hadal PATH]
//! tide build FILE [-var NAME=VALUE]... [-state PATH] [-approve PAUSE[=FILE]]... [-hadal PATH] [-timeout SECONDS]
//! tide queue add FILE [-var NAME=VALUE]... [-state PATH]
//! tide queue list
//! tide queue show ID
//! tide queue approve ID PAUSE[=FILE]
//! tide queue cancel ID
//! tide queue remove ID
//! tide queue watch FILE [-var NAME=VALUE]... [-state PATH]
//! tide queue watches
//! tide queue unwatch ID
//! tide queue run [-watch] [-hadal PATH] [-timeout SECONDS]
//! tide --version
//! ```
//!
//! `tide queue` drives the export queue (ADR-020) in the Hadal state folder's `queue/` (`-queue
//! DIR` overrides it, for every queue verb). `run` is the runner: it runs pending entries one at
//! a time, as `tide build` would, until none is pending (`-watch`: keeps waiting for more). It
//! exits 0 once the queue is drained, whatever became of the entries; `list` and `show` say
//! that.
//!
//! `watch` registers a workflow with a `source "watch"` (ADR-027): while `run -watch` runs, files
//! that land in its watch folders are queued as a run over those files.
//!
//! `plan` and `build` first ask the shell for its build and engine versions (`hadal commands
//! --json --engines`), which are part of the cache key: another build or engine reruns everything
//! (ADR-028).
//!
//! All three check every step command with the shell (`hadal check`: id, version, argument
//! names and types) before anything runs, so all three need `hadal` (issue #101).
//!
//! `-timeout`: how long one request to the shell may take (default 600; 0 waits for ever). Past
//! it the build stops the shell and fails, naming the commands in flight.
//!
//! Tide finds `hadal` from `-hadal`, then `HADAL_BIN`, then next to `tide`. Exit codes: 0 done,
//! 1 error, 2 usage, 3 waiting at a pause.
//!
//! Logging (ADR-004): `tide.YYYY-MM-DD.log` in the Hadal log folder (`hadal paths`), filtered
//! by `HADAL_LOG`. The `hadal serve` it starts logs to `hadal.YYYY-MM-DD.log`; its stderr is
//! passed to Tide's log (target `tide::shell`), and its warnings and errors also to Tide's
//! stderr. Results and errors for the user stay plain stdout and stderr.

use abyss_hadal_core::queue::{Queue, State as Status};
use abyss_hadal_core::schema::Schema;
use abyss_hadal_tide::{apply, check, default_state_path, load, queue, state::State};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  tide validate FILE [-var NAME=VALUE]... [-hadal PATH]\n  tide plan FILE [-var NAME=VALUE]... [-state PATH] [-hadal PATH]\n  tide build FILE [-var NAME=VALUE]... [-state PATH] [-approve PAUSE[=FILE]]... [-hadal PATH] [-timeout SECONDS]\n  tide queue add FILE [-var NAME=VALUE]... [-state PATH]\n  tide queue list | show ID | approve ID PAUSE[=FILE] | cancel ID | remove ID\n  tide queue watch FILE [-var NAME=VALUE]... [-state PATH]\n  tide queue watches | unwatch ID\n  tide queue run [-watch] [-hadal PATH] [-timeout SECONDS]\n  (every queue verb takes -queue DIR)\n  tide --version"
    );
    ExitCode::from(2)
}

fn fail(errs: &[String]) -> ExitCode {
    for e in errs {
        eprintln!("error: {e}");
        tracing::info!("error: {e}");
    }
    ExitCode::FAILURE
}

/// Prints a result to stdout and returns `code`. A reader that went away (`tide plan | head`)
/// is not an error: `println!` would panic on the closed pipe, since Rust ignores SIGPIPE.
/// Any other write failure (a full disk behind a redirect) is reported.
fn say(text: &str, code: ExitCode) -> ExitCode {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => code,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => code,
        Err(e) => fail(&[format!("cannot write to stdout: {e}")]),
    }
}

fn hadal_bin(flag: Option<PathBuf>) -> PathBuf {
    flag.or_else(|| std::env::var_os("HADAL_BIN").map(PathBuf::from))
        .or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(format!("hadal{}", std::env::consts::EXE_SUFFIX)))))
        .unwrap_or_else(|| PathBuf::from("hadal"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if abyss_hadal_log::wants_version(&args) {
        return say(&format!("{}\n", abyss_hadal_log::build_line("tide")), ExitCode::SUCCESS);
    }
    // Held until main returns: dropping it flushes the log file.
    let _log = abyss_hadal_log::init("tide", &abyss_hadal_log::Paths::from_env());
    if args.first().map(String::as_str) == Some("queue") {
        return queue_main(&args[1..]);
    }
    let (Some(verb), Some(file)) = (args.first(), args.get(1)) else { return usage() };
    if !matches!(verb.as_str(), "validate" | "plan" | "build") {
        return usage();
    }
    let (mut vars, mut approve, mut state_path, mut hadal) = (BTreeMap::new(), BTreeSet::new(), None, None);
    let mut timeout = Some(apply::DEFAULT_REQUEST_TIMEOUT);
    let mut rest = args[2..].iter();
    while let Some(a) = rest.next() {
        let Some(v) = rest.next() else { return usage() };
        match a.as_str() {
            "-var" => match v.split_once('=') {
                Some((k, val)) => {
                    vars.insert(k.to_string(), val.to_string());
                }
                None => return usage(),
            },
            "-state" if verb != "validate" => state_path = Some(PathBuf::from(v)),
            "-approve" if verb == "build" => {
                approve.insert(v.clone());
            }
            "-hadal" => hadal = Some(PathBuf::from(v)),
            "-timeout" if verb == "build" => match parse_timeout(v) {
                Some(t) => timeout = t,
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    let file = PathBuf::from(file);
    let state_path = state_path.unwrap_or_else(|| default_state_path(&file));
    let mut state = match State::load(&state_path, &abyss_hadal_tide::workflow_dir(&file)) {
        Ok(s) => s,
        Err(e) => return fail(&[e]),
    };
    let hadal = hadal_bin(hadal);
    let shell = match verb.as_str() {
        // Shows no cached inputs, so its keys need no shell behind them.
        "validate" => Schema::default(),
        _ => match check::shell(&hadal) {
            Ok(s) => s,
            Err(errs) => return fail(&errs),
        },
    };
    let plan = match load(&file, &vars, &state, &shell) {
        Ok(p) => p,
        Err(errs) => return fail(&errs),
    };
    if let Err(errs) = check::commands(&plan, &hadal) {
        return fail(&errs);
    }
    match verb.as_str() {
        "validate" => {
            let inputs: usize = plan.builds.iter().map(|b| b.inputs.len()).sum();
            say(&format!("ok: {} build(s), {inputs} input(s)\n", plan.builds.len()), ExitCode::SUCCESS)
        }
        "plan" => say(&plan.render(&state), ExitCode::SUCCESS),
        _ => {
            let opts = apply::Options { hadal, approve, request_timeout: timeout, cancel: None };
            match apply::build(&plan, &mut state, &state_path, &opts, &mut std::io::stdout(), &mut ()) {
                Ok(outcome) => {
                    let (line, waiting) = apply::outcome_line(&outcome, &state_path);
                    say(&line, if waiting { ExitCode::from(3) } else { ExitCode::SUCCESS })
                }
                Err(e) => fail(&[e]),
            }
        }
    }
}

/// `-timeout SECONDS`: 0 waits for ever.
fn parse_timeout(v: &str) -> Option<Option<Duration>> {
    match v.parse::<u64>() {
        Ok(0) => Some(None),
        Ok(s) => Some(Some(Duration::from_secs(s))),
        Err(_) => None,
    }
}

/// `tide queue ...`.
fn queue_main(args: &[String]) -> ExitCode {
    let Some(verb) = args.first().map(String::as_str) else { return usage() };
    // Positional arguments first, then flags.
    let positional = args[1..].iter().take_while(|a| !a.starts_with('-')).count();
    let (pos, flags) = args[1..].split_at(positional);
    let (mut vars, mut state, mut dir, mut hadal, mut watch) = (BTreeMap::new(), None, None, None, false);
    let mut timeout = Some(apply::DEFAULT_REQUEST_TIMEOUT);
    let mut rest = flags.iter();
    while let Some(a) = rest.next() {
        if a == "-watch" && verb == "run" {
            watch = true;
            continue;
        }
        let Some(v) = rest.next() else { return usage() };
        match a.as_str() {
            "-queue" => dir = Some(PathBuf::from(v)),
            "-var" if matches!(verb, "add" | "watch") => match v.split_once('=') {
                Some((k, val)) => {
                    vars.insert(k.to_string(), val.to_string());
                }
                None => return usage(),
            },
            "-state" if matches!(verb, "add" | "watch") => state = Some(PathBuf::from(v)),
            "-hadal" if verb == "run" => hadal = Some(PathBuf::from(v)),
            "-timeout" if verb == "run" => match parse_timeout(v) {
                Some(t) => timeout = t,
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    let Some(dir) = dir.or_else(|| abyss_hadal_log::Paths::from_env().queue_dir()) else {
        return fail(&["no state folder for the queue (no home directory and HADAL_STATE_DIR unset); pass -queue DIR".into()]);
    };
    let q = Queue::at(dir);
    let id = |i: usize| pos.get(i).and_then(|s| s.parse::<u64>().ok());
    let entry_line = |e: &abyss_hadal_core::queue::Entry| {
        let flag = if e.cancel { "; cancelling" } else { "" };
        format!("entry {}: {}{flag}\n", e.id, e.status)
    };
    let done = |r: Result<abyss_hadal_core::queue::Entry, String>| match r {
        Ok(e) => say(&entry_line(&e), ExitCode::SUCCESS),
        Err(e) => fail(&[e]),
    };
    match (verb, pos.len()) {
        ("add", 1) => match q.add(pos[0].as_ref(), state.as_deref(), vars) {
            Ok(e) => say(&format!("queued entry {}: {}\n", e.id, e.workflow), ExitCode::SUCCESS),
            Err(e) => fail(&[e]),
        },
        ("watch", 1) => {
            // The shell's `queue.watch` cannot read workflows; here the mistake shows at once.
            if let Err(errs) = abyss_hadal_tide::watched(pos[0].as_ref(), &vars) {
                return fail(&errs);
            }
            match q.watch(pos[0].as_ref(), state.as_deref(), vars) {
                Ok(w) => say(&format!("watch {}: {}\n", w.id, w.workflow), ExitCode::SUCCESS),
                Err(e) => fail(&[e]),
            }
        }
        ("watches", 0) => {
            let seen = |w: abyss_hadal_core::queue::Watch| q.seen(w.id).map(|s| (w, s));
            match q.watches().and_then(|ws| ws.into_iter().map(seen).collect::<Result<Vec<_>, _>>()) {
                Ok(ws) => say(&queue::render_watches(&ws), ExitCode::SUCCESS),
                Err(e) => fail(&[e]),
            }
        }
        ("unwatch", 1) => match id(0) {
            Some(n) => match q.unwatch(n) {
                Ok(w) => say(&format!("stopped watch {}\n", w.id), ExitCode::SUCCESS),
                Err(e) => fail(&[e]),
            },
            None => usage(),
        },
        ("list", 0) => match q.list() {
            Ok(entries) => say(&queue::render_list(&entries), ExitCode::SUCCESS),
            Err(e) => fail(&[e]),
        },
        ("show", 1) => {
            let Some(n) = id(0) else { return usage() };
            match q.get(n).and_then(|e| q.run(n).map(|r| (e, r))) {
                Ok((e, r)) => say(&queue::render_show(&e, r.as_ref()), ExitCode::SUCCESS),
                Err(e) => fail(&[e]),
            }
        }
        ("approve", 2) => match id(0) {
            Some(n) => done(q.approve(n, &pos[1])),
            None => usage(),
        },
        ("cancel", 1) => match id(0) {
            Some(n) => done(q.cancel(n)),
            None => usage(),
        },
        ("remove", 1) => match id(0) {
            Some(n) => match q.remove(n) {
                Ok(e) => say(&format!("removed entry {}\n", e.id), ExitCode::SUCCESS),
                Err(e) => fail(&[e]),
            },
            None => usage(),
        },
        ("run", 0) => {
            let opts = queue::RunnerOptions { hadal: hadal_bin(hadal), request_timeout: timeout, watch };
            let mut report = |r: &queue::Ran| {
                let why = r.reason.lines().next().map(|l| format!(": {l}")).unwrap_or_default();
                let why = if r.status == Status::Complete { String::new() } else { why };
                let _ = say(&format!("entry {}: {}{why}\n", r.id, r.status), ExitCode::SUCCESS);
                tracing::info!(entry = r.id, status = %r.status, "queue entry ended");
            };
            match queue::run(&q, &opts, &mut report) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(&[e]),
            }
        }
        _ => usage(),
    }
}
