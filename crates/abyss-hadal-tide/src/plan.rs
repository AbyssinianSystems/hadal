// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Validation, variable resolution and the plan: every build expanded into per-file work, each
//! input with a content-hash key so unchanged work shows as cached.

use crate::expr::{Expr, Scope, Value, eval};
use crate::model::*;
use crate::state::State;
use abyss_hadal_core::recipe::encode_commands;
use command_registry::{Invocation, Value as Arg};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Apps that can run steps. Shell 0.1 has the stub app only; later this comes from each app's
/// command registry.
pub const KNOWN_APPS: &[&str] = &["stub"];
pub const KNOWN_SOURCES: &[&str] = &["folder"];
pub const KNOWN_POST: &[&str] = &["export", "checksum"];

/// Bumped when the meaning of a key changes, so old state never counts as cached.
const KEY_FORMAT: &str = "tide-key-1";

/// What expressions see: `var.*`, per file `input.*`, and `file()`.
pub struct LoadScope {
    pub vars: BTreeMap<String, Value>,
    pub base_dir: PathBuf,
    pub input: Option<Value>,
}

impl Scope for LoadScope {
    fn root(&self, name: &str) -> Option<Value> {
        match name {
            "var" => Some(Value::Object(self.vars.clone())),
            "input" => self.input.clone(),
            _ => None,
        }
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
    let mut builds = BTreeSet::new();
    for b in &wf.builds {
        if !builds.insert(&b.name) {
            errs.push(format!("build `{}` declared twice", b.name));
        }
        if b.sources.is_empty() {
            errs.push(format!("build `{}` has no sources", b.name));
        }
        for s in &b.sources {
            if !seen.contains(s) {
                errs.push(format!("build `{}`: `{s}` is not declared", b.name));
            }
        }
        let mut pauses = BTreeSet::new();
        let mut exported = false;
        let mut post_seen = false;
        for item in &b.items {
            match item {
                BuildItem::Step(st) => {
                    if !KNOWN_APPS.contains(&st.app.as_str()) {
                        errs.push(format!("build `{}` step `{}`: unknown app `{}`", b.name, st.name, st.app));
                    }
                    if post_seen {
                        errs.push(format!("build `{}` step `{}`: steps must come before post-processors", b.name, st.name));
                    }
                }
                BuildItem::Pause { name, .. } => {
                    if !pauses.insert(name) {
                        errs.push(format!("build `{}`: pause `{name}` declared twice", b.name));
                    }
                    if post_seen {
                        errs.push(format!("build `{}` pause `{name}`: pauses must come before post-processors", b.name));
                    }
                }
                BuildItem::PostProcessor { kind, attrs } => {
                    post_seen = true;
                    match kind.as_str() {
                        "export" => {
                            exported = true;
                            if !attrs.contains_key("path") {
                                errs.push(format!("build `{}`: post-processor `export` needs `path`", b.name));
                            }
                        }
                        "checksum" if !exported => {
                            errs.push(format!("build `{}`: post-processor `checksum` needs an `export` before it", b.name))
                        }
                        k if !KNOWN_POST.contains(&k) => errs.push(format!("build `{}`: unknown post-processor `{k}`", b.name)),
                        _ => {}
                    }
                    for k in attrs.keys().filter(|k| !(kind == "export" && *k == "path")) {
                        errs.push(format!("build `{}` post-processor `{kind}`: unknown attribute `{k}`", b.name));
                    }
                }
            }
        }
    }
    errs
}

/// Variable values: defaults, overridden by `-var name=value`. Missing ones are errors.
pub fn resolve_vars(wf: &Workflow, overrides: &BTreeMap<String, String>) -> Result<BTreeMap<String, Value>, Vec<String>> {
    let mut errs = vec![];
    for k in overrides.keys() {
        if !wf.variables.contains_key(k) {
            errs.push(format!("-var {k}: no such variable"));
        }
    }
    // Defaults may not reference other variables (same rule as Terraform).
    let empty = LoadScope { vars: BTreeMap::new(), base_dir: PathBuf::new(), input: None };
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

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The workflow's folder: relative paths resolve against it.
    pub base_dir: PathBuf,
    pub builds: Vec<BuildPlan>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BuildPlan {
    pub name: String,
    pub pauses: Vec<PausePlan>,
    pub inputs: Vec<InputPlan>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PausePlan {
    pub name: String,
    pub message: String,
    pub approval: Approval,
}

/// How a pause is approved in a per-file run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Approval {
    /// One approval continues every file (a barrier). The default.
    #[default]
    Shared,
    /// Each file waits on its own; approved files continue and export, the rest keep waiting.
    PerFile,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InputPlan {
    pub path: PathBuf,
    /// Hash of the input's bytes and everything that will run on it.
    pub key: String,
    pub steps: Vec<StepPlan>,
    pub post: Vec<PostPlan>,
    /// The state holds this key and every output it recorded is unchanged on disk.
    pub cached: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepPlan {
    /// `app.name`.
    pub label: String,
    /// Number of pauses before this step: pauses split the build into segments.
    pub segment: usize,
    pub commands: Vec<Invocation>,
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PostPlan {
    Export {
        path: PathBuf,
    },
    /// Writes `<last export>.sha256`.
    Checksum,
}

fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p),
    }
}

fn absolute_in(base: &Path, p: &str) -> PathBuf {
    let p = expand_home(p);
    normalize(&if p.is_relative() { base.join(p) } else { p })
}

/// Removes `.` and `..` lexically (no symlinks resolved), so one file has one spelling in plans,
/// state keys and logs however the workflow wrote its path.
pub fn normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::Normal(_))) || !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// `p` relative to `base` when they share a root, for display; otherwise `p`.
pub fn relative(base: &Path, p: &Path) -> PathBuf {
    let (b, t): (Vec<_>, Vec<_>) = (base.components().collect(), p.components().collect());
    let common = b.iter().zip(&t).take_while(|(x, y)| x == y).count();
    if common == 0 {
        return p.to_path_buf();
    }
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    out
}

