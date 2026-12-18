//! Validation, load-time resolution, plan and policy checks over the suite model.

use crate::expr::{eval, Scope, Value};
use crate::model::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Apps that can run steps in this spike. The real list comes from the command registry.
pub const KNOWN_APPS: &[&str] = &["raw", "raster", "generative", "pdf", "vector", "video", "audio"];
pub const KNOWN_SOURCES: &[&str] = &["folder"];
pub const KNOWN_POST: &[&str] = &["export", "checksum"];

/// Scope used while loading a workflow: `var.*` and the `file()` function.
pub struct LoadScope {
    pub vars: BTreeMap<String, Value>,
    pub base_dir: PathBuf,
}

impl Scope for LoadScope {
    fn root(&self, name: &str) -> Option<Value> {
        (name == "var").then(|| Value::Object(self.vars.clone()))
    }
    fn call(&self, name: &str, args: Vec<Value>) -> Result<Value, String> {
        match (name, args.as_slice()) {
            ("file", [Value::Str(p)]) => {
                let path = self.base_dir.join(p);
                std::fs::read_to_string(&path).map(Value::Str).map_err(|e| format!("file({p:?}): {e}"))
            }
            ("file", _) => Err("file() takes one string".into()),
            (other, _) => Err(format!("unknown function `{other}`")),
        }
    }
}

/// Scope used when a policy runs: only `output.*`.
pub struct OutputScope(pub Value);

impl Scope for OutputScope {
    fn root(&self, name: &str) -> Option<Value> {
        (name == "output").then(|| self.0.clone())
    }
    fn call(&self, name: &str, _: Vec<Value>) -> Result<Value, String> {
        Err(format!("function `{name}` is not available in policies"))
    }
}

