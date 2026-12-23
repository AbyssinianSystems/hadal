// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Validation, variable resolution and the plan: every build expanded into per-file work, each
//! input with a content-hash key so unchanged work shows as cached.

use crate::expr::{Expr, Scope, Value, eval};
use crate::model::*;
use crate::state::State;
use abyss_hadal_core::recipe::{encode_commands, shell_pins};
use abyss_hadal_core::schema::Schema;
use abyss_hadal_remora::Query;
use command_registry::{Invocation, Pins, Value as Arg};
use media_policy::Policy;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Apps that can run steps. Shell 0.1 has the stub app only; later this comes from each app's
/// command registry.
pub const KNOWN_APPS: &[&str] = &["stub"];
pub const KNOWN_SOURCES: &[&str] = &["folder", "watch", "remora"];
pub const KNOWN_POST: &[&str] = &["export", "checksum"];

/// Bumped when the meaning of a key changes, so old state never counts as cached.
/// 2: paths in the key are relative to the workflow's folder (issue #12).
/// 3: a step's recipe is hashed by its contents, not only its path (issue #106).
/// 4: the shell's build and the engines an input uses are in the key (ADR-028).
/// 5: the workflow's command set pins are in the key, and commands carry no version (ADR-007).
const KEY_FORMAT: &str = "tide-key-5";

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
        if s.kind == "harbor" {
            errs.push(format!("{}: the source type `harbor` is now called `remora`", s.address()));
        } else if !KNOWN_SOURCES.contains(&s.kind.as_str()) {
            errs.push(format!("{}: unknown source type `{}`", s.address(), s.kind));
        }
    }
    let mut policies = BTreeSet::new();
    for p in &wf.policies {
        if !policies.insert(p.name.as_str()) {
            errs.push(format!("policy `{}` declared twice", p.name));
        }
        errs.extend(p.problems(crate::output::FACTS));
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
                            match export_policies(attrs) {
                                Ok(names) => {
                                    for n in names.iter().filter(|n| !policies.contains(**n)) {
                                        errs.push(format!("build `{}`: policy `{n}` is not declared", b.name));
                                    }
                                }
                                Err(e) => errs.push(format!("build `{}` post-processor `export`: {e}", b.name)),
                            }
                        }
                        "checksum" if !exported => {
                            errs.push(format!("build `{}`: post-processor `checksum` needs an `export` before it", b.name))
                        }
                        k if !KNOWN_POST.contains(&k) => errs.push(format!("build `{}`: unknown post-processor `{k}`", b.name)),
                        _ => {}
                    }
                    for k in attrs.keys().filter(|k| !(kind == "export" && matches!(k.as_str(), "path" | "policy"))) {
                        errs.push(format!("build `{}` post-processor `{kind}`: unknown attribute `{k}`", b.name));
                    }
                }
            }
        }
    }
    errs
}

/// The policies an `export` names: `policy = ["web_safe"]`. Plain strings only, so `tide
/// validate` can tell a missing one.
fn export_policies(attrs: &BTreeMap<String, Expr>) -> Result<Vec<&str>, String> {
    let bad = || "`policy` must be a list of policy names, as in [\"web_safe\"]".to_string();
    match attrs.get("policy") {
        None => Ok(vec![]),
        // An empty list reads as checked and checks nothing.
        Some(Expr::Array(items)) if !items.is_empty() => {
            items.iter().map(|e| if let Expr::Str(s) = e { Ok(s.as_str()) } else { Err(bad()) }).collect()
        }
        Some(_) => Err(bad()),
    }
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
    /// The build id of the shell the keys were computed for. `tide build` runs on no other.
    pub shell: String,
    /// Planned for some of the workflow's files only ([`plan_files`]).
    pub partial: bool,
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
    /// The workflow's pins: what `commands` were written for. The same for every step.
    pub pins: Arc<Pins>,
    pub commands: Vec<Invocation>,
    /// `recipe.apply` for the step's recipe, run after `commands`. Tide writes it, so it goes out
    /// under Tide's own pins and not the workflow's (ADR-035).
    pub recipe: Option<Invocation>,
    pub attempts: u32,
}

