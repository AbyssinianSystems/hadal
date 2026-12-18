use hcl_workflow::expr::Value;
use hcl_workflow::model::BuildItem;
use hcl_workflow::{parse_workflow, plan};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(name)
}

fn load(src: &str) -> Result<Vec<plan::BuildPlan>, Vec<String>> {
    let wf = parse_workflow(src)?;
    let errs = plan::validate(&wf);
    if !errs.is_empty() {
        return Err(errs);
    }
    let vars = plan::resolve_vars(&wf, &BTreeMap::new())?;
    plan::plan(&wf, &plan::LoadScope { vars, base_dir: fixture("") })
}

fn obj(pairs: &[(&str, Value)]) -> Value {
    Value::Object(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
}

#[test]
fn portrait_fixture_parses_into_ordered_model() {
    let src = std::fs::read_to_string(fixture("portrait.wf.hcl")).unwrap();
    let wf = parse_workflow(&src).unwrap();
    let kinds: Vec<String> = wf.builds[0]
        .items
        .iter()
        .map(|i| match i {
            BuildItem::Step(s) => format!("step:{}.{}", s.app, s.name),
            BuildItem::Pause { name, .. } => format!("pause:{name}"),
            BuildItem::PostProcessor { kind, .. } => format!("post:{kind}"),
        })
        .collect();
    assert_eq!(
        kinds,
        ["step:raw.develop", "step:raster.retouch", "pause:review", "step:generative.background", "post:export", "post:checksum"]
    );
    let plans = load(&src).unwrap();
    assert_eq!(plans[0].inputs.len(), 3, "glob *.CR3 must skip notes.txt");
    assert_eq!(plans[0].tasks.len(), 9);
    // Pause is a barrier: all pre-pause tasks precede the first post-pause task.
    let first_gen = plans[0].tasks.iter().position(|t| t.item.starts_with("generative")).unwrap();
    assert!(plans[0].tasks[..first_gen].iter().all(|t| !t.item.starts_with("generative")));
    assert_eq!(first_gen, 6);
}

#[test]
fn policy_conditions_stay_unevaluated_until_export() {
    let src = std::fs::read_to_string(fixture("portrait.wf.hcl")).unwrap();
    let wf = parse_workflow(&src).unwrap();
    let policy = &wf.policies[0];
    let good = obj(&[
        ("color_space", Value::Str("sRGB".into())),
        ("exif", obj(&[("has_gps", Value::Bool(false))])),
        ("width", Value::Number(2048.0)),
        ("height", Value::Number(1365.0)),
    ]);
    assert!(plan::check_policy(policy, good).iter().all(|(_, r)| r == &Ok(true)));

    let bad = obj(&[
        ("color_space", Value::Str("AdobeRGB".into())),
        ("exif", obj(&[("has_gps", Value::Bool(true))])),
        ("width", Value::Number(4000.0)),
        ("height", Value::Number(3000.0)),
    ]);
    let res = plan::check_policy(policy, bad);
    assert_eq!(res.iter().filter(|(_, r)| r == &Ok(false)).count(), 3);

    // Missing metadata is an error, not a silent pass.
    let missing = obj(&[("color_space", Value::Str("sRGB".into()))]);
    let res = plan::check_policy(policy, missing);
    assert!(matches!(&res[1].1, Err(e) if e.contains("output.exif")), "{res:?}");
}

#[test]
fn heredoc_and_interpolation() {
    let src = r#"
variable "n" { default = 3 }
source "folder" "f" { path = "card" }
build "b" {
  sources = [source.folder.f]
  step "pdf" "note" {
    text = <<EOT
count ${var.n}
EOT
    label = "x${var.n * 2}y"
  }
}
"#;
    let plans = load(src).unwrap();
    let d = &plans[0].tasks[0].detail;
    assert_eq!(d["text"], Value::Str("count 3\n".into()));
    assert_eq!(d["label"], Value::Str("x6y".into()));
}

fn errs(src: &str) -> String {
    load(src).unwrap_err().join("\n")
}

#[test]
fn errors_are_collected_not_first_only() {
    let e = errs(
        r#"
source "folder" "a" { path = "card" }
source "tape" "b" { path = "x" }
build "b" {
  sources = ["source.folder.missing"]
  step "photoshop" "x" {}
  post-processor "export" { policy = ["nope"] }
}
"#,
    );
    for want in ["unknown source type `tape`", "`source.folder.missing` is not declared", "unknown app `photoshop`", "policy `nope` is not declared"] {
        assert!(e.contains(want), "missing `{want}` in:\n{e}");
    }
}

#[test]
fn out_of_scope_features_are_rejected_with_reasons() {
    let e = errs("build \"b\" {\n  step \"raw\" \"s\" { x = [for v in [1] : v] }\n}");
    assert!(e.contains("`for` expressions are not in workflow v0"), "{e}");
    let e = errs("build \"b\" {\n  step \"raw\" \"s\" { x = \"%{ if true }y%{ endif }\" }\n}");
    assert!(e.contains("template directives"), "{e}");
    let e = errs(r#"resource "x" "y" {}"#);
    assert!(e.contains("unknown block type `resource`"), "{e}");
}

#[test]
fn runtime_errors_name_the_attribute() {
    let e = errs(
        r#"
source "folder" "f" { path = "card" }
build "b" {
  sources = ["source.folder.f"]
  step "raw" "d" { recipe = file("recipes/missing.hcl") }
  step "raw" "e" { x = var.nope }
  step "raw" "g" { y = upper("a") }
}
"#,
    );
    assert!(e.contains("build.b.step.raw.d.recipe: file(\"recipes/missing.hcl\")"), "{e}");
    assert!(e.contains("build.b.step.raw.e.x: `var.nope` is not defined"), "{e}");
    assert!(e.contains("unknown function `upper`"), "{e}");
}

#[test]
fn variables_need_values() {
    let wf = parse_workflow(r#"variable "shoot" {}"#).unwrap();
    let e = plan::resolve_vars(&wf, &BTreeMap::new()).unwrap_err().join("\n");
    assert!(e.contains("pass -var shoot="), "{e}");
    let mut o = BTreeMap::new();
    o.insert("typo".to_string(), "x".to_string());
    o.insert("shoot".to_string(), "x".to_string());
    let e = plan::resolve_vars(&wf, &o).unwrap_err().join("\n");
    assert!(e.contains("-var typo: no such variable"), "{e}");
}

#[test]
fn single_line_nested_blocks_are_invalid_hcl() {
    // The example in docs/workflow-language.md writes `on_failure { restart { attempts = 2 } }`.
    // HCL only allows a single attribute in a one-line block, so that syntax does not parse.
    let e = parse_workflow(r#"build "b" { step "raw" "d" { on_failure { restart { attempts = 2 } } } }"#).unwrap_err();
    assert!(e[0].contains("line 1"), "{e:?}");
}

#[test]
fn hcl_edit_keeps_spans_for_semantic_errors() {
    // hcl::parse drops source positions, so semantic errors (unknown app, missing source)
    // cannot point at a line. hcl-edit keeps byte spans; the real parser should walk it.
    use hcl_edit::Span;
    let src = "source \"folder\" \"a\" {}\n\nbuild \"b\" {\n  step \"photoshop\" \"x\" {}\n}\n";
    let body = hcl_edit::parser::parse_body(src).unwrap();
    let build = body.get_blocks("build").next().unwrap();
    let step = build.body.get_blocks("step").next().unwrap();
    let start = step.span().unwrap().start;
    let line = src[..start].matches('\n').count() + 1;
    assert_eq!(line, 4);
}

#[test]
fn parse_speed_on_a_large_workflow() {
    // 500 builds x 10 steps: a far bigger file than any real workflow.
    let mut src = String::from("source \"folder\" \"f\" { path = \"card\" }\n");
    for b in 0..500 {
        src.push_str(&format!("build \"b{b}\" {{\n  sources = [\"source.folder.f\"]\n"));
        for s in 0..10 {
            src.push_str(&format!("  step \"raw\" \"s{s}\" {{ exposure = {s} * 0.1 }}\n"));
        }
        src.push_str("}\n");
    }
    let t = std::time::Instant::now();
    let wf = parse_workflow(&src).unwrap();
    let elapsed = t.elapsed();
    assert_eq!(wf.builds.len(), 500);
    eprintln!("parsed {} KB, 5000 steps, in {:?}", src.len() / 1024, elapsed);
    assert!(elapsed.as_secs_f64() < 2.0);
}
