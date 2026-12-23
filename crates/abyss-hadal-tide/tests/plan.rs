// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Parse, validate, plan and state: no processes.

mod common;

use abyss_hadal_core::schema::{AppSchema, EngineSchema, Schema};
use abyss_hadal_tide::plan::{PostPlan, normalize, relative};
use abyss_hadal_tide::state::{OutputState, State};
use abyss_hadal_tide::{default_state_path, load};
use common::{TempDir, stub_file};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const WF: &str = r##"
hadal {
  required_commands {
    stub = 1
  }
}
variable "tint" { default = "#ff8800" }

source "folder" "in" {
  path = "in"
  glob = "*.hstb"
}

build "b" {
  sources = ["source.folder.in"]

  step "stub" "invert" {
    command "stub.invert" {}
  }

  pause "review" {
    message = "check ${var.tint}"
  }

  step "stub" "tint" {
    command "stub.set_tint" {
      color = var.tint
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
    load(&f, &BTreeMap::new(), &State::default(), &Schema::default()).unwrap_err()
}

#[test]
fn plans_per_file_with_segments_variables_and_input_values() {
    let (d, f) = setup("plan", WF);
    let p = load(&f, &BTreeMap::new(), &State::default(), &Schema::default()).unwrap();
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
    assert_eq!(a.post, [PostPlan::Export { path: normalize(&d.0.join("out/a.done.hstb")), policies: vec![] }, PostPlan::Checksum]);
    assert!(!a.cached);
    let text = p.render(&State::default());
    assert!(text.contains("2 input(s), 2 to run, 0 cached"), "{text}");
    assert!(text.contains("|| pause review: check #ff8800"), "{text}");

    // -var overrides the default, and changes the key.
    let p2 = load(&f, &BTreeMap::from([("tint".into(), "#000000".into())]), &State::default(), &Schema::default()).unwrap();
    assert_ne!(p2.builds[0].inputs[0].key, a.key);
}

#[test]
fn keys_follow_input_bytes_and_cached_needs_unchanged_outputs() {
    let (d, f) = setup("cache", WF);
    let p = load(&f, &BTreeMap::new(), &State::default(), &Schema::default()).unwrap();
    let a = &p.builds[0].inputs[0];
    let out = d.0.join("out.hstb");
    std::fs::write(&out, b"exported").unwrap();
    let sha = abyss_hadal_tide::state::sha256_file(&out).unwrap();
    let mut st = State::default();
    st.record("b", &a.path, &a.key, vec![OutputState { path: out.display().to_string(), sha256: sha }]);
    let p = load(&f, &BTreeMap::new(), &st, &Schema::default()).unwrap();
    assert!(p.builds[0].inputs[0].cached);
    assert!(!p.builds[0].inputs[1].cached);
    assert!(p.render(&st).contains("1 to run, 1 cached"));

    // An edited output is no longer cached.
    std::fs::write(&out, b"edited").unwrap();
    assert!(!load(&f, &BTreeMap::new(), &st, &Schema::default()).unwrap().builds[0].inputs[0].cached);
    std::fs::write(&out, b"exported").unwrap();
    // An edited input changes the key.
    stub_file(&d.0.join("in/a.hstb"), 4, 3, 1);
    assert!(!load(&f, &BTreeMap::new(), &st, &Schema::default()).unwrap().builds[0].inputs[0].cached);
}

#[test]
fn state_round_trips_and_refuses_garbage() {
    let d = TempDir::new("state");
    let p = d.0.join("s.tidestate.toml");
    assert_eq!(State::load(&p, &d.0).unwrap().builds.len(), 0, "missing state is empty");
    let mut st = State::load(&p, &d.0).unwrap();
    st.approve("b", "review", &d.0.join("in/a.hstb"), "k");
    st.record("b", &d.0.join("in/a.hstb"), "k", vec![OutputState { path: "out/o".into(), sha256: "s".into() }]);
    st.save(&p).unwrap();
    assert_eq!(State::load(&p, &d.0).unwrap(), st);
    std::fs::write(&p, "format = 3\nbogus = 2\n").unwrap();
    assert!(State::load(&p, &d.0).is_err(), "unknown fields are an error, not a silent reset");
    std::fs::write(&p, "format = 9\n").unwrap();
    assert!(State::load(&p, &d.0).unwrap_err().contains("format 9"));
}

/// Issue #12: nothing in the state or the key depends on where the project is.
#[test]
fn a_moved_project_keeps_its_cache_and_approvals() {
    const PER_FILE: &str = r##"
hadal {
  required_commands {
    stub = 1
  }
}
source "folder" "in" {
  path = "in"
}

build "b" {
  sources = ["source.folder.in"]

  step "stub" "open" {
    command "stub.set_tint" {
      color = "${input.path} in ${input.dir}"
    }
    recipe = "look.hcl"
  }

  pause "review" {
    message  = "check"
    approval = "per_file"
  }

  post-processor "export" {
    path = "out/${input.stem}.hstb"
  }
}
"##;
    let parent = TempDir::new("move");
    let (here, there) = (parent.0.join("here"), parent.0.join("deeper/there"));
    let project = |dir: &Path| {
        std::fs::create_dir_all(dir.join("in")).unwrap();
        std::fs::create_dir_all(dir.join("out")).unwrap();
        stub_file(&dir.join("in/a.hstb"), 4, 3, 0);
        std::fs::write(dir.join("out/a.hstb"), b"exported").unwrap();
        std::fs::write(dir.join("w.tide.hcl"), PER_FILE).unwrap();
        // The key hashes the recipe's contents (issue #106): the same bytes in both places.
        std::fs::write(dir.join("look.hcl"), "# a recipe\n").unwrap();
        dir.join("w.tide.hcl")
    };
    let f = project(&here);
    let mut st = State::new(&here);
    let p = load(&f, &BTreeMap::new(), &st, &Schema::default()).unwrap();
    let a = p.builds[0].inputs[0].clone();
    // The step that runs still gets absolute paths; only the key and the state are relative.
    assert_eq!(
        a.steps[0].recipe.as_ref().unwrap().args["path"],
        command_registry::Value::Text(here.join("look.hcl").display().to_string())
    );
    let out = here.join("out/a.hstb");
    let sha = abyss_hadal_tide::state::sha256_file(&out).unwrap();
    st.record("b", &a.path, &a.key, vec![OutputState { path: out.display().to_string(), sha256: sha }]);
    st.approve("b", "review", &a.path, &a.key);
    let state_file = here.join("w.tidestate.toml");
    st.save(&state_file).unwrap();
    let text = std::fs::read_to_string(&state_file).unwrap();
    assert!(text.contains("[builds.b.inputs.\"in/a.hstb\"]") && text.contains("path = \"out/a.hstb\""), "{text}");
    assert!(text.contains(&format!("[builds.b.approvals.review]\n\"in/a.hstb\" = \"{}\"", a.key)) && !text.contains("here"), "{text}");

    // The same project somewhere else, with the state file copied along.
    let f2 = project(&there);
    std::fs::copy(&state_file, there.join("w.tidestate.toml")).unwrap();
    let st2 = State::load(&there.join("w.tidestate.toml"), &there).unwrap();
    let p2 = load(&f2, &BTreeMap::new(), &st2, &Schema::default()).unwrap();
    let a2 = &p2.builds[0].inputs[0];
    assert_eq!(a2.key, a.key, "the key does not depend on the folder");
    assert!(a2.cached);
    assert!(st2.approved("b", "review", &a2.path, &a2.key));
    // A changed output there is still noticed.
    std::fs::write(there.join("out/a.hstb"), b"edited").unwrap();
    assert!(!load(&f2, &BTreeMap::new(), &st2, &Schema::default()).unwrap().builds[0].inputs[0].cached);
}

#[test]
fn a_format_1_state_is_read_and_its_paths_made_relative() {
    let d = TempDir::new("state1");
    let p = d.0.join("s.tidestate.toml");
    let abs = |rel: &str| d.0.join(rel).display().to_string().replace('\\', "\\\\");
    let old = format!(
        "format = 1\n\n[builds.b]\napproved = [\"gate\", \"review={a}\"]\n\n[builds.b.inputs.\"{a}\"]\nkey = \"k\"\n\n[[builds.b.inputs.\"{a}\".outputs]]\npath = \"{o}\"\nsha256 = \"s\"\n",
        a = abs("in/a.hstb"),
        o = abs("out/a.hstb"),
    );
    std::fs::write(&p, old).unwrap();
    let st = State::load(&p, &d.0).unwrap();
    assert!(st.builds["b"].approvals.is_empty(), "approvals that name no content are dropped");
    let i = &st.builds["b"].inputs["in/a.hstb"];
    assert_eq!((i.key.as_str(), i.outputs[0].path.as_str()), ("k", "out/a.hstb"));
    st.save(&p).unwrap();
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains("format = 3") && !text.contains("approved"), "{text}");
}

/// Format 2 approvals name a pause or a path, never content (issue #48): they are asked for
/// again, while the finished inputs stay recorded.
#[test]
fn a_format_2_state_keeps_its_inputs_and_drops_its_approvals() {
    let d = TempDir::new("state2");
    let p = d.0.join("s.tidestate.toml");
    std::fs::write(
        &p,
        "format = 2\n\n[builds.b]\napproved = [\"gate\", \"review=in/a.hstb\"]\n\n[builds.b.inputs.\"in/a.hstb\"]\nkey = \"k\"\noutputs = []\n",
    )
    .unwrap();
    let st = State::load(&p, &d.0).unwrap();
    assert!(st.builds["b"].approvals.is_empty());
    assert!(st.is_cached("b", &d.0.join("in/a.hstb"), "k"));
    st.save(&p).unwrap();
    assert_eq!(State::load(&p, &d.0).unwrap(), st);
}

#[test]
fn an_approval_covers_one_input_with_one_key() {
    let (a, b) = (Path::new("in/a"), Path::new("in/b"));
    let mut st = State::default();
    st.approve("b", "review", a, "k1");
    st.approve("b", "review", b, "k1");
    assert!(st.approved("b", "review", a, "k1"));
    assert!(!st.approved("b", "review", a, "k2") && !st.approved("b", "other", a, "k1") && !st.approved("c", "review", a, "k1"));
    // a changed, b is gone: both approvals are dropped, and a's old key does not come back.
    st.retain_approvals("b", [(a, "k2")].into_iter(), false);
    assert!(!st.approved("b", "review", a, "k1") && !st.approved("b", "review", b, "k1"));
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
    command "a" {}
  }
  post-processor "upload" {}
}
"##,
    );
    assert!(errs.iter().any(|e| e.contains("policy `p` has no rules")), "{errs:?}");
    let errs = errors(
        r##"
source "folder" "in" { path = "in" }
build "b" {
  sources = ["source.folder.nope"]
  post-processor "checksum" {}
  step "raster" "x" {
    command "a" {}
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
    command "stub.invert" {
      version = 1
    }
    colour = "#fff"
  }
}
"##,
    );
    for want in [
        "step `empty`: needs `command` blocks or a `recipe`",
        "command `stub.invert`: `version` does not go in a `command` block",
        "unknown attribute `colour`",
    ] {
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
    let p = load(&f, &BTreeMap::new(), &State::default(), &Schema::default()).unwrap();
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
    let p = load(&f, &BTreeMap::new(), &State::default(), &Schema::default()).unwrap();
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

/// Issue #106: the key hashed the recipe's path only, so an edited recipe left every input
/// cached. Now its contents are in the key, and a missing recipe fails the plan.
#[test]
fn an_edited_recipe_changes_the_key_and_a_missing_one_fails_the_plan() {
    const RECIPE: &str = r##"
source "folder" "in" {
  path = "in"
}

build "b" {
  sources = ["source.folder.in"]

  step "stub" "look" {
    recipe = "look.hcl"
  }

  step "stub" "again" {
    recipe = "look.hcl"
  }
}
"##;
    let (d, f) = setup("recipe-key", RECIPE);
    let key = || load(&f, &BTreeMap::new(), &State::new(&d.0), &Schema::default()).map(|p| p.builds[0].inputs[0].key.clone());
    let e = key().unwrap_err();
    // One error per recipe, though two steps and two inputs use it.
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("build.b.step.stub.look.recipe") && e[0].contains("look.hcl"), "{e:?}");
    std::fs::write(d.0.join("look.hcl"), "recipe {}\n").unwrap();
    let before = key().unwrap();
    assert_eq!(key().unwrap(), before, "same recipe, same key");
    std::fs::write(d.0.join("look.hcl"), "recipe {}\n# edited\n").unwrap();
    assert_ne!(key().unwrap(), before, "an edited recipe must rerun its inputs");
}

