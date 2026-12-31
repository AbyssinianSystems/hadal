// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Typed, versioned commands.
//!
//! Every user action is a [`CommandSpec`] registered with a handler. A GUI, a keyboard shortcut,
//! a menu, a palette and a command file all produce the same [`Invocation`], which the
//! [`Registry`] validates against the spec before the handler runs. Edit commands return an undo
//! action, which [`History`] keeps; the applied edits, in order, are the session's recipe.
//!
//! Versions belong to command sets, not to single commands: one owner registers its commands
//! through a [`CommandSet`] with one version. A file says which version of each set it was written
//! for ([`Pins`]), and [`Registry::upgrade`] brings an older file's commands to the current one.
//!
//! The crate knows nothing about any UI toolkit or file format. `C` is whatever context the
//! handlers act on.

mod filter;
mod history;
mod set;
mod shortcut;

pub use filter::filter;
pub use history::{Change, History, HistoryEntry};
pub use set::{CommandSet, Pins, SetInfo};
pub use shortcut::{Key, Shortcut};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// What a command does, which decides whether history records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Changes a document. Recorded in history, undoable, part of the recipe.
    Edit,
    /// Changes how a document is shown (zoom, pan). Not recorded.
    View,
    /// Everything else: files, layout, history itself, the palette. Not recorded.
    App,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Bool,
    Int {
        min: Option<i64>,
        max: Option<i64>,
    },
    Float {
        min: Option<f64>,
        max: Option<f64>,
    },
    Text,
    /// `RRGGBB` or `RRGGBBAA`, sRGB, with or without a leading `#`. A handler always gets the `#`
    /// and capitals.
    Color,
    /// A file system path, as text.
    Path,
}

