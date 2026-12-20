// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tide`: the workflow orchestrator.
//!
//! ```text
//! tide validate FILE [-var NAME=VALUE]... [-hadal PATH]
//! tide plan FILE [-var NAME=VALUE]... [-state PATH] [-hadal PATH]
//! tide build FILE [-var NAME=VALUE]... [-state PATH] [-approve PAUSE[=FILE]]... [-hadal PATH] [-timeout SECONDS]
//! tide --version
//! ```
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

use abyss_hadal_tide::{apply, check, default_state_path, load, state::State};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  tide validate FILE [-var NAME=VALUE]... [-hadal PATH]\n  tide plan FILE [-var NAME=VALUE]... [-state PATH] [-hadal PATH]\n  tide build FILE [-var NAME=VALUE]... [-state PATH] [-approve PAUSE[=FILE]]... [-hadal PATH] [-timeout SECONDS]\n  tide --version"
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
            "-timeout" if verb == "build" => match v.parse::<u64>() {
                Ok(0) => timeout = None,
                Ok(s) => timeout = Some(Duration::from_secs(s)),
                Err(_) => return usage(),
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
    let plan = match load(&file, &vars, &state) {
        Ok(p) => p,
        Err(errs) => return fail(&errs),
    };
    let hadal = hadal_bin(hadal);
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
            let opts = apply::Options { hadal, approve, request_timeout: timeout };
            match apply::build(&plan, &mut state, &state_path, &opts, &mut std::io::stdout()) {
                Ok(apply::Outcome::Done) => say(&format!("done; state in {}\n", state_path.display()), ExitCode::SUCCESS),
                Ok(apply::Outcome::Waiting { build, pause, files, .. }) => {
                    let which = if files.is_empty() { String::new() } else { format!(" ({} file(s))", files.len()) };
                    say(
                        &format!("waiting at pause {pause} in build {build}{which}; state in {}\n", state_path.display()),
                        ExitCode::from(3),
                    )
                }
                Err(e) => fail(&[e]),
            }
        }
    }
}