/// Issue #46: outputs of another hadal build, or of another version of an engine the input uses,
/// read as cached.
#[test]
fn the_key_covers_the_shell_build_and_the_engines_an_input_uses() {
    let (_d, f) = setup("shell-key", WF);
    let app = |id: &str, ext: &str, port: &str| AppSchema { id: id.into(), file_types: vec![ext.into()], ports: vec![port.into()] };
    let engine = |port: &str, version: &str| EngineSchema { port: port.into(), version: Some(version.into()), device: None, error: None };
    let shell = Schema {
        build: "0.1.0+aaa".into(),
        // `stub` runs the steps, `viewer` only opens the input, `other` has nothing to do with it.
        apps: vec![app("stub", "x", "stub"), app("viewer", "hstb", "decode"), app("other", "y", "other")],
        engines: vec![engine("decode", "d 1"), engine("other", "o 1"), engine("stub", "s 1")],
        ..Schema::default()
    };
    let key = |s: &Schema| load(&f, &BTreeMap::new(), &State::default(), s).unwrap().builds[0].inputs[0].key.clone();
    let before = key(&shell);
    assert_eq!(key(&shell), before);
    let with = |change: &dyn Fn(&mut Schema)| {
        let mut s = shell.clone();
        change(&mut s);
        key(&s)
    };
    assert_ne!(with(&|s| s.build = "0.1.0+bbb".into()), before, "another build");
    assert_ne!(with(&|s| s.engines[2] = engine("stub", "s 2")), before, "the steps' engine");
    // Issue #203: devices may give slightly different pixels (ADR-048).
    let on_gpu = with(&|s| s.engines[2].device = Some("gpu:10de:2684:0 580.1".into()));
    assert_ne!(on_gpu, before, "another device");
    assert_ne!(with(&|s| s.engines[2].device = Some("gpu:10de:2684:0 581.0".into())), on_gpu, "another driver");
    assert_ne!(with(&|s| s.engines[0] = engine("decode", "d 2")), before, "the engine that opens the file");
    assert_ne!(with(&|s| s.engines[2].version = None), before, "an engine that cannot say");
    assert_eq!(with(&|s| s.engines[1] = engine("other", "o 2")), before, "an engine the input does not use");
}