impl ParamKind {
    pub fn name(&self) -> &'static str {
        match self {
            ParamKind::Bool => "bool",
            ParamKind::Int { .. } => "int",
            ParamKind::Float { .. } => "float",
            ParamKind::Text => "text",
            ParamKind::Color => "color",
            ParamKind::Path => "path",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParamSpec {
    pub name: &'static str,
    pub kind: ParamKind,
    /// `None` means the parameter is required.
    pub default: Option<Value>,
    pub help: &'static str,
    /// Names a list of valid values that only the host knows at run time (for example the panels
    /// in the current layout), so a UI can offer a picker instead of a free-text field. Invocations
    /// still carry the plain value and are checked against `kind`; the handler checks membership.
    pub choices: Option<&'static str>,
    /// Only for a path. The document an edit changes keeps a copy of the file, so the file can change or go.
    /// Names the text parameter that says what the file was called: the host fills it in if it is empty,
    /// because a copy can have another name.
    pub kept: Option<&'static str>,
}

impl ParamSpec {
    pub fn required(name: &'static str, kind: ParamKind, help: &'static str) -> ParamSpec {
        ParamSpec { name, kind, default: None, help, choices: None, kept: None }
    }
    pub fn optional(name: &'static str, kind: ParamKind, default: Value, help: &'static str) -> ParamSpec {
        ParamSpec { name, kind, default: Some(default), help, choices: None, kept: None }
    }
    /// Valid values come from the host's list named `source`.
    pub fn choices(mut self, source: &'static str) -> ParamSpec {
        self.choices = Some(source);
        self
    }
    /// The document keeps a copy of the file, whose name goes in the text parameter `name` ([`ParamSpec::kept`]).
    pub fn kept(mut self, name: &'static str) -> ParamSpec {
        self.kept = Some(name);
        self
    }
}

/// A parameter value as it appears in a command file or comes from a UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bool(v) => write!(f, "{v}"),
            Value::Int(v) => write!(f, "{v}"),
            Value::Float(v) => write!(f, "{v}"),
            Value::Text(v) => write!(f, "{v:?}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandSpec {
    /// Stable id, `domain.verb`, e.g. `view.zoom_in`. Workflow files call this.
    pub id: &'static str,
    pub title: &'static str,
    pub kind: Kind,
    /// Top-level menu the command appears in, if any.
    pub menu: Option<&'static str>,
    pub shortcut: Option<Shortcut>,
    /// More shortcuts for the same command. Not shown in menus.
    pub also: Vec<Shortcut>,
    pub params: Vec<ParamSpec>,
    pub help: &'static str,
    /// The command acts on the active document. Without one, surfaces show it disabled and
    /// [`CommandSpec::ready`] refuses it before any dialog or side effect.
    pub needs_document: bool,
}

impl CommandSpec {
    pub fn new(id: &'static str, title: &'static str, kind: Kind) -> CommandSpec {
        CommandSpec { id, title, kind, menu: None, shortcut: None, also: vec![], params: vec![], help: "", needs_document: false }
    }
    pub fn menu(mut self, menu: &'static str) -> Self {
        self.menu = Some(menu);
        self
    }
    /// Panics on a malformed shortcut: shortcuts are written in code, so this is a bug.
    pub fn shortcut(mut self, s: &str) -> Self {
        self.shortcut = Some(s.parse().unwrap_or_else(|e| panic!("{}: {e}", self.id)));
        self
    }
    /// An extra shortcut. Panics on a malformed one.
    pub fn also(mut self, s: &str) -> Self {
        self.also.push(s.parse().unwrap_or_else(|e| panic!("{}: {e}", self.id)));
        self
    }
    /// An extra shortcut that exists only on macOS builds.
    pub fn also_on_macos(self, s: &str) -> Self {
        if cfg!(target_os = "macos") { self.also(s) } else { self }
    }
    pub fn param(mut self, p: ParamSpec) -> Self {
        self.params.push(p);
        self
    }
    pub fn help(mut self, h: &'static str) -> Self {
        self.help = h;
        self
    }
    pub fn needs_document(mut self) -> Self {
        self.needs_document = true;
        self
    }
    /// Checks the command's preconditions against the caller's state. The registry knows nothing
    /// about documents, so the caller says whether one is open.
    pub fn ready(&self, has_document: bool) -> Result<(), CommandError> {
        if self.needs_document && !has_document {
            return Err(CommandError::NeedsDocument { id: self.id.into(), title: self.title });
        }
        Ok(())
    }

    /// Checks every argument against the parameters and fills defaults.
    pub fn validate(&self, args: &BTreeMap<String, Value>) -> Result<Args, CommandError> {
        if let Some(name) = args.keys().find(|k| !self.params.iter().any(|p| p.name == k.as_str())) {
            return Err(CommandError::UnknownParam { id: self.id.into(), name: name.clone() });
        }
        let mut out = BTreeMap::new();
        for p in &self.params {
            let v = match (args.get(p.name), &p.default) {
                (Some(v), _) => v.clone(),
                (None, Some(d)) => d.clone(),
                (None, None) => {
                    return Err(CommandError::MissingParam { id: self.id.into(), name: p.name.into() });
                }
            };
            let v = check(&p.kind, v).map_err(|reason| CommandError::BadParam { id: self.id.into(), name: p.name.into(), reason })?;
            out.insert(p.name.to_string(), v);
        }
        Ok(Args(out))
    }
}

/// One request to run a command, from any source, written for the current version of its set.
/// Commands from a file go through [`Registry::upgrade`] first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Invocation {
    pub id: String,
    #[serde(default)]
    pub args: BTreeMap<String, Value>,
}

impl Invocation {
    pub fn new(id: impl Into<String>) -> Invocation {
        Invocation { id: id.into(), args: BTreeMap::new() }
    }
    pub fn arg(mut self, name: &str, v: Value) -> Self {
        self.args.insert(name.to_string(), v);
        self
    }
}

/// Validated arguments: every declared parameter is present with the declared type.
#[derive(Clone, Debug, PartialEq)]
pub struct Args(BTreeMap<String, Value>);

impl Args {
    pub fn bool(&self, name: &str) -> bool {
        match self.0.get(name) {
            Some(Value::Bool(v)) => *v,
            other => panic!("param `{name}` is not a validated bool: {other:?}"),
        }
    }
    pub fn int(&self, name: &str) -> i64 {
        match self.0.get(name) {
            Some(Value::Int(v)) => *v,
            other => panic!("param `{name}` is not a validated int: {other:?}"),
        }
    }
    pub fn float(&self, name: &str) -> f64 {
        match self.0.get(name) {
            Some(Value::Float(v)) => *v,
            other => panic!("param `{name}` is not a validated float: {other:?}"),
        }
    }
    /// Text, colour and path parameters.
    pub fn text(&self, name: &str) -> &str {
        match self.0.get(name) {
            Some(Value::Text(v)) => v,
            other => panic!("param `{name}` is not validated text: {other:?}"),
        }
    }
    pub fn into_map(self) -> BTreeMap<String, Value> {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CommandError {
    #[error("unknown command `{0}`")]
    Unknown(String),
    #[error("command set `{set}` is not pinned (`{id}` is in it): add `{set} = {current}`")]
    Unpinned { id: String, set: &'static str, current: u32 },
    #[error("this build has no command set `{0}`")]
    UnknownSet(String),
    #[error("command set `{set}` is pinned at version {found}; this build reads versions {oldest} to {current}")]
    SetVersion { set: &'static str, found: u32, oldest: u32, current: u32 },
    #[error("`{id}` cannot be upgraded from version {from} of command set `{set}`: {reason}")]
    Upgrade { id: String, set: &'static str, from: u32, reason: String },
    #[error("`{id}` has no parameter `{name}`")]
    UnknownParam { id: String, name: String },
    #[error("`{id}` needs parameter `{name}`")]
    MissingParam { id: String, name: String },
    #[error("`{id}` parameter `{name}`: {reason}")]
    BadParam { id: String, name: String, reason: String },
    #[error("{0}")]
    Failed(String),
    #[error("nothing to {0}")]
    Nothing(&'static str),
    #[error("{title} needs an open document (`{id}`)")]
    NeedsDocument { id: String, title: &'static str },
}

/// Undoes one edit. Captures whatever it needs from before the edit.
pub type Undo<C> = Box<dyn FnOnce(&mut C) + Send>;

pub enum Effect<C> {
    Done,
    Undoable(Undo<C>),
}

impl<C> fmt::Debug for Effect<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Effect::Done => "Done",
            Effect::Undoable(_) => "Undoable",
        })
    }
}

/// The result of [`Registry::execute`].
pub struct Executed<'r, C> {
    pub spec: &'r CommandSpec,
    /// Present for edits.
    pub undo: Option<Undo<C>>,
    /// The invocation as validated: values normalised, defaults filled in. History records this
    /// form, so a recipe states every parameter even if a default changes later.
    pub invocation: Invocation,
}

pub type Handler<C> = Box<dyn Fn(&mut C, &Args) -> Result<Effect<C>, String> + Send + Sync>;

/// Says whether a command can run in the context's current state, before any parameter is
/// known (for example Undo needs something to undo). Surfaces grey the command out while it
/// fails, and [`Registry::execute`] refuses the command with its error.
pub type Check<C> = Box<dyn Fn(&C) -> Result<(), CommandError> + Send + Sync>;

struct Entry<C> {
    spec: CommandSpec,
    /// Index into [`Registry::sets`].
    set: usize,
    handler: Handler<C>,
    check: Option<Check<C>>,
}

pub struct Registry<C> {
    commands: Vec<Entry<C>>,
    sets: Vec<set::Set>,
}

impl<C> Default for Registry<C> {
    fn default() -> Self {
        Registry { commands: vec![], sets: vec![] }
    }
}

impl<C> Registry<C> {
    fn add(&mut self, set: usize, spec: CommandSpec, check: Option<Check<C>>, handler: Handler<C>) {
        assert!(self.spec(spec.id).is_none(), "duplicate command `{}`", spec.id);
        if let Some(s) = spec.shortcut.iter().chain(&spec.also).find(|s| self.by_shortcut(s).is_some())
            && let Some(other) = self.by_shortcut(s)
        {
            panic!("shortcut {s} of `{}` is already used by `{}`", spec.id, other.id);
        }
        self.commands.push(Entry { spec, set, handler, check });
    }

    fn entry(&self, id: &str) -> Option<&Entry<C>> {
        self.commands.iter().find(|e| e.spec.id == id)
    }

    /// Runs `id`'s [`Check`], if it has one. Parameters and [`CommandSpec::ready`] are not
    /// checked here.
    pub fn check(&self, ctx: &C, id: &str) -> Result<(), CommandError> {
        let e = self.entry(id).ok_or_else(|| CommandError::Unknown(id.into()))?;
        e.check.as_ref().map_or(Ok(()), |c| c(ctx))
    }

    pub fn spec(&self, id: &str) -> Option<&CommandSpec> {
        self.entry(id).map(|e| &e.spec)
    }

    pub fn specs(&self) -> impl Iterator<Item = &CommandSpec> {
        self.commands.iter().map(|e| &e.spec)
    }

    pub fn by_shortcut(&self, sc: &Shortcut) -> Option<&CommandSpec> {
        let sc = sc.canonical();
        self.specs().find(|s| s.shortcut.iter().chain(&s.also).any(|x| x.canonical() == sc))
    }

    pub fn menu(&self, menu: &str) -> Vec<&CommandSpec> {
        self.specs().filter(|s| s.menu == Some(menu)).collect()
    }

    /// An invocation with every parameter at its default. Fails if a
    /// parameter is required.
    pub fn invocation(&self, id: &str) -> Result<Invocation, CommandError> {
        let spec = self.spec(id).ok_or_else(|| CommandError::Unknown(id.into()))?;
        let mut inv = Invocation::new(id);
        for p in &spec.params {
            match &p.default {
                Some(v) => {
                    inv.args.insert(p.name.into(), v.clone());
                }
                None => return Err(CommandError::MissingParam { id: id.into(), name: p.name.into() }),
            }
        }
        Ok(inv)
    }

    /// Checks every argument against the spec and fills defaults.
    pub fn validate(&self, inv: &Invocation) -> Result<(&CommandSpec, Args), CommandError> {
        let spec = self.spec(&inv.id).ok_or_else(|| CommandError::Unknown(inv.id.clone()))?;
        Ok((spec, spec.validate(&inv.args)?))
    }

    /// Validates and runs one command. A command whose [`Check`] fails is refused before its
    /// handler runs.
    pub fn execute(&self, ctx: &mut C, inv: &Invocation) -> Result<Executed<'_, C>, CommandError> {
        let (spec, args) = self.validate(inv)?;
        let e = self.entry(spec.id).expect("validated");
        if let Some(check) = &e.check {
            check(ctx)?;
        }
        let undo = match ((e.handler)(ctx, &args).map_err(CommandError::Failed)?, spec.kind) {
            (Effect::Undoable(u), Kind::Edit) => Some(u),
            (Effect::Done, Kind::Edit) => {
                return Err(CommandError::Failed(format!("bug: edit command `{}` returned no undo", spec.id)));
            }
            (_, _) => None,
        };
        let invocation = Invocation { id: inv.id.clone(), args: args.into_map() };
        Ok(Executed { spec, undo, invocation })
    }
}

fn check(kind: &ParamKind, v: Value) -> Result<Value, String> {
    let wrong = |v: &Value| format!("expected {}, got {v}", kind.name());
    match (kind, v) {
        (ParamKind::Bool, v @ Value::Bool(_)) => Ok(v),
        (ParamKind::Int { min, max }, Value::Int(i)) => {
            if min.is_some_and(|m| i < m) || max.is_some_and(|m| i > m) {
                Err(format!("{i} is outside {min:?}..={max:?}"))
            } else {
                Ok(Value::Int(i))
            }
        }
        (ParamKind::Float { min, max }, Value::Int(i)) => check(&ParamKind::Float { min: *min, max: *max }, Value::Float(i as f64)),
        (ParamKind::Float { min, max }, Value::Float(f)) => {
            if !f.is_finite() || min.is_some_and(|m| f < m) || max.is_some_and(|m| f > m) {
                Err(format!("{f} is outside {min:?}..={max:?}"))
            } else {
                Ok(Value::Float(f))
            }
        }
        (ParamKind::Text | ParamKind::Path, v @ Value::Text(_)) => Ok(v),
        (ParamKind::Color, Value::Text(s)) => {
            let h = s.strip_prefix('#').unwrap_or(&s);
            if (h.len() == 6 || h.len() == 8) && h.chars().all(|c| c.is_ascii_hexdigit()) {
                Ok(Value::Text(format!("#{}", h.to_ascii_uppercase())))
            } else {
                Err(format!("`{s}` is not RRGGBB or RRGGBBAA, with or without #"))
            }
        }
        (_, v) => Err(wrong(&v)),
    }
}

#[cfg(test)]
mod tests;
