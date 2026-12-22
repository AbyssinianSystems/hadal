// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shell 0.1 gate, automated part (`docs/plan.md`, "Shell first"): a stub app opens a file, runs
//! a command and exports, from a command file (`hadal run`, the path the GUI's `--run` and
//! palette take: `Shell::run`) and from a workflow file (`tide build` driving `hadal serve` over
//! local IPC), with the stub engine out of process. Both exports must be the same bytes, and
//! those bytes must be what the CPU reference renderer expects: both paths share the shell and
//! the adapter, so comparing them with each other alone would pass a wrong render (issue #57).
//!
//! Runs real processes: `tide`, `hadal` and `hadal-adapter-stub`.

mod common;

use abyss_hadal_port_stub::StubState;
use abyss_hadal_port_stub_conformance::{TOLERANCE, reference};
use common::{TempDir, hadal, stub_file};
use std::path::Path;
use std::process::{Command, Output};

fn tide(args: &[&str], dir: &Path) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_tide"));
    // Keep tide's and the shell's log files out of the real state folder.
    c.args(args).current_dir(dir).env("HADAL_STATE_DIR", test_state());
    if args.first() == Some(&"build") {
        c.arg("-hadal").arg(hadal());
    }
    c.output().expect("run tide")
}

/// State folder (logs) for every process these tests start.
fn test_state() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("hadal-tide-gate-state-{}", std::process::id()))
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

const STEPS: &str = r##"
  step "stub" "invert" {
    command "stub.invert" {
      version = 1
    }
  }
  step "stub" "tint" {
    command "stub.set_tint" {
      version = 1
      color   = "#ff8800"
    }
  }
"##;

fn workflow(extra_before_post: &str) -> String {
    format!(
        r##"
source "folder" "in" {{
  path = "in"
  glob = "*.hstb"
}}
build "gate" {{
  sources = ["source.folder.in"]
{STEPS}
{extra_before_post}
  post-processor "export" {{
    path = "out/${{input.stem}}.hstb"
  }}
}}
"##
    )
}

fn setup(name: &str, wf: &str) -> TempDir {
    let d = TempDir::new(name);
    std::fs::create_dir_all(d.0.join("in")).unwrap();
    stub_file(&d.0.join("in/a.hstb"), 70, 9, 0);
    stub_file(&d.0.join("in/b.hstb"), 5, 66, 40);
    std::fs::write(d.0.join("w.tide.hcl"), wf).unwrap();
    d
}

#[test]
fn a_workflow_and_a_command_file_export_the_same_bytes() {
    let d = setup("gate", &workflow(""));
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert!(o.status.success(), "{}", text(&o));
    // The shell's info lines (its stop line among them) go to Tide's log, not its terminal.
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!err.contains("stopping: app.quit"), "{err}");

    for name in ["a", "b"] {
        let cmds = format!(
            r##"
command "file.open" {{
  version = 1
  path    = "in/{name}.hstb"
}}
command "stub.invert" {{
  version = 1
}}
command "stub.set_tint" {{
  version = 1
  color   = "#ff8800"
}}
command "file.export" {{
  version = 1
  path    = "direct/{name}.hstb"
}}
"##
        );
        std::fs::write(d.0.join(format!("{name}.hcl")), cmds).unwrap();
        let o = Command::new(hadal())
            .env("HADAL_STATE_DIR", test_state())
            .args(["run", &format!("{name}.hcl")])
            .current_dir(&d.0)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        let via_workflow = std::fs::read(d.0.join(format!("out/{name}.hstb"))).unwrap();
        let via_commands = std::fs::read(d.0.join(format!("direct/{name}.hstb"))).unwrap();
        let input = std::fs::read(d.0.join(format!("in/{name}.hstb"))).unwrap();
        assert_eq!(via_workflow, via_commands, "{name}: same commands, same bytes");
        assert_ne!(via_workflow, input, "{name}: the edits changed the pixels");
        // Every pixel, against the reference: invert, then tint #ff8800 in linear light.
        let input = reference::decode(&input).unwrap();
        let want = reference::render(&input, &StubState { invert: true, tint: Some([0xFF, 0x88, 0x00]) });
        let got = reference::decode(&via_workflow).unwrap_or_else(|e| panic!("{name}: export is not a stub file: {e}"));
        assert_eq!((got.width, got.height), (want.width, want.height), "{name}");
        reference::within(&got.rgba, &want.rgba, want.width, TOLERANCE).unwrap_or_else(|e| panic!("{name}: {e}"));
    }

    // Nothing changed: the next build is all cached and starts no shell.
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert!(o.status.success() && text(&o).matches("cached").count() == 2, "{}", text(&o));

    // The state names no absolute path, so the project can move and stay cached (issue #12).
    let state = std::fs::read_to_string(d.0.join("w.tidestate.toml")).unwrap();
    assert!(state.contains("\"in/a.hstb\"") && state.contains("path = \"out/a.hstb\""), "{state}");
    assert!(!state.contains(&*d.0.file_name().unwrap().to_string_lossy()), "{state}");
    let moved = TempDir(d.0.with_extension("moved"));
    std::fs::rename(&d.0, &moved.0).unwrap();
    let o = tide(&["build", "w.tide.hcl"], &moved.0);
    assert!(o.status.success() && text(&o).matches("cached").count() == 2, "{}", text(&o));
}