fn watching(wf: &str) -> String {
    wf.replace("source \"folder\"", "source \"watch\"").replace("source.folder.in", "source.watch.in")
}

/// A watch folder is a folder to `tide plan`; an export the watch would pick up is refused.
#[test]
fn a_watch_source_lists_its_folder_and_must_not_catch_its_own_exports() {
    let (d, wf) = setup("watch-source", &watching(WF));
    let st = State::new(&d.0);
    assert_eq!(load(&wf, &BTreeMap::new(), &st, &Schema::default()).unwrap().builds[0].inputs.len(), 2);
    std::fs::write(&wf, watching(WF).replace("out/$", "in/$")).unwrap();
    let errs = load(&wf, &BTreeMap::new(), &st, &Schema::default()).unwrap_err().join("; ");
    assert!(errs.contains("source.watch.in watches"), "{errs}");
    // Same folder, but a name the glob does not match.
    std::fs::write(&wf, watching(WF).replace("out/${input.stem}.done.hstb", "in/${input.stem}.done")).unwrap();
    assert!(load(&wf, &BTreeMap::new(), &st, &Schema::default()).is_ok());
}

/// A run over some files plans those only, and leaves other runs' approvals alone.
#[test]
fn a_partial_plan_holds_its_files_and_keeps_other_approvals() {
    let (d, wf) = setup("partial", &watching(WF));
    let mut st = State::new(&d.0);
    let (a, b) = (d.0.join("in/a.hstb"), d.0.join("in/b.hstb"));
    let only = std::collections::BTreeSet::from([normalize(&b)]);
    let plan = abyss_hadal_tide::load_files(&wf, &BTreeMap::new(), &st, &Schema::default(), Some(&only)).unwrap();
    assert!(plan.partial);
    assert_eq!(plan.builds[0].inputs.iter().map(|i| i.path.clone()).collect::<Vec<_>>(), [normalize(&b)]);
    st.approve("b", "review", &a, "k1");
    st.approve("b", "review", &b, "old");
    st.retain_approvals("b", [(b.as_path(), "new")].into_iter(), true);
    assert!(st.approved("b", "review", &a, "k1") && !st.approved("b", "review", &b, "old"));
}

