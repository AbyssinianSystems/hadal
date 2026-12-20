// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Parse, validate, plan and state: no processes.

mod common;

use abyss_hadal_tide::plan::{PostPlan, normalize, relative};
use abyss_hadal_tide::state::{OutputState, State};
use abyss_hadal_tide::{default_state_path, load};
use common::{TempDir, stub_file};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const WF: &str = r##"
variable "tint" { default = "#ff8800" }

source "folder" "in" {
  path = "in"
  glob = "*.hstb"
}

build "b" {
  sources = ["source.folder.in"]

  step "stub" "invert" {
    command "stub.invert" {
      version = 1
    }
  }

  pause "review" {
    message = "check ${var.tint}"
  }

  step "stub" "tint" {
    command "stub.set_tint" {
      version = 1
      color   = var.tint
    }
    on_failure {
      restart {
        attempts = 2
      }
    }
  }

  post-processor "export" {
    path = "out/${input.stem}.done.hstb"
  }

  post-processor "checksum" {}
}
"##;

fn setup(name: &str, wf: &str) -> (TempDir, PathBuf) {
    let d = TempDir::new(name);
    std::fs::create_dir_all(d.0.join("in")).unwrap();
    stub_file(&d.0.join("in/a.hstb"), 4, 3, 0);
    stub_file(&d.0.join("in/b.hstb"), 4, 3, 9);
    std::fs::write(d.0.join("in/skip.txt"), "not a stub").unwrap();
    let f = d.0.join("w.tide.hcl");
    std::fs::write(&f, wf).unwrap();
    (d, f)
}

fn errors(wf: &str) -> Vec<String> {
    let (_d, f) = setup("errs", wf);
    load(&f, &BTreeMap::new(), &State::default()).unwrap_err()
}

#[test]
fn plans_per_file_with_segments_variables_and_input_values() {
    let (d, f) = setup("plan", WF);
    let p = load(&f, &BTreeMap::new(), &State::default()).unwrap();
    let b = &p.builds[0];
    assert_eq!(b.pauses.len(), 1);
    assert_eq!(b.pauses[0].approval, abyss_hadal_tide::plan::Approval::Shared, "shared is the default");
    assert_eq!(b.pauses[0].message, "check #ff8800");
    let names: Vec<_> = b.inputs.iter().map(|i| i.path.file_name().unwrap().to_owned()).collect();
    assert_eq!(names, ["a.hstb", "b.hstb"], "glob keeps only stub files, sorted");
    let a = &b.inputs[0];
    assert_eq!(
        a.steps.iter().map(|s| (s.label.as_str(), s.segment, s.attempts)).collect::<Vec<_>>(),
        [("stub.invert", 0, 0), ("stub.tint", 1, 2)]
    );
    assert_eq!(a.steps[1].commands[0].args.get("color"), Some(&command_registry::Value::Text("#ff8800".into())));
    assert_eq!(a.post, [PostPlan::Export { path: normalize(&d.0.join("out/a.done.hstb")) }, PostPlan::Checksum]);
    assert!(!a.cached);
    let text = p.render(&State::default());
    assert!(text.contains("2 input(s), 2 to run, 0 cached"), "{text}");
    assert!(text.contains("|| pause review: check #ff8800"), "{text}");

    // -var overrides the default, and changes the key.
    let p2 = load(&f, &BTreeMap::from([("tint".into(), "#000000".into())]), &State::default()).unwrap();
    assert_ne!(p2.builds[0].inputs[0].key, a.key);
}

#[test]
fn keys_follow_input_bytes_and_cached_needs_unchanged_outputs() {
    let (d, f) = setup("cache", WF);
    let p = load(&f, &BTreeMap::new(), &State::default()).unwrap();
    let a = &p.builds[0].inputs[0];
    let out = d.0.join("out.hstb");
    std::fs::write(&out, b"exported").unwrap();
    let sha = abyss_hadal_tide::state::sha256_file(&out).unwrap();
    let mut st = State::default();
    st.record("b", &a.path, &a.key, vec![OutputState { path: out.display().to_string(), sha256: sha }]);
    let p = load(&f, &BTreeMap::new(), &st).unwrap();
    assert!(p.builds[0].inputs[0].cached);
    assert!(!p.builds[0].inputs[1].cached);
    assert!(p.render(&st).contains("1 to run, 1 cached"));

    // An edited output is no longer cached.
    std::fs::write(&out, b"edited").unwrap();
    assert!(!load(&f, &BTreeMap::new(), &st).unwrap().builds[0].inputs[0].cached);
    std::fs::write(&out, b"exported").unwrap();
    // An edited input changes the key.
    stub_file(&d.0.join("in/a.hstb"), 4, 3, 1);
    assert!(!load(&f, &BTreeMap::new(), &st).unwrap().builds[0].inputs[0].cached);
}