#[test]
fn a_pause_waits_until_approved_then_continues() {
    let pause = r##"
  pause "review" {
    message = "look at the inverted set"
  }
  step "stub" "untint" {
    command "stub.clear_tint" {
      version = 1
    }
  }
"##;
    let d = setup("pause", &workflow(pause));
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert!(text(&o).contains("waiting: run again with -approve review"), "{}", text(&o));
    assert!(!d.0.join("out/a.hstb").exists(), "nothing exports before the pause is approved");

    let o = tide(&["plan", "w.tide.hcl"], &d.0);
    assert!(text(&o).contains("|| pause review: look at the inverted set"), "{}", text(&o));

    let o = tide(&["build", "w.tide.hcl", "-approve", "review"], &d.0);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("|| pause review: approved"), "{}", text(&o));
    assert!(d.0.join("out/a.hstb").exists() && d.0.join("out/b.hstb").exists());
    // The approval is remembered.
    let o = tide(&["plan", "w.tide.hcl"], &d.0);
    assert!(text(&o).contains("pause review (approved)"), "{}", text(&o));

    // But only for that content (issue #48): a swapped input and a new one wait again.
    let exported = std::fs::read(d.0.join("out/a.hstb")).unwrap();
    let original = std::fs::read(d.0.join("in/a.hstb")).unwrap();
    stub_file(&d.0.join("in/a.hstb"), 8, 8, 77);
    stub_file(&d.0.join("in/c.hstb"), 6, 6, 9);
    let o = tide(&["plan", "w.tide.hcl"], &d.0);
    assert!(text(&o).contains("pause review (1 of 3 approved)"), "{}", text(&o));
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert_eq!(std::fs::read(d.0.join("out/a.hstb")).unwrap(), exported, "the swapped input is not exported");
    assert!(!d.0.join("out/c.hstb").exists());
    // Swapping the first content back does not bring its approval back. Drop the export so that
    // it has to run.
    std::fs::write(d.0.join("in/a.hstb"), original).unwrap();
    std::fs::remove_file(d.0.join("out/a.hstb")).unwrap();
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let o = tide(&["build", "w.tide.hcl", "-approve", "review"], &d.0);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(std::fs::read(d.0.join("out/a.hstb")).unwrap(), exported);

    // A change to the work planned for the files asks again too, and says which files.
    let wf = std::fs::read_to_string(d.0.join("w.tide.hcl")).unwrap();
    std::fs::write(d.0.join("w.tide.hcl"), wf.replace("#ff8800", "#0088ff")).unwrap();
    let o = tide(&["build", "w.tide.hcl", "-approve", "review=a.hstb"], &d.0);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("not approved as it is now: b.hstb") && !t.contains("as it is now: a.hstb"), "{t}");
}

#[test]
fn a_failing_step_restarts_then_fails_and_records_nothing() {
    // A command the shell knows (an unknown one no longer reaches the build, issue #101) that
    // fails when it runs: nothing has been undone, so there is nothing to redo.
    let bad = r##"
  step "stub" "broken" {
    command "history.redo" {
      version = 1
    }
    on_failure {
      restart {
        attempts = 1
      }
    }
  }
"##;
    let d = setup("fail", &workflow(bad));
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("restart 1 of 1") && t.contains("nothing to redo"), "{t}");
    assert!(!d.0.join("out").exists());
    let state = std::fs::read_to_string(d.0.join("w.tidestate.toml")).unwrap();
    assert!(!state.contains("key ="), "a failed file is not recorded:\n{state}");
}

#[test]
fn a_per_file_pause_lets_approved_files_through_one_at_a_time() {
    let pause = r##"
  pause "review" {
    message  = "look at each inverted file"
    approval = "per_file"
  }
"##;
    let d = setup("perfile", &workflow(pause));
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("waiting: -approve review=a.hstb") && t.contains("waiting: -approve review=b.hstb"), "{t}");
    assert!(t.contains("(2 file(s))"), "{t}");
    assert!(!d.0.join("out").exists());

    let o = tide(&["plan", "w.tide.hcl"], &d.0);
    assert!(text(&o).contains("one approval per file: 0 of 2 approved"), "{}", text(&o));

    // Approve one file: it exports, the other keeps waiting.
    let o = tide(&["build", "w.tide.hcl", "-approve", "review=a.hstb"], &d.0);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert!(d.0.join("out/a.hstb").exists() && !d.0.join("out/b.hstb").exists());
    assert!(text(&o).contains("(1 file(s))"), "{}", text(&o));

    // An unknown file is an error, not a silent no-op.
    let o = tide(&["build", "w.tide.hcl", "-approve", "review=nope.hstb"], &d.0);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("no input `nope.hstb`"), "{}", text(&o));

    // Approve the other: a is cached, b exports, the build is done.
    let o = tide(&["build", "w.tide.hcl", "-approve", "review=b.hstb"], &d.0);
    assert!(o.status.success(), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("a.hstb") && t.contains("cached"), "{t}");
    assert!(d.0.join("out/b.hstb").exists());
}