const CHECKED: &str = r##"
source "folder" "in" {
  path = "in"
  glob = "*.hstb"
}
policy "web_safe" {
  rule "max_width" {
    condition = output.width <= 2048 && output.format == "hstb"
    message   = "at most 2048 wide"
  }
  rule "small" {
    condition = output.bytes < 1000
    level     = "warn"
  }
}
build "b" {
  sources = ["source.folder.in"]
  post-processor "export" {
    path   = "out/${input.name}"
    policy = ["web_safe"]
  }
}
"##;

/// Issue #17: a policy is part of the work, so changing one reruns the inputs it checks.
#[test]
fn an_export_names_its_policies_and_the_key_covers_them() {
    let key = |wf: &str| {
        let (_d, f) = setup("policy", wf);
        let p = load(&f, &BTreeMap::new(), &State::default(), &Schema::default()).unwrap();
        (p.builds[0].inputs[0].key.clone(), p.render(&State::default()))
    };
    let (checked, text) = key(CHECKED);
    assert!(text.contains("(policy web_safe)"), "{text}");
    assert_eq!(checked, key(CHECKED).0, "the same workflow has the same key");
    assert_ne!(checked, key(&CHECKED.replace("2048 &&", "1024 &&")).0);
    assert_ne!(checked, key(&CHECKED.replace("\"warn\"", "\"error\"")).0);
    // A policy no export names changes nothing.
    let unused = CHECKED.replace("    policy = [\"web_safe\"]\n", "");
    assert_eq!(key(&unused).0, key(&unused.replace("2048 &&", "1024 &&")).0);
}

