// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tide` as a process: behaviour the library tests cannot see.

mod common;

use common::{TempDir, stub_file};
use std::io::Read as _;
use std::process::{Command, Stdio};

/// Issue #92: `tide plan | head` closed the pipe and `print!` panicked. A reader that went
/// away is not an error.
#[test]
fn plan_into_a_closed_pipe_exits_quietly() {
    let dir = TempDir::new("cli-pipe");
    std::fs::create_dir_all(dir.0.join("in")).unwrap();
    stub_file(&dir.0.join("in/a.hstb"), 4, 4, 1);
    let workflow = r#"
hadal {
  required_commands {
    stub = 1
  }
}
source "folder" "in" {
  path = "in"
  glob = "*.hstb"
}
build "b" {
  sources = ["source.folder.in"]
  step "stub" "invert" {
    command "stub.invert" {}
  }
  post-processor "export" {
    path = "out/${input.stem}.hstb"
  }
}
"#;
    std::fs::write(dir.0.join("w.tide.hcl"), workflow).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tide"))
        .args(["plan", "w.tide.hcl"])
        .current_dir(&dir.0)
        .env("HADAL_STATE_DIR", dir.0.join("state"))
        .env("HADAL_BIN", common::hadal())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run tide");
    // The reader leaves before tide has anything to say.
    drop(child.stdout.take());
    let mut stderr = String::new();
    child.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    let status = child.wait().unwrap();
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(status.success(), "{status}: {stderr}");
}

const WORKFLOW: &str = r#"
hadal {
  required_commands {
    stub = 1
  }
}
variable "input" { default = "in" }
variable "tint" {}

source "folder" "in" {
  path = var.input
  glob = "*.hstb"
}
build "b" {
  sources = ["source.folder.in"]
  step "stub" "tint" {
    command "stub.set_tint" {
      color = var.tint
    }
  }
  post-processor "export" {
    path = "out/${input.stem}.hstb"
  }
}
"#;

/// A folder with `w.tide.hcl`, one stub file in `in/` and two in `more/`.
fn project(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    for (folder, files) in [("in", &["a"][..]), ("more", &["b", "c"][..])] {
        std::fs::create_dir_all(dir.0.join(folder)).unwrap();
        for f in files {
            stub_file(&dir.0.join(folder).join(format!("{f}.hstb")), 4, 4, 1);
        }
    }
    std::fs::write(dir.0.join("w.tide.hcl"), WORKFLOW).unwrap();
    dir
}

/// Runs `tide` in `dir`; returns the exit code, stdout and stderr.
fn tide(dir: &TempDir, args: &[&str]) -> (Option<i32>, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_tide"))
        .args(args)
        .current_dir(&dir.0)
        .env("HADAL_STATE_DIR", dir.0.join("state"))
        .env("HADAL_CONFIG_DIR", dir.0.join("config"))
        .env("HADAL_BIN", common::hadal())
        .env_remove("HADAL_LOG")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .output()
        .expect("run tide");
    (o.status.code(), String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into())
}

// Issue #63: the argument handling in `main.rs` had no test.
/// Issue #51: the build names itself, without a workflow file or `hadal`.
#[test]
fn version_prints_the_build_line() {
    let dir = project("cli-version");
    for flag in ["--version", "-V"] {
        let (code, out, err) = tide(&dir, &[flag]);
        assert_eq!(code, Some(0), "{err}");
        let line = out.trim_end();
        assert!(line.starts_with(concat!("tide ", env!("CARGO_PKG_VERSION"), " (commit ")) && line.ends_with(')'), "{line}");
        assert!(err.is_empty(), "{err}");
    }
}