/// Files close once they are done, so tab indices shift under the build. Three inputs, the middle
/// one approved first: the waiting files close at the pause, each export closes its file, and
/// every export still matches a build with no pause, so no step or export hit the wrong tab.
#[test]
fn finished_and_waiting_files_close_and_exports_stay_matched() {
    let three = |name: &str, wf: &str| {
        let d = setup(name, wf);
        stub_file(&d.0.join("in/c.hstb"), 33, 21, 90);
        d
    };
    let reference = three("close-ref", &workflow(""));
    let o = tide(&["build", "w.tide.hcl"], &reference.0);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(text(&o).matches(" closed").count(), 3, "{}", text(&o));
    // No pause: files run one at a time, so each file's lines come together, in input order.
    let order: Vec<&str> =
        text(&o).lines().filter_map(|l| ["a", "b", "c"].into_iter().find(|n| l.contains(&format!(" {n}.hstb")))).collect();
    let mut grouped = order.clone();
    grouped.dedup();
    assert_eq!(grouped, ["a", "b", "c"], "{}", text(&o));
    let want = |n: &str| std::fs::read(reference.0.join(format!("out/{n}.hstb"))).unwrap();

    let pause = r##"
  pause "review" {
    message  = "look at each inverted file"
    approval = "per_file"
  }
"##;
    let d = three("close", &workflow(pause));
    let o = tide(&["build", "w.tide.hcl", "-approve", "review=b.hstb"], &d.0);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let t = text(&o);
    for n in ["a", "b", "c"] {
        assert!(t.contains(&format!("- {n}.hstb")), "{n} closed:\n{t}");
    }
    assert_eq!(std::fs::read(d.0.join("out/b.hstb")).unwrap(), want("b"));
    assert!(!d.0.join("out/a.hstb").exists() && !d.0.join("out/c.hstb").exists());

    let o = tide(&["build", "w.tide.hcl", "-approve", "review=a.hstb", "-approve", "review=c.hstb"], &d.0);
    assert!(o.status.success(), "{}", text(&o));
    for n in ["a", "b", "c"] {
        assert_eq!(std::fs::read(d.0.join(format!("out/{n}.hstb"))).unwrap(), want(n), "{n}");
    }
}

#[test]
fn an_unwritable_state_file_fails_before_any_work() {
    let d = setup("state", &workflow(""));
    // The state file's folder does not exist, so the first save cannot succeed.
    let o = tide(&["build", "w.tide.hcl", "-state", "missing/w.tidestate.toml"], &d.0);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("cannot write the state file, nothing was run"), "{}", text(&o));
    assert!(!d.0.join("out").exists(), "no input should have run");
}

/// Issue #17: an export that breaks an `error` rule never reaches its path, whatever was there
/// stays, and a `warn` rule only logs.
#[test]
fn an_export_reaches_its_path_only_through_its_policies() {
    let policy = |max: u32| {
        format!(
            r##"
policy "web_safe" {{
  rule "max_width" {{
    condition = output.width <= {max}
    message   = "at most {max} wide"
  }}
  rule "short" {{
    condition = output.height < 60
    level     = "warn"
  }}
}}
"##
        )
    };
    let checked = |max| workflow("").replace("stem}.hstb\"", "stem}.hstb\"\n    policy = [\"web_safe\"]") + &policy(max);
    // a is 70 x 9, b is 5 x 66.
    let d = setup("policy", &checked(64));
    std::fs::create_dir_all(d.0.join("out")).unwrap();
    std::fs::write(d.0.join("out/a.hstb"), "before").unwrap();
    let names = || {
        let mut v: Vec<_> = std::fs::read_dir(d.0.join("out")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    };
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("blocked by policy, a.hstb not written: web_safe.max_width: at most 64 wide (output.width = 70)"), "{t}");
    assert_eq!(std::fs::read(d.0.join("out/a.hstb")).unwrap(), b"before");
    assert_eq!(names(), ["a.hstb"], "the refused file is gone");

    std::fs::write(d.0.join("w.tide.hcl"), checked(70)).unwrap();
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("policy warning: web_safe.short: not met (output.height = 66)"), "{t}");
    assert_eq!(t.matches("policy warning").count(), 1, "{t}");
    assert_eq!(names(), ["a.hstb", "b.hstb"]);
    // The check changes nothing about the file.
    let plain = setup("policy-ref", &workflow(""));
    let o = tide(&["build", "w.tide.hcl"], &plain.0);
    assert!(o.status.success(), "{}", text(&o));
    for n in ["out/a.hstb", "out/b.hstb"] {
        assert_eq!(std::fs::read(d.0.join(n)).unwrap(), std::fs::read(plain.0.join(n)).unwrap(), "{n}");
    }
    let o = tide(&["build", "w.tide.hcl"], &d.0);
    assert!(o.status.success() && text(&o).matches("cached").count() == 2, "{}", text(&o));
}