fn eval_str(e: &Expr, scope: &LoadScope, ctx: &str) -> Result<String, String> {
    match eval(e, scope).map_err(|err| format!("{ctx}: {err}"))? {
        Value::Str(s) => Ok(s),
        v => Err(format!("{ctx}: expected a string, got a {}", v.type_name())),
    }
}

fn list_source(src: &Source, scope: &LoadScope, errs: &mut Vec<String>) -> Vec<PathBuf> {
    let ctx = src.address();
    let path = match src.attrs.get("path").map(|e| eval_str(e, scope, &format!("{ctx}.path"))) {
        Some(Ok(p)) => p,
        Some(Err(e)) => {
            errs.push(e);
            return vec![];
        }
        None => {
            errs.push(format!("{ctx}: needs `path`"));
            return vec![];
        }
    };
    let glob = match src.attrs.get("glob").map(|e| eval_str(e, scope, &format!("{ctx}.glob"))) {
        Some(Ok(g)) => g,
        Some(Err(e)) => {
            errs.push(e);
            return vec![];
        }
        None => "*".into(),
    };
    for k in src.attrs.keys().filter(|k| *k != "path" && *k != "glob") {
        errs.push(format!("{ctx}: unknown attribute `{k}`"));
    }
    let dir = absolute_in(&scope.base_dir, &path);
    let matcher = match globset::Glob::new(&glob) {
        Ok(g) => g.compile_matcher(),
        Err(e) => {
            errs.push(format!("{ctx}: bad glob: {e}"));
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
            errs.push(format!("{ctx}: {}: {e}", dir.display()));
            vec![]
        }
    };
    files.sort();
    files
}

/// `input.*` for one file: `path`, `dir`, `name`, `stem`, `ext`.
pub fn input_value(p: &Path) -> Value {
    let s = |o: Option<&std::ffi::OsStr>| Value::Str(o.map(|x| x.to_string_lossy().into_owned()).unwrap_or_default());
    Value::Object(BTreeMap::from([
        ("path".to_string(), Value::Str(p.display().to_string())),
        ("dir".to_string(), s(p.parent().map(Path::as_os_str))),
        ("name".to_string(), s(p.file_name())),
        ("stem".to_string(), s(p.file_stem())),
        ("ext".to_string(), s(p.extension())),
    ]))
}

