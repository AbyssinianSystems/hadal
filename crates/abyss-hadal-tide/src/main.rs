// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tide`: the workflow orchestrator.
//!
//! ```text
//! tide validate FILE [-var NAME=VALUE]...
//! tide plan FILE [-var NAME=VALUE]... [-state PATH] [-no-cache]
//! tide build FILE [-var NAME=VALUE]... [-state PATH] [-approve PAUSE[=FILE]]... [-hadal PATH] [-no-cache]
//! ```
//!
//! `-no-cache` runs every input even when state says it is cached, so a build rewrites its
//! exports (for a byte-for-byte check). Pause approvals in state still count.
//!
//! `build` finds `hadal` from `-hadal`, then `HADAL_BIN`, then next to `tide`. Exit codes: 0 done,
//! 1 error, 2 usage, 3 waiting at a pause.

use abyss_hadal_tide::{apply, default_state_path, load, state::State};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  tide validate FILE [-var NAME=VALUE]...\n  tide plan FILE [-var NAME=VALUE]... [-state PATH] [-no-cache]\n  tide build FILE [-var NAME=VALUE]... [-state PATH] [-approve PAUSE[=FILE]]... [-hadal PATH] [-no-cache]"
    );
    ExitCode::from(2)
}

fn fail(errs: &[String]) -> ExitCode {
    for e in errs {
        eprintln!("error: {e}");
    }
    ExitCode::FAILURE
}

fn hadal_bin(flag: Option<PathBuf>) -> PathBuf {
    flag.or_else(|| std::env::var_os("HADAL_BIN").map(PathBuf::from))
        .or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(format!("hadal{}", std::env::consts::EXE_SUFFIX)))))
        .unwrap_or_else(|| PathBuf::from("hadal"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(verb), Some(file)) = (args.first(), args.get(1)) else { return usage() };
    if !matches!(verb.as_str(), "validate" | "plan" | "build") {
        return usage();
    }
    let (mut vars, mut approve, mut state_path, mut hadal) = (BTreeMap::new(), BTreeSet::new(), None, None);
    let mut no_cache = false;
    let mut rest = args[2..].iter();
    while let Some(a) = rest.next() {
        if a == "-no-cache" && verb != "validate" {
            no_cache = true;
            continue;
        }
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
            "-hadal" if verb == "build" => hadal = Some(PathBuf::from(v)),
            _ => return usage(),
        }
    }
    let file = PathBuf::from(file);
    let state_path = state_path.unwrap_or_else(|| default_state_path(&file));
    let mut state = match State::load(&state_path) {
        Ok(s) => s,
        Err(e) => return fail(&[e]),
    };
    let mut plan = match load(&file, &vars, &state) {
        Ok(p) => p,
        Err(errs) => return fail(&errs),
    };
    if no_cache {
        plan.ignore_cache();
    }
    match verb.as_str() {
        "validate" => {
            let inputs: usize = plan.builds.iter().map(|b| b.inputs.len()).sum();
            println!("ok: {} build(s), {inputs} input(s)", plan.builds.len());
            ExitCode::SUCCESS
        }
        "plan" => {
            print!("{}", plan.render(&state));
            ExitCode::SUCCESS
        }
        _ => {
            let opts = apply::Options { hadal: hadal_bin(hadal), approve };
            match apply::build(&plan, &mut state, &state_path, &opts, &mut std::io::stdout()) {
                Ok(apply::Outcome::Done) => {
                    println!("done; state in {}", state_path.display());
                    ExitCode::SUCCESS
                }
                Ok(apply::Outcome::Waiting { build, pause, files, .. }) => {
                    let which = if files.is_empty() { String::new() } else { format!(" ({} file(s))", files.len()) };
                    println!("waiting at pause {pause} in build {build}{which}; state in {}", state_path.display());
                    ExitCode::from(3)
                }
                Err(e) => fail(&[e]),
            }
        }
    }
}