#[test]
fn state_round_trips_and_refuses_garbage() {
    let d = TempDir::new("state");
    let p = d.0.join("s.tidestate.toml");
    assert_eq!(State::load(&p).unwrap().builds.len(), 0, "missing state is empty");
    let mut st = State::load(&p).unwrap();
    st.approve("b", "review");
    st.record("b", Path::new("C:\\x\\a.hstb"), "k", vec![OutputState { path: "/o".into(), sha256: "s".into() }]);
    st.save(&p).unwrap();
    assert_eq!(State::load(&p).unwrap(), st);
    std::fs::write(&p, "format = 1\nbogus = 2\n").unwrap();
    assert!(State::load(&p).is_err(), "unknown fields are an error, not a silent reset");
    std::fs::write(&p, "format = 9\n").unwrap();
    assert!(State::load(&p).unwrap_err().contains("format 9"));
}

#[test]
fn validation_collects_every_error() {
    let errs = errors(
        r##"
source "folder" "in" { path = "in" }
policy "p" {}
build "b" {
  sources = ["source.folder.nope"]
  post-processor "checksum" {}
  step "raster" "x" {
    command "a" {
      version = 1
    }
  }
  post-processor "upload" {}
}
"##,
    );
    assert!(errs.iter().any(|e| e.contains("`policy` blocks are not in workflow v0")), "{errs:?}");
    let errs = errors(
        r##"
source "folder" "in" { path = "in" }
build "b" {
  sources = ["source.folder.nope"]
  post-processor "checksum" {}
  step "raster" "x" {
    command "a" {
      version = 1
    }
  }
  post-processor "upload" {}
}
"##,
    );
    for want in [
        "`source.folder.nope` is not declared",
        "`checksum` needs an `export` before it",
        "unknown app `raster`",
        "steps must come before post-processors",
        "unknown post-processor `upload`",
    ] {
        assert!(errs.iter().any(|e| e.contains(want)), "missing {want:?} in {errs:?}");
    }
}

#[test]
fn step_and_command_shape_errors() {
    let errs = errors(
        r##"
source "folder" "in" { path = "in" }
build "b" {
  sources = ["source.folder.in"]
  step "stub" "empty" {}
  step "stub" "bad" {
    command "stub.invert" {}
    colour = "#fff"
  }
}
"##,
    );
    for want in
        ["step `empty`: needs `command` blocks or a `recipe`", "command `stub.invert`: missing `version`", "unknown attribute `colour`"]
    {
        assert!(errs.iter().any(|e| e.contains(want)), "missing {want:?} in {errs:?}");
    }
}

#[test]
fn two_inputs_cannot_export_to_one_file() {
    let errs = errors(&WF.replace("out/${input.stem}.done.hstb", "out/same.hstb"));
    assert!(errs.iter().any(|e| e.contains("both export to")), "{errs:?}");
}

#[test]
fn a_file_two_sources_match_is_one_input() {
    // `a.hstb` matches both sources; `b.hstb` only the first. Listed a, b, a before the fix,
    // so the plain `dedup` kept both a's and the export check failed the plan (issue #47).
    let wf = WF.replace(
        "build \"b\" {\n  sources = [\"source.folder.in\"]",
        "source \"folder\" \"again\" {\n  path = \"in\"\n  glob = \"a*.hstb\"\n}\n\nbuild \"b\" {\n  sources = [\"source.folder.in\", \"source.folder.again\"]",
    );
    assert!(wf.contains("source.folder.again"));
    let (_d, f) = setup("dedup", &wf);
    let p = load(&f, &BTreeMap::new(), &State::default()).unwrap();
    let names: Vec<_> = p.builds[0].inputs.iter().map(|i| i.path.file_name().unwrap().to_owned()).collect();
    assert_eq!(names, ["a.hstb", "b.hstb"]);
}

#[test]
fn paths_normalise_and_display_relative() {
    assert_eq!(normalize(Path::new("/a/b/../c/./d")), PathBuf::from("/a/c/d"));
    assert_eq!(normalize(Path::new("../x")), PathBuf::from("../x"));
    assert_eq!(relative(Path::new("/w/flows"), Path::new("/w/in/a.hstb")), PathBuf::from("../in/a.hstb"));
    assert_eq!(default_state_path(Path::new("d/x.tide.hcl")), PathBuf::from("d/x.tidestate.toml"));
    assert_eq!(default_state_path(Path::new("d/x.hcl")), PathBuf::from("d/x.tidestate.toml"));
}

#[test]
fn pause_approval_mode_is_checked() {
    let (_d, f) = setup(
        "approval",
        &WF.replace(
            r#"message = "check ${var.tint}""#,
            r#"message = "m"
    approval = "per_file""#,
        ),
    );
    let p = load(&f, &BTreeMap::new(), &State::default()).unwrap();
    assert_eq!(p.builds[0].pauses[0].approval, abyss_hadal_tide::plan::Approval::PerFile);
    let errs = errors(&WF.replace(
        r#"message = "check ${var.tint}""#,
        r#"message = "m"
    approval = "sometimes""#,
    ));
    assert!(errs.iter().any(|e| e.contains("`sometimes` is not")), "{errs:?}");
    let errs = errors(&WF.replace(
        r#"message = "check ${var.tint}""#,
        r#"message = "m"
    colour = 1"#,
    ));
    assert!(errs.iter().any(|e| e.contains("pause `review`: unknown attribute `colour`")), "{errs:?}");
}