fn arg(v: Value, ctx: &str) -> Result<Arg, String> {
    Ok(match v {
        Value::Str(s) => Arg::Text(s),
        Value::Bool(b) => Arg::Bool(b),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Arg::Int(n as i64),
        Value::Number(n) => Arg::Float(n),
        v => return Err(format!("{ctx}: a command argument must be a string, number or bool, not a {}", v.type_name())),
    })
}

fn step_plan(b: &str, st: &Step, segment: usize, scope: &LoadScope, errs: &mut Vec<String>) -> StepPlan {
    let ctx = format!("build.{b}.step.{}.{}", st.app, st.name);
    let mut commands = vec![];
    for c in &st.commands {
        let mut inv = Invocation::new(&c.id, c.version);
        for (k, e) in &c.args {
            let cctx = format!("{ctx}.command.{}.{k}", c.id);
            match eval(e, scope).map_err(|err| format!("{cctx}: {err}")).and_then(|v| arg(v, &cctx)) {
                Ok(a) => inv = inv.arg(k, a),
                Err(e) => errs.push(e),
            }
        }
        commands.push(inv);
    }
    if let Some(r) = &st.recipe {
        match eval_str(r, scope, &format!("{ctx}.recipe")) {
            Ok(p) => commands
                .push(Invocation::new("recipe.apply", 1).arg("path", Arg::Text(absolute_in(&scope.base_dir, &p).display().to_string()))),
            Err(e) => errs.push(e),
        }
    }
    StepPlan { label: format!("{}.{}", st.app, st.name), segment, commands, attempts: st.restart.map_or(0, |r| r.attempts) }
}