impl StepPlan {
    /// The requests the step sends, in order, each with the pins its commands were written for.
    pub fn requests(&self) -> impl Iterator<Item = (Pins, &[Invocation])> {
        let own = (!self.commands.is_empty()).then(|| ((*self.pins).clone(), self.commands.as_slice()));
        own.into_iter().chain(self.recipe.as_ref().map(|r| (shell_pins(), std::slice::from_ref(r))))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PostPlan {
    Export {
        path: PathBuf,
        /// The file must meet these to reach `path`. Shared by every input of the build.
        policies: Vec<Arc<Policy>>,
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

pub use abyss_hadal_core::paths::{normalize, portable, relative};

fn eval_str(e: &Expr, scope: &LoadScope, ctx: &str) -> Result<String, String> {
    match eval(e, scope).map_err(|err| format!("{ctx}: {err}"))? {
        Value::Str(s) => Ok(s),
        v => Err(format!("{ctx}: expected a string, got a {}", v.type_name())),
    }
}

fn list_source(src: &Source, scope: &LoadScope, errs: &mut Vec<String>) -> Vec<PathBuf> {
    if src.kind == "remora" {
        return remora_source(src, scope).unwrap_or_else(|e| {
            errs.extend(e);
            vec![]
        });
    }
    let Some((dir, matcher)) = folder_source(src, scope, errs) else { return vec![] };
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

/// The folder and file name pattern of a `folder` or `watch` source.
fn folder_source(src: &Source, scope: &LoadScope, errs: &mut Vec<String>) -> Option<(PathBuf, globset::GlobMatcher)> {
    let ctx = src.address();
    let path = match src.attrs.get("path").map(|e| eval_str(e, scope, &format!("{ctx}.path"))) {
        Some(Ok(p)) => p,
        Some(Err(e)) => {
            errs.push(e);
            return None;
        }
        None => {
            errs.push(format!("{ctx}: needs `path`"));
            return None;
        }
    };
    let glob = match src.attrs.get("glob").map(|e| eval_str(e, scope, &format!("{ctx}.glob"))) {
        Some(Ok(g)) => g,
        Some(Err(e)) => {
            errs.push(e);
            return None;
        }
        None => "*".into(),
    };
    for k in src.attrs.keys().filter(|k| *k != "path" && *k != "glob") {
        errs.push(format!("{ctx}: unknown attribute `{k}`"));
    }
    let dir = absolute_in(&scope.base_dir, &path);
    match globset::Glob::new(&glob) {
        Ok(g) => Some((dir, g.compile_matcher())),
        Err(e) => {
            errs.push(format!("{ctx}: bad glob: {e}"));
            None
        }
    }
}

/// The files now in the folders the workflow's builds watch (`source "watch"`).
pub fn watched(wf: &Workflow, vars: BTreeMap<String, Value>, base_dir: &Path) -> Result<Vec<PathBuf>, Vec<String>> {
    let scope = LoadScope { vars, base_dir: base_dir.to_path_buf(), input: None };
    let mut errs = vec![];
    let sources: Vec<&Source> = watch_sources(wf).collect();
    if sources.is_empty() {
        return Err(vec!["no build uses a `source \"watch\"`".into()]);
    }
    let files: BTreeSet<PathBuf> = sources.into_iter().flat_map(|s| list_source(s, &scope, &mut errs)).collect();
    if errs.is_empty() { Ok(files.into_iter().collect()) } else { Err(errs) }
}

fn watch_sources(wf: &Workflow) -> impl Iterator<Item = &Source> {
    wf.sources.iter().filter(|s| s.kind == "watch" && wf.builds.iter().any(|b| b.sources.contains(&s.address())))
}

/// The files of a `source "remora"` (ADR-025): `path`, and optionally `glob`, `min_rating` and
/// `tags`, which must all be set. A sidecar that cannot be read is an error when the source asks
/// about ratings or tags, rather than a file silently left out.
fn remora_source(src: &Source, scope: &LoadScope) -> Result<Vec<PathBuf>, Vec<String>> {
    let ctx = src.address();
    let mut errs = vec![];
    let (mut path, mut q) = (None, Query::default());
    for (k, e) in &src.attrs {
        let at = format!("{ctx}.{k}");
        let v = match eval(e, scope) {
            Ok(v) => v,
            Err(e) => {
                errs.push(format!("{at}: {e}"));
                continue;
            }
        };
        match (k.as_str(), v) {
            ("path", Value::Str(s)) => path = Some(s),
            ("glob", Value::Str(s)) => match Query::default().glob(&s) {
                Ok(g) => q.name = g.name,
                Err(e) => errs.push(format!("{ctx}: {e}")),
            },
            ("min_rating", Value::Number(n)) if n.fract() == 0.0 && (0.0..=5.0).contains(&n) => q.min_rating = Some(n as i8),
            ("min_rating", _) => errs.push(format!("{at}: expected a whole number from 0 to 5")),
            ("tags", Value::Array(items)) if items.iter().all(|i| i.as_str().is_some()) => {
                q.tags = items.iter().filter_map(|i| i.as_str().map(str::to_string)).collect()
            }
            ("tags", _) => errs.push(format!("{at}: expected a list of strings")),
            ("path" | "glob", v) => errs.push(format!("{at}: expected a string, got a {}", v.type_name())),
            _ => errs.push(format!("{ctx}: unknown attribute `{k}`")),
        }
    }
    if path.is_none() && !src.attrs.contains_key("path") {
        errs.push(format!("{ctx}: needs `path`"));
    }
    let Some(path) = path.filter(|_| errs.is_empty()) else { return Err(errs) };
    let listing = abyss_hadal_remora::scan(&absolute_in(&scope.base_dir, &path), false).map_err(|e| vec![format!("{ctx}: {e}")])?;
    if q.uses_meta() {
        errs.extend(
            listing.assets.iter().filter(|a| q.matches_file(&a.path)).filter_map(|a| a.problem.as_ref()).map(|p| format!("{ctx}: {p}")),
        );
        if !errs.is_empty() {
            return Err(errs);
        }
    }
    Ok(listing.assets.into_iter().filter(|a| q.matches(a)).map(|a| a.path).collect())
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

/// `input.*` as the cache key sees it: `path` and `dir` relative to the workflow's folder, so
/// the key does not change when the project moves.
fn key_input_value(base: &Path, p: &Path) -> Value {
    let Value::Object(mut o) = input_value(p) else { unreachable!("input_value returns an object") };
    o.insert("path".to_string(), Value::Str(portable(base, p)));
    o.insert("dir".to_string(), Value::Str(p.parent().map(|d| portable(base, d)).unwrap_or_default()));
    Value::Object(o)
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

/// Recipe files' SHA-256 by path, read once per plan however many inputs use them.
type RecipeHashes = BTreeMap<PathBuf, Result<String, String>>;

/// `for_key` gives the step as the cache key hashes it: the recipe's path relative to the
/// workflow's folder and the SHA-256 of its contents (the scope's `input` is then
/// [`key_input_value`]). Only that pass reads the recipe, so from it only a recipe that cannot
/// be read reaches `errs`, once per recipe; its other errors repeat the run pass's and are
/// dropped.
fn step_plan(
    b: &str,
    st: &Step,
    pins: &Arc<Pins>,
    segment: usize,
    scope: &LoadScope,
    for_key: Option<&mut RecipeHashes>,
    errs: &mut Vec<String>,
) -> StepPlan {
    let ctx = format!("build.{b}.step.{}.{}", st.app, st.name);
    let keep = for_key.is_none();
    let push = |e: String, errs: &mut Vec<String>| {
        if keep {
            errs.push(e)
        }
    };
    let mut commands = vec![];
    for c in &st.commands {
        let mut inv = Invocation::new(&c.id);
        for (k, e) in &c.args {
            let cctx = format!("{ctx}.command.{}.{k}", c.id);
            match eval(e, scope).map_err(|err| format!("{cctx}: {err}")).and_then(|v| arg(v, &cctx)) {
                Ok(a) => inv = inv.arg(k, a),
                Err(e) => push(e, errs),
            }
        }
        commands.push(inv);
    }
    let mut recipe = None;
    if let Some(r) = &st.recipe {
        match eval_str(r, scope, &format!("{ctx}.recipe")) {
            Ok(p) => {
                let path = absolute_in(&scope.base_dir, &p);
                let inv = match for_key {
                    None => Invocation::new("recipe.apply").arg("path", Arg::Text(path.display().to_string())),
                    Some(hashes) => {
                        let inv = Invocation::new("recipe.apply").arg("path", Arg::Text(portable(&scope.base_dir, &path)));
                        let sha = match hashes.get(&path) {
                            Some(known) => known.clone().ok(),
                            None => {
                                let read = crate::state::sha256_file(&path).map_err(|e| format!("{ctx}.recipe: {}: {e}", path.display()));
                                if let Err(e) = &read {
                                    errs.push(e.clone());
                                }
                                hashes.insert(path.clone(), read.clone());
                                read.ok()
                            }
                        };
                        match sha {
                            Some(sha) => inv.arg("sha256", Arg::Text(sha)),
                            None => inv,
                        }
                    }
                };
                recipe = Some(inv);
            }
            Err(e) => push(e, errs),
        }
    }
    let attempts = st.restart.map_or(0, |r| r.attempts);
    StepPlan { label: format!("{}.{}", st.app, st.name), segment, pins: Arc::clone(pins), commands, recipe, attempts }
}

/// Fills in each input's key and cached flag, across the cores: hashing every input (and every
/// recorded output, for the cache check) on one thread was the cost of each `tide plan`.
/// `key_steps[i]` is input `i`'s steps as the key hashes them. Returns the inputs that failed,
/// by index, with the error.
fn keys_and_cache(
    build: &str,
    base: &Path,
    inputs: &mut [InputPlan],
    key_steps: &[Vec<StepPlan>],
    state: &State,
    shell: &Schema,
) -> Vec<(usize, Result<(), String>)> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(inputs.len()).max(1);
    let chunk = inputs.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        let parts: Vec<_> = inputs
            .chunks_mut(chunk)
            .zip(key_steps.chunks(chunk))
            .enumerate()
            .map(|(c, (part, steps))| {
                s.spawn(move || {
                    let mut failed = vec![];
                    for (j, (i, steps)) in part.iter_mut().zip(steps).enumerate() {
                        match key(base, &i.path, steps, &i.post, shell) {
                            Ok(k) => {
                                i.cached = state.is_cached(build, &i.path, &k);
                                i.key = k;
                            }
                            Err(e) => failed.push((c * chunk + j, Err(e))),
                        }
                    }
                    failed
                })
            })
            .collect();
        parts.into_iter().flat_map(|p| p.join().expect("hash thread")).collect()
    })
}

/// What serves the ports this input uses, as `port version` and the device it runs on, in port order: those of the apps its
/// steps name (as the step's app or a command's prefix) and of the app that opens its file type,
/// which also exports it. An engine that could not say its version reads as `unknown`, so the
/// input reruns once it can.
fn engines(shell: &Schema, path: &Path, steps: &[StepPlan]) -> Vec<String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let prefix = |id: &str| id.split('.').next().unwrap_or_default().to_string();
    let named: BTreeSet<String> = steps.iter().flat_map(|s| s.commands.iter().map(|c| prefix(&c.id)).chain([prefix(&s.label)])).collect();
    let used = shell.apps.iter().filter(|a| named.contains(&a.id) || a.file_types.contains(&ext));
    let ports: BTreeSet<&String> = used.flat_map(|a| &a.ports).collect();
    let version = |p: &String| {
        let e = shell.engines.iter().find(|e| e.port == *p)?;
        let on = e.device.as_ref().map(|d| format!(" on {d}")).unwrap_or_default();
        Some(format!("{}{on}", e.version.as_ref()?))
    };
    ports.into_iter().map(|p| format!("{p} {}", version(p).unwrap_or_else(|| "unknown".into()))).collect()
}

/// The input's cache key: its bytes (streamed, never held whole), the step commands, the
/// post-processors, and what runs them (the shell's build and the [`engines`] it uses). `steps` come from `step_plan(.., Some(recipes))` and export paths are
/// hashed relative to `base`, so no absolute path reaches the key and a moved project stays
/// cached. The input's own path is not part of the key.
fn key(base: &Path, path: &Path, steps: &[StepPlan], post: &[PostPlan], shell: &Schema) -> Result<String, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut f = std::fs::File::open(path).map_err(err)?;
    let len = f.metadata().map_err(err)?.len();
    let mut h = Sha256::new();
    h.update(KEY_FORMAT.as_bytes());
    h.update(len.to_le_bytes());
    let copied = crate::state::hash_stream(&mut f, &mut h).map_err(err)?;
    if copied != len {
        return Err(format!("{}: changed while being read ({len} bytes, then {copied})", path.display()));
    }
    h.update(format!("\nshell {}", shell.build).as_bytes());
    for e in engines(shell, path, steps) {
        h.update(format!("\nengine {e}").as_bytes());
    }
    for s in steps {
        h.update(format!("\nstep {} segment {} attempts {}\n", s.label, s.segment, s.attempts).as_bytes());
        for (pins, commands) in s.requests() {
            h.update(encode_commands(&pins, commands).as_bytes());
        }
    }
    for p in post {
        match p {
            PostPlan::Export { path, policies } => {
                h.update(format!("\npost export {}", portable(base, path)).as_bytes());
                // Nothing for an export without policies, so keys from before them still hold.
                for p in policies {
                    h.update(format!("\npolicy {p:?}").as_bytes());
                }
            }
            PostPlan::Checksum => h.update(b"\npost checksum"),
        }
    }
    Ok(hex(&h.finalize()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Resolves every expression and expands each build into per-file work, marking inputs whose
/// key and outputs match `state` as cached. `shell` is what will run it.
pub fn plan(wf: &Workflow, vars: BTreeMap<String, Value>, base_dir: &Path, state: &State, shell: &Schema) -> Result<Plan, Vec<String>> {
    plan_files(wf, vars, base_dir, state, shell, None)
}

/// [`plan`] for the inputs in `only` (absolute paths) and no others; `None` plans them all.
pub fn plan_files(
    wf: &Workflow,
    vars: BTreeMap<String, Value>,
    base_dir: &Path,
    state: &State,
    shell: &Schema,
    only: Option<&BTreeSet<PathBuf>>,
) -> Result<Plan, Vec<String>> {
    let mut errs = vec![];
    let mut scope = LoadScope { vars, base_dir: base_dir.to_path_buf(), input: None };
    let mut builds = vec![];
    let mut recipes = RecipeHashes::new();
    let pins = Arc::new(wf.pins.clone());
    let declared: Vec<Arc<Policy>> = wf.policies.iter().cloned().map(Arc::new).collect();
    for b in &wf.builds {
        scope.input = None;
        let mut files = vec![];
        for addr in &b.sources {
            if let Some(src) = wf.sources.iter().find(|s| &s.address() == addr) {
                files.extend(list_source(src, &scope, &mut errs));
            }
        }
        // A file two sources match is one input; keep first-seen order (issue #47: `dedup`
        // dropped only neighbours, and the duplicate then failed the export-collision check).
        let mut seen = std::collections::HashSet::new();
        files.retain(|f| only.is_none_or(|o| o.contains(f)) && seen.insert(f.clone()));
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
        let (mut inputs, mut key_steps) = (vec![], vec![]);
        for file in files {
            // Each step is evaluated twice: as it will run, and as the key hashes it. Errors
            // are the same both times, so the key pass reports only what it alone does: a
            // recipe it cannot read.
            scope.input = Some(key_input_value(base_dir, &file));
            let mut segment = 0;
            let mut for_key = vec![];
            for item in &b.items {
                match item {
                    BuildItem::Step(st) => for_key.push(step_plan(&b.name, st, &pins, segment, &scope, Some(&mut recipes), &mut errs)),
                    BuildItem::Pause { .. } => segment += 1,
                    BuildItem::PostProcessor { .. } => {}
                }
            }
            key_steps.push(for_key);
            scope.input = Some(input_value(&file));
            let (mut steps, mut post, mut segment) = (vec![], vec![], 0);
            for item in &b.items {
                match item {
                    BuildItem::Step(st) => steps.push(step_plan(&b.name, st, &pins, segment, &scope, None, &mut errs)),
                    BuildItem::Pause { .. } => segment += 1,
                    BuildItem::PostProcessor { kind, attrs } => match kind.as_str() {
                        "export" => match eval_str(&attrs["path"], &scope, &format!("build.{}.post-processor.export.path", b.name)) {
                            Ok(p) => {
                                // `validate` has reported a bad list or a policy that is not declared.
                                let names = export_policies(attrs).unwrap_or_default();
                                let policies = names.iter().filter_map(|n| declared.iter().find(|d| d.name == *n)).cloned().collect();
                                post.push(PostPlan::Export { path: absolute_in(base_dir, &p), policies });
                            }
                            Err(e) => errs.push(e),
                        },
                        _ => post.push(PostPlan::Checksum),
                    },
                }
            }
            // Key and cache check come after, in parallel: they read every input and output.
            inputs.push(InputPlan { path: file, key: String::new(), steps, post, cached: false });
        }
        for (i, r) in keys_and_cache(&b.name, base_dir, &mut inputs, &key_steps, state, shell) {
            if let Err(e) = r {
                errs.push(e);
                inputs[i].key.clear();
            }
        }
        inputs.retain(|i| !i.key.is_empty());
        builds.push(BuildPlan { name: b.name.clone(), pauses, inputs });
    }
    // An export a watch would pick up starts the next run, whose export starts another, for ever.
    scope.input = None;
    let watching: Vec<_> =
        watch_sources(wf).filter_map(|s| folder_source(s, &scope, &mut vec![]).map(|(dir, m)| (s.address(), dir, m))).collect();
    for b in &builds {
        for (i, p) in b.inputs.iter().flat_map(|i| i.post.iter().map(move |p| (i, p))) {
            let PostPlan::Export { path, .. } = p else { continue };
            let caught = |dir: &Path, m: &globset::GlobMatcher| {
                path.parent() == Some(dir) && path.file_name().is_some_and(|n| m.is_match(Path::new(n)))
            };
            if let Some((source, ..)) = watching.iter().find(|(_, dir, m)| caught(dir, m)) {
                errs.push(format!(
                    "build `{}`: {} exports to {}, which {source} watches; export to another folder or narrow its glob",
                    b.name,
                    i.path.display(),
                    path.display()
                ));
            }
        }
    }
    // Two inputs exporting to one file would overwrite each other.
    for b in &builds {
        let mut outs = BTreeMap::new();
        for i in &b.inputs {
            for p in &i.post {
                if let PostPlan::Export { path, .. } = p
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
    if errs.is_empty() {
        Ok(Plan { base_dir: base_dir.to_path_buf(), shell: shell.build.clone(), partial: only.is_some(), builds })
    } else {
        Err(errs)
    }
}

impl Plan {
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
                    let total = b.inputs.len();
                    let n = b.inputs.iter().filter(|i| state.approved(&b.name, &p.name, &i.path, &i.key)).count();
                    let ok = match p.approval {
                        _ if n == total && n > 0 => " (approved)".to_string(),
                        Approval::Shared if n == 0 => String::new(),
                        Approval::Shared => format!(" ({n} of {total} approved)"),
                        Approval::PerFile => format!(" (one approval per file: {n} of {total} approved)"),
                    };
                    out += &format!("  || pause {}{ok}: {}\n", p.name, p.message);
                }
                for i in &b.inputs {
                    let name = rel(&i.path);
                    for s in i.steps.iter().filter(|s| s.segment == seg) {
                        let mark = if i.cached { "=" } else { "+" };
                        let cmds: Vec<String> = s.commands.iter().chain(&s.recipe).map(|c| c.id.clone()).collect();
                        let retry = if s.attempts > 0 { format!(" (restart x{})", s.attempts) } else { String::new() };
                        out += &format!("  {mark} {name:<24} {:<20} {}{retry}\n", s.label, cmds.join(", "));
                    }
                }
            }
            for i in &b.inputs {
                for p in &i.post {
                    let mark = if i.cached { "=" } else { ">" };
                    match p {
                        PostPlan::Export { path, policies } => {
                            let names: Vec<&str> = policies.iter().map(|p| p.name.as_str()).collect();
                            let checked = if names.is_empty() { String::new() } else { format!(" (policy {})", names.join(", ")) };
                            out += &format!("  {mark} {:<24} export -> {}{checked}\n", rel(&i.path), rel(path));
                        }
                        PostPlan::Checksum => out += &format!("  {mark} {:<24} checksum\n", rel(&i.path)),
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `remora` source picks files by rating, tag and glob, and says what is wrong with one
    /// that is written badly or meets a broken sidecar.
    #[test]
    fn remora_source_selects_by_sidecar() {
        let dir = std::env::temp_dir().join(format!("tide-remora-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("shots")).unwrap();
        for f in ["a.jpg", "b.jpg", "c.png"] {
            std::fs::write(dir.join("shots").join(f), b"x").unwrap();
            abyss_hadal_remora::rate(&dir.join("shots").join(f), 4).unwrap();
        }
        abyss_hadal_remora::tag(&dir.join("shots/a.jpg"), "final").unwrap();
        abyss_hadal_remora::tag(&dir.join("shots/c.png"), "final").unwrap();
        let list = |attrs: &str| {
            let wf = crate::parse::parse_workflow(&format!("source \"remora\" \"s\" {{\n{attrs}\n}}\n")).unwrap();
            assert!(validate(&wf).iter().all(|e| !e.contains("unknown source")));
            let scope = LoadScope { vars: BTreeMap::new(), base_dir: dir.clone(), input: None };
            let mut errs = vec![];
            let files = list_source(&wf.sources[0], &scope, &mut errs);
            (files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(), errs.join("; "))
        };
        let old = crate::parse::parse_workflow("source \"harbor\" \"s\" {\n  path = \"shots\"\n}\n").unwrap();
        assert!(validate(&old).iter().any(|e| e.contains("now called `remora`")));
        let ok = |names: &[&str]| (names.iter().map(|n| n.to_string()).collect::<Vec<_>>(), String::new());
        assert_eq!(list("path = \"shots\""), ok(&["a.jpg", "b.jpg", "c.png"]));
        assert_eq!(list("path = \"shots\"\nglob = \"*.jpg\"\nmin_rating = 4\ntags = [\"final\"]"), ok(&["a.jpg"]));
        assert_eq!(list("path = \"shots\"\nmin_rating = 5"), ok(&[]));
        for (bad, why) in [
            ("glob = \"*\"", "needs `path`"),
            ("path = \"shots\"\nmin_rating = \"4\"", "whole number"),
            ("path = \"shots\"\ntags = \"final\"", "list of strings"),
            ("path = \"shots\"\nrating = 4", "unknown attribute `rating`"),
            ("path = \"nope\"", "nope"),
        ] {
            let (files, e) = list(bad);
            assert!(files.is_empty() && e.contains(why), "{bad}: {e}");
        }
        std::fs::write(dir.join("shots/b.jpg.xmp"), "<oops").unwrap();
        assert!(list("path = \"shots\"\nmin_rating = 1").1.contains("b.jpg.xmp"));
        assert_eq!(list("path = \"shots\"\nglob = \"*.png\"\nmin_rating = 1"), ok(&["c.png"]), "other files' sidecars do not matter");
        assert_eq!(list("path = \"shots\"").0.len(), 3, "nor any, when ratings are not asked about");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Streaming must give the key a whole-file read gives.
    #[test]
    fn streamed_key_matches_the_whole_file_key() {
        let dir = std::env::temp_dir().join(format!("tide-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("in.bin");
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(&p, &bytes).unwrap();
        let pins = Pins::from([("stub".to_string(), 1)]);
        let steps = vec![StepPlan {
            label: "stub.invert".into(),
            segment: 0,
            pins: Arc::new(pins.clone()),
            commands: vec![Invocation::new("stub.invert")],
            recipe: None,
            attempts: 1,
        }];
        let post = vec![PostPlan::Checksum];
        let mut h = Sha256::new();
        h.update(KEY_FORMAT.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(&bytes);
        h.update(b"\nshell ");
        for s in &steps {
            h.update(format!("\nstep {} segment {} attempts {}\n", s.label, s.segment, s.attempts).as_bytes());
            h.update(encode_commands(&pins, &s.commands).as_bytes());
        }
        h.update(b"\npost checksum");
        assert_eq!(key(&dir, &p, &steps, &post, &Schema::default()).unwrap(), hex(&h.finalize()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