#[test]
fn policy_mistakes_are_found_before_anything_runs() {
    for (from, to, want) in [
        ("[\"web_safe\"]", "[\"web_saef\"]", "policy `web_saef` is not declared"),
        ("[\"web_safe\"]", "\"web_safe\"", "`policy` must be a list of policy names"),
        ("[\"web_safe\"]", "[]", "`policy` must be a list of policy names"),
        ("output.bytes", "output.color_space", "`output.color_space` is not known (known: bytes, format, height, width)"),
        ("output.bytes", "var.max", "`var` is not available in a policy"),
        ("\"warn\"", "\"soft\"", "`level` must be \"error\" or \"warn\""),
        ("message ", "mesage ", "unknown attribute `mesage`"),
        ("condition = output.bytes < 1000", "", "rule `small`: missing `condition`"),
        ("rule \"small\"", "rule \"max_width\"", "rule `max_width` declared twice"),
        ("rule \"small\"", "rules \"small\"", "unknown block `rules`"),
        (
            "build \"b\"",
            "policy \"web_safe\" {\n  rule \"r\" {\n    condition = true\n  }\n}\nbuild \"b\"",
            "policy `web_safe` declared twice",
        ),
    ] {
        assert!(CHECKED.contains(from), "{from}");
        let errs = errors(&CHECKED.replace(from, to));
        assert!(errs.iter().any(|e| e.contains(want)), "{want}: {errs:?}");
    }
}