fn key(input: &[u8], steps: &[StepPlan], post: &[PostPlan]) -> String {
    let mut h = Sha256::new();
    h.update(KEY_FORMAT.as_bytes());
    h.update((input.len() as u64).to_le_bytes());
    h.update(input);
    for s in steps {
        h.update(format!("\nstep {} segment {} attempts {}\n", s.label, s.segment, s.attempts).as_bytes());
        h.update(encode_commands(&s.commands).as_bytes());
    }
    for p in post {
        h.update(format!("\npost {p:?}").as_bytes());
    }
    hex(&h.finalize())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Resolves every expression and expands each build into per-file work, marking inputs whose
/// key and outputs match `state` as cached.
pub fn plan(wf: &Workflow, vars: BTreeMap<String, Value>, base_dir: &Path, state: &State) -> Result<Plan, Vec<String>> {
    let mut errs = vec![];
    let mut scope = LoadScope { vars, base_dir: base_dir.to_path_buf(), input: None };
    let mut builds = vec![];
    for b in &wf.builds {
        scope.input = None;
        let mut files = vec![];
        for addr in &b.sources {
            if let Some(src) = wf.sources.iter().find(|s| &s.address() == addr) {
                files.extend(list_source(src, &scope, &mut errs));
            }
        }
        files.dedup();
        let mut pauses = vec![];
        for item in &b.items {
            if let BuildItem::Pause { name, message, approval } = item {
                let ctx = format!("build.{}.pause.{name}", b.name);
                let approval = match approval.as_ref().map(|e| eval_str(e, &scope, &format!("{ctx}.approval"))) {
                    None => Ok(Approval::Shared),
                    Some(Ok(s)) => match s.as_str() {
                        "shared" => Ok(Approval::Shared),
                        "per_file" => Ok(Approval::PerFile),
                        other => Err(format!("{ctx}.approval: `{other}` is not \"shared\" or \"per_file\"")),
                    },
                    Some(Err(e)) => Err(e),
                };
                match (eval_str(message, &scope, &format!("{ctx}.message")), approval) {
                    (Ok(m), Ok(approval)) => pauses.push(PausePlan { name: name.clone(), message: m, approval }),
                    (m, a) => errs.extend(m.err().into_iter().chain(a.err())),
                }
            }
        }
        let mut inputs = vec![];
        for file in files {
            scope.input = Some(input_value(&file));
            let (mut steps, mut post, mut segment) = (vec![], vec![], 0);
            for item in &b.items {
                match item {
                    BuildItem::Step(st) => steps.push(step_plan(&b.name, st, segment, &scope, &mut errs)),
                    BuildItem::Pause { .. } => segment += 1,
                    BuildItem::PostProcessor { kind, attrs } => match kind.as_str() {
                        "export" => match eval_str(&attrs["path"], &scope, &format!("build.{}.post-processor.export.path", b.name)) {
                            Ok(p) => post.push(PostPlan::Export { path: absolute_in(base_dir, &p) }),
                            Err(e) => errs.push(e),
                        },
                        _ => post.push(PostPlan::Checksum),
                    },
                }
            }
            let bytes = match std::fs::read(&file) {
                Ok(b) => b,
                Err(e) => {
                    errs.push(format!("{}: {e}", file.display()));
                    continue;
                }
            };
            let key = key(&bytes, &steps, &post);
            let cached = state.is_cached(&b.name, &file, &key);
            inputs.push(InputPlan { path: file, key, steps, post, cached });
        }
        builds.push(BuildPlan { name: b.name.clone(), pauses, inputs });
    }
    // Two inputs exporting to one file would overwrite each other.
    for b in &builds {
        let mut outs = BTreeMap::new();
        for i in &b.inputs {
            for p in &i.post {
                if let PostPlan::Export { path } = p
                    && let Some(other) = outs.insert(path.clone(), i.path.clone())
                {
                    errs.push(format!(
                        "build `{}`: {} and {} both export to {}",
                        b.name,
                        other.display(),
                        i.path.display(),
                        path.display()
                    ));
                }
            }
        }
    }
    if errs.is_empty() { Ok(Plan { base_dir: base_dir.to_path_buf(), builds }) } else { Err(errs) }
}

impl Plan {
    /// Marks every input to run, whatever state says (`-no-cache`). Pause approvals in state
    /// still count.
    pub fn ignore_cache(&mut self) {
        for i in self.builds.iter_mut().flat_map(|b| b.inputs.iter_mut()) {
            i.cached = false;
        }
    }

    /// The plan as text, Terraform style: `+` runs, `=` cached, `||` pause, `>` post-processor.
    pub fn render(&self, state: &State) -> String {
        let mut out = String::new();
        let rel = |p: &Path| relative(&self.base_dir, p).display().to_string();
        for b in &self.builds {
            let run = b.inputs.iter().filter(|i| !i.cached).count();
            out += &format!("build \"{}\": {} input(s), {run} to run, {} cached\n", b.name, b.inputs.len(), b.inputs.len() - run);
            let segments = b.pauses.len() + 1;
            for seg in 0..segments {
                if seg > 0 {
                    let p = &b.pauses[seg - 1];
                    let ok = match p.approval {
                        _ if state.approved(&b.name, &p.name) => " (approved)".to_string(),
                        Approval::Shared => String::new(),
                        Approval::PerFile => {
                            let n = b.inputs.iter().filter(|i| state.approved_file(&b.name, &p.name, &i.path)).count();
                            format!(" (one approval per file: {n} of {} approved)", b.inputs.len())
                        }
                    };
                    out += &format!("  || pause {}{ok}: {}\n", p.name, p.message);
                }
                for i in &b.inputs {
                    let name = rel(&i.path);
                    for s in i.steps.iter().filter(|s| s.segment == seg) {
                        let mark = if i.cached { "=" } else { "+" };
                        let cmds: Vec<String> = s.commands.iter().map(|c| c.id.clone()).collect();
                        let retry = if s.attempts > 0 { format!(" (restart x{})", s.attempts) } else { String::new() };
                        out += &format!("  {mark} {name:<24} {:<20} {}{retry}\n", s.label, cmds.join(", "));
                    }
                }
            }
            for i in &b.inputs {
                for p in &i.post {
                    let mark = if i.cached { "=" } else { ">" };
                    match p {
                        PostPlan::Export { path } => out += &format!("  {mark} {:<24} export -> {}\n", rel(&i.path), rel(path)),
                        PostPlan::Checksum => out += &format!("  {mark} {:<24} checksum\n", rel(&i.path)),
                    }
                }
            }
        }
        out
    }
}