/// Structural checks that need no evaluation.
pub fn validate(wf: &Workflow) -> Vec<String> {
    let mut errs = vec![];
    let mut seen = BTreeSet::new();
    for s in &wf.sources {
        if !seen.insert(s.address()) {
            errs.push(format!("{} declared twice", s.address()));
        }
        if !KNOWN_SOURCES.contains(&s.kind.as_str()) {
            errs.push(format!("{}: unknown source type `{}`", s.address(), s.kind));
        }
    }
    let policies: BTreeSet<&str> = wf.policies.iter().map(|p| p.name.as_str()).collect();
    for b in &wf.builds {
        if b.sources.is_empty() {
            errs.push(format!("build `{}` has no sources", b.name));
        }
        for s in &b.sources {
            if !seen.contains(s) {
                errs.push(format!("build `{}`: `{s}` is not declared", b.name));
            }
        }
        for item in &b.items {
            match item {
                BuildItem::Step(st) if !KNOWN_APPS.contains(&st.app.as_str()) => {
                    errs.push(format!("build `{}` step `{}`: unknown app `{}`", b.name, st.name, st.app))
                }
                BuildItem::PostProcessor { kind, attrs } => {
                    if !KNOWN_POST.contains(&kind.as_str()) {
                        errs.push(format!("build `{}`: unknown post-processor `{kind}`", b.name));
                    }
                    if let Some(crate::expr::Expr::Array(ps)) = attrs.get("policy") {
                        for p in ps {
                            if let crate::expr::Expr::Str(name) = p {
                                if !policies.contains(name.as_str()) {
                                    errs.push(format!("build `{}`: policy `{name}` is not declared", b.name));
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    errs
}

/// Variable values: defaults, overridden by `-var` style overrides. Missing ones are errors.
pub fn resolve_vars(wf: &Workflow, overrides: &BTreeMap<String, String>) -> Result<BTreeMap<String, Value>, Vec<String>> {
    let mut errs = vec![];
    for k in overrides.keys() {
        if !wf.variables.contains_key(k) {
            errs.push(format!("-var {k}: no such variable"));
        }
    }
    // Defaults may not reference other variables (same rule as Terraform).
    let empty = LoadScope { vars: BTreeMap::new(), base_dir: PathBuf::new() };
    let mut vars = BTreeMap::new();
    for (name, v) in &wf.variables {
        let value = match (overrides.get(name), &v.default) {
            (Some(o), _) => Value::Str(o.clone()),
            (None, Some(d)) => match eval(d, &empty) {
                Ok(val) => val,
                Err(e) => {
                    errs.push(format!("variable `{name}` default: {e}"));
                    continue;
                }
            },
            (None, None) => {
                errs.push(format!("variable `{name}` has no default; pass -var {name}=..."));
                continue;
            }
        };
        vars.insert(name.clone(), value);
    }
    if errs.is_empty() { Ok(vars) } else { Err(errs) }
}

#[derive(Debug)]
pub struct PlannedTask {
    pub input: PathBuf,
    pub item: String,
    pub detail: BTreeMap<String, Value>,
}

#[derive(Debug)]
pub struct BuildPlan {
    pub build: String,
    pub inputs: Vec<PathBuf>,
    pub tasks: Vec<PlannedTask>,
    pub pauses: Vec<String>,
    pub post: Vec<(String, BTreeMap<String, Value>)>,
}

fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p),
    }
}

fn eval_attrs(attrs: &BTreeMap<String, crate::expr::Expr>, scope: &LoadScope, ctx: &str, errs: &mut Vec<String>) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for (k, e) in attrs {
        match eval(e, scope) {
            Ok(v) => {
                out.insert(k.clone(), v);
            }
            Err(err) => errs.push(format!("{ctx}.{k}: {err}")),
        }
    }
    out
}

fn list_source(src: &Source, scope: &LoadScope, errs: &mut Vec<String>) -> Vec<PathBuf> {
    let attrs = eval_attrs(&src.attrs, scope, &src.address(), errs);
    let Some(path) = attrs.get("path").and_then(Value::as_str) else {
        errs.push(format!("{}: `path` must be a string", src.address()));
        return vec![];
    };
    let dir = {
        let p = expand_home(path);
        if p.is_relative() { scope.base_dir.join(p) } else { p }
    };
    let glob = attrs.get("glob").and_then(Value::as_str).unwrap_or("*");
    let matcher = match globset::Glob::new(glob) {
        Ok(g) => g.compile_matcher(),
        Err(e) => {
            errs.push(format!("{}: bad glob: {e}", src.address()));
            return vec![];
        }
    };
    let mut files: Vec<PathBuf> = match std::fs::read_dir(&dir) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.file_name().is_some_and(|n| matcher.is_match(Path::new(n))))
            .collect(),
        Err(e) => {
            errs.push(format!("{}: {}: {e}", src.address(), dir.display()));
            vec![]
        }
    };
    files.sort();
    files
}

/// Resolve every load-time expression and expand each build into per-file tasks.
pub fn plan(wf: &Workflow, scope: &LoadScope) -> Result<Vec<BuildPlan>, Vec<String>> {
    let mut errs = vec![];
    let mut plans = vec![];
    for b in &wf.builds {
        let mut inputs = vec![];
        for addr in &b.sources {
            if let Some(src) = wf.sources.iter().find(|s| &s.address() == addr) {
                inputs.extend(list_source(src, scope, &mut errs));
            }
        }
        let mut steps = vec![];
        let mut pauses = vec![];
        let mut post = vec![];
        for item in &b.items {
            match item {
                BuildItem::Step(st) => {
                    let ctx = format!("build.{}.step.{}.{}", b.name, st.app, st.name);
                    let mut detail = eval_attrs(&st.attrs, scope, &ctx, &mut errs);
                    if let Some(r) = st.restart {
                        detail.insert("restart.attempts".into(), Value::Number(r.attempts as f64));
                    }
                    steps.push((format!("{}.{}", st.app, st.name), detail));
                }
                BuildItem::Pause { name, message } => match eval(message, scope) {
                    Ok(m) => {
                        pauses.push(format!("{name}: {m}"));
                        steps.push((format!("pause.{name}"), BTreeMap::new()));
                    }
                    Err(e) => errs.push(format!("pause `{name}`: {e}")),
                },
                BuildItem::PostProcessor { kind, attrs } => {
                    let ctx = format!("build.{}.post-processor.{kind}", b.name);
                    post.push((kind.clone(), eval_attrs(attrs, scope, &ctx, &mut errs)));
                }
            }
        }
        // Per-file runs: every step runs once per input, in order. A pause is a barrier
        // across all inputs, so tasks before it finish for every file first.
        let mut tasks = vec![];
        for segment in steps.split(|(n, _)| n.starts_with("pause.")) {
            for input in &inputs {
                for (name, detail) in segment {
                    tasks.push(PlannedTask { input: input.clone(), item: name.clone(), detail: detail.clone() });
                }
            }
        }
        plans.push(BuildPlan { build: b.name.clone(), inputs, tasks, pauses, post });
    }
    if errs.is_empty() { Ok(plans) } else { Err(errs) }
}

/// Run a policy's rules against one output's metadata.
pub fn check_policy(policy: &Policy, output: Value) -> Vec<(String, Result<bool, String>)> {
    let scope = OutputScope(output);
    policy
        .rules
        .iter()
        .map(|r| {
            let res = match eval(&r.condition, &scope) {
                Ok(Value::Bool(b)) => Ok(b),
                Ok(v) => Err(format!("condition gave {v}, expected a bool")),
                Err(e) => Err(e),
            };
            (r.name.clone(), res)
        })
        .collect()
}