#[test]
fn bad_arguments_print_usage_and_exit_2() {
    let dir = project("cli-usage");
    let cases: &[&[&str]] = &[
        &[],
        &["plan"],
        &["apply", "w.tide.hcl"],
        &["plan", "w.tide.hcl", "-var"],
        &["plan", "w.tide.hcl", "-var", "tint"],
        &["plan", "w.tide.hcl", "-bogus", "1"],
        // Flags a verb does not take.
        &["validate", "w.tide.hcl", "-state", "s.json"],
        &["plan", "w.tide.hcl", "-approve", "review"],
        &["plan", "w.tide.hcl", "-timeout", "5"],
        &["build", "w.tide.hcl", "-timeout", "soon"],
    ];
    for args in cases {
        let (code, out, err) = tide(&dir, args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(err.starts_with("usage:\n  tide validate FILE") && out.is_empty(), "{args:?}: {out} / {err}");
    }
    assert!(!dir.0.join("out").exists() && !dir.0.join("s.json").exists(), "a usage error wrote something");
}

#[test]
fn validate_counts_builds_and_inputs_and_takes_variables() {
    let dir = project("cli-validate");
    // `tint` has no default: without it the workflow is invalid, exit 1, and the error names it.
    let (code, out, err) = tide(&dir, &["validate", "w.tide.hcl"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(err.starts_with("error: ") && err.contains("tint") && out.is_empty(), "{err}");

    let (code, out, err) = tide(&dir, &["validate", "w.tide.hcl", "-var", "tint=#ff8800"]);
    assert_eq!((code, out.as_str()), (Some(0), "ok: 1 build(s), 1 input(s)\n"), "{err}");
    // A second -var points the source at another folder.
    let (code, out, err) = tide(&dir, &["validate", "w.tide.hcl", "-var", "tint=#ff8800", "-var", "input=more"]);
    assert_eq!((code, out.as_str()), (Some(0), "ok: 1 build(s), 2 input(s)\n"), "{err}");

    let (code, _, err) = tide(&dir, &["validate", "missing.tide.hcl"]);
    assert_eq!(code, Some(1));
    assert!(err.starts_with("error: ") && err.contains("missing.tide.hcl"), "{err}");
    assert!(!dir.0.join("out").exists(), "validate ran something");
}

/// Issue #101: `validate` and `plan` passed commands the shell refuses, so the workflow failed
/// only in `build`, after earlier steps had run.
#[test]
fn every_verb_refuses_commands_the_shell_would_refuse_before_anything_runs() {
    let dir = project("cli-commands");
    let steps = r#"
  step "stub" "first" {
    command "stub.invert" {}
  }
  step "stub" "second" {
    command "stub.set_tint" {
      color = var.tint
    }
    command "stub.sharpen" {}
    command "stub.clear_tint" {
      amount = 3
    }
  }
"#;
    let from = WORKFLOW.find("  step").unwrap();
    let to = WORKFLOW.find("  post-processor").unwrap();
    std::fs::write(dir.0.join("w.tide.hcl"), format!("{}{steps}{}", &WORKFLOW[..from], &WORKFLOW[to..])).unwrap();
    for verb in ["validate", "plan", "build"] {
        // The issue's case: an argument of the wrong form. Two inputs, one error per command.
        let (code, out, err) = tide(&dir, &[verb, "w.tide.hcl", "-var", "tint=a=b", "-var", "input=more"]);
        assert_eq!(code, Some(1), "{verb}: {out}");
        let lines: Vec<&str> = err.lines().collect();
        assert_eq!(lines.len(), 3, "{verb}: {err}");
        let at = "error: build `b` step `stub.second` (";
        assert!(lines.iter().all(|l| l.starts_with(at) && l.contains("b.hstb): ")), "{verb}: {err}");
        assert!(lines[0].contains("`stub.set_tint` parameter `color`: "), "{verb}: {err}");
        assert!(lines[1].ends_with("unknown command `stub.sharpen`"), "{verb}: {err}");
        assert!(lines[2].ends_with("`stub.clear_tint` has no parameter `amount`"), "{verb}: {err}");
        assert!(out.is_empty(), "{verb}: {out}");
    }
    // The workflow's pins too (ADR-007), once however many commands use the set.
    for (pin, why) in [("stub = 2", "`stub` is pinned at version 2"), ("hadal = 1", "`stub` is not pinned")] {
        std::fs::write(dir.0.join("w.tide.hcl"), WORKFLOW.replace("stub = 1", pin)).unwrap();
        for verb in ["validate", "plan", "build"] {
            let (code, out, err) = tide(&dir, &[verb, "w.tide.hcl", "-var", "tint=#ff8800", "-var", "input=more"]);
            assert!(code == Some(1) && out.is_empty(), "{verb}: {out}");
            assert!(err.starts_with("error: pins: command set ") && err.contains(why) && err.lines().count() == 1, "{verb}: {err}");
        }
    }
    assert!(!dir.0.join("out").exists() && !dir.0.join("w.tidestate.toml").exists(), "a refused workflow ran or wrote state");

    // Commands that were not checked must not read as valid: no shell is an error, and -hadal
    // names one for every verb.
    std::fs::write(dir.0.join("w.tide.hcl"), WORKFLOW).unwrap();
    let hadal = common::hadal();
    for (verb, cannot) in [("validate", "check the step commands with no-such-hadal"), ("plan", "ask no-such-hadal for its build")] {
        let (code, out, err) = tide(&dir, &[verb, "w.tide.hcl", "-var", "tint=#ff8800", "-hadal", "no-such-hadal"]);
        assert_eq!(code, Some(1), "{verb}: {out}");
        assert!(err.starts_with(&format!("error: cannot {cannot}")) && out.is_empty(), "{verb}: {err}");
        let (code, _, err) = tide(&dir, &[verb, "w.tide.hcl", "-var", "tint=#ff8800", "-hadal", hadal.to_str().unwrap()]);
        assert_eq!(code, Some(0), "{verb}: {err}");
    }
}

#[test]
fn plan_lists_the_work_and_reads_the_state_file_it_is_given() {
    let dir = project("cli-plan");
    let args = ["plan", "w.tide.hcl", "-var", "tint=#ff8800", "-var", "input=more"];
    let (code, out, err) = tide(&dir, &args);
    assert_eq!(code, Some(0), "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "build \"b\": 2 input(s), 2 to run, 0 cached", "{out}");
    assert_eq!(lines.iter().filter(|l| l.trim_start().starts_with("+ ") && l.contains("stub.set_tint")).count(), 2, "{out}");
    assert_eq!(lines.iter().filter(|l| l.contains("export -> ") && l.contains(".hstb")).count(), 2, "{out}");
    assert!(!dir.0.join("out").exists(), "plan ran something");

    // -state names the state file: a missing one is an empty state, a broken one is an error
    // that names it. Without the flag the same plan still works, so the flag is what failed.
    let (code, same, err) = tide(&dir, &[&args[..], &["-state", "fresh.json"]].concat());
    assert_eq!((code, same.as_str()), (Some(0), out.as_str()), "{err}");
    std::fs::write(dir.0.join("broken.json"), "not a state file").unwrap();
    let (code, out, err) = tide(&dir, &[&args[..], &["-state", "broken.json"]].concat());
    assert_eq!(code, Some(1), "{out}");
    assert!(err.starts_with("error: ") && err.contains("broken.json") && out.is_empty(), "{err}");
    assert!(!dir.0.join("fresh.json").exists(), "plan wrote a state file");
}

/// Issue #46: the shell names itself in the handshake, so a build does not record another
/// build's outputs under the planned one's keys.
#[test]
fn a_build_refuses_a_shell_other_than_the_planned_one() {
    use abyss_hadal_tide::{apply, check, load, state::State};
    let dir = project("cli-swapped");
    let (file, state_path) = (dir.0.join("w.tide.hcl"), dir.0.join("s.toml"));
    let shell = check::shell(&common::hadal()).unwrap();
    assert_eq!(shell.build, abyss_hadal_log::build_id());
    let stub = shell.engines.iter().find(|e| e.port == "stub").expect("the stub engine");
    assert!(stub.version.as_ref().is_some_and(|v| v.contains(env!("CARGO_PKG_VERSION"))), "{stub:?}");

    let mut state = State::new(&dir.0);
    let vars = [("tint".to_string(), "#ff8800".to_string())].into();
    let mut plan = load(&file, &vars, &state, &shell).unwrap();
    let opts = apply::Options { hadal: common::hadal(), approve: Default::default(), request_timeout: None, cancel: None };
    plan.shell = "0.1.0+another".into();
    let e = apply::build(&plan, &mut state, &state_path, &opts, &mut vec![], &mut ()).unwrap_err();
    assert!(e.contains("changed since the plan (build 0.1.0+another, now ") && e.contains(&shell.build), "{e}");
    assert!(!dir.0.join("out").exists(), "it ran something");
    plan.shell = shell.build;
    assert_eq!(apply::build(&plan, &mut state, &state_path, &opts, &mut vec![], &mut ()).unwrap(), apply::Outcome::Done);
}
