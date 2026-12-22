// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Media policies: named rules a finished media file must meet, such as "at most 2048 pixels
//! wide".
//!
//! A rule is a condition over [`Facts`], what the file is. This crate reads no files: the caller
//! reports the facts, so it works for any format somebody can read. It fails closed: a condition
//! that cannot be evaluated (a missing fact, a wrong type) counts as broken, never as met.
//!
//! - [`Policy::problems`] finds mistakes before there is a file to check.
//! - [`Policy::check`] checks one file and returns every rule it breaks.
//!
//! Standalone: no suite imports.

pub mod expr;

use expr::{Expr, PathSeg, Scope, TemplatePart, Value, eval};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// What a file is, by name: `width`, `format`. A condition reads them as `output.NAME`.
pub type Facts = BTreeMap<String, Value>;

#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub name: String,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub name: String,
    /// Must be `true` for the file to meet the rule. Sees `output.*` only.
    pub condition: Expr,
    pub level: Level,
    /// Shown when the rule is broken, to say what to do about it.
    pub message: Option<String>,
}

/// What a broken rule means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    /// The file must not be used.
    #[default]
    Error,
    /// The file may be used; somebody should know.
    Warn,
}

impl Level {
    /// `error` or `warn`.
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "error" => Some(Level::Error),
            "warn" => Some(Level::Warn),
            _ => None,
        }
    }
}

/// A rule a file breaks.
#[derive(Debug, Clone, PartialEq)]
pub struct Violation {
    pub policy: String,
    pub rule: String,
    pub level: Level,
    /// The rule's message and the facts it looked at, or why it could not be evaluated.
    pub reason: String,
}

/// `web_safe.max_width: at most 2048 wide (output.width = 5000)`.
impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}: {}", self.policy, self.rule, self.reason)
    }
}

/// The scope of a condition: `output`, and no functions.
struct Output<'a>(&'a Facts);

impl Scope for Output<'_> {
    fn root(&self, name: &str) -> Option<Value> {
        (name == "output").then(|| Value::Object(self.0.clone()))
    }
    fn call(&self, name: &str, _: Vec<Value>) -> Result<Value, String> {
        Err(format!("function `{name}` is not available in a policy"))
    }
}

impl Policy {
    /// Mistakes that need no file to find: no rules, two rules with one name, a function, a name
    /// other than `output`, or a fact that is not in `known` (the ones the caller can report).
    pub fn problems(&self, known: &[&str]) -> Vec<String> {
        let mut out = vec![];
        if self.rules.is_empty() {
            out.push(format!("policy `{}` has no rules", self.name));
        }
        let mut names = BTreeSet::new();
        for r in &self.rules {
            let ctx = format!("policy `{}` rule `{}`", self.name, r.name);
            if !names.insert(&r.name) {
                out.push(format!("{ctx} declared twice"));
            }
            visit(&r.condition, &mut |e| match e {
                Expr::Call { name, .. } => out.push(format!("{ctx}: function `{name}` is not available in a policy")),
                Expr::Path(segs) => match segs.as_slice() {
                    [PathSeg::Attr(root), PathSeg::Attr(fact), ..] if root == "output" => {
                        if !known.contains(&fact.as_str()) {
                            out.push(format!("{ctx}: `output.{fact}` is not known (known: {})", known.join(", ")));
                        }
                    }
                    [PathSeg::Attr(root), ..] if root == "output" => {
                        out.push(format!("{ctx}: name one fact, as in `output.{}`", known.first().unwrap_or(&"NAME")));
                    }
                    [PathSeg::Attr(root), ..] => out.push(format!("{ctx}: `{root}` is not available in a policy, only `output`")),
                    _ => out.push(format!("{ctx}: reference must start with a name")),
                },
                _ => {}
            });
        }
        out
    }

    /// Every rule a file with these facts breaks, in the policy's order.
    pub fn check(&self, facts: &Facts) -> Vec<Violation> {
        self.rules
            .iter()
            .filter_map(|r| {
                let why = match eval(&r.condition, &Output(facts)) {
                    Ok(Value::Bool(true)) => return None,
                    Ok(Value::Bool(false)) => seen(&r.condition, facts),
                    Ok(v) => format!("the condition must be true or false, got a {}", v.type_name()),
                    Err(e) => format!("cannot be checked: {e}"),
                };
                let reason = match (&r.message, why.is_empty()) {
                    (Some(m), true) => m.clone(),
                    (Some(m), false) => format!("{m} ({why})"),
                    (None, true) => "not met".into(),
                    (None, false) => format!("not met ({why})"),
                };
                Some(Violation { policy: self.name.clone(), rule: r.name.clone(), level: r.level, reason })
            })
            .collect()
    }
}

/// `output.width = 5000, output.height = 10`: the facts a condition reads, once each.
fn seen(condition: &Expr, facts: &Facts) -> String {
    let mut out: Vec<String> = vec![];
    visit(condition, &mut |e| {
        if let Expr::Path(segs) = e
            && let [_, PathSeg::Attr(fact), ..] = segs.as_slice()
            && let Some(v) = facts.get(fact)
        {
            let s = format!("output.{fact} = {v}");
            if !out.contains(&s) {
                out.push(s);
            }
        }
    });
    out.join(", ")
}

/// Calls `f` on `e` and on every expression inside it.
fn visit(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match e {
        Expr::Null | Expr::Bool(_) | Expr::Number(_) | Expr::Str(_) => {}
        Expr::Array(items) | Expr::Call { args: items, .. } => items.iter().for_each(|e| visit(e, f)),
        Expr::Object(items) => items.iter().for_each(|(_, e)| visit(e, f)),
        Expr::Template(parts) => {
            for p in parts {
                if let TemplatePart::Interp(e) = p {
                    visit(e, f);
                }
            }
        }
        Expr::Path(segs) => {
            for s in segs {
                if let PathSeg::Index(e) = s {
                    visit(e, f);
                }
            }
        }
        Expr::Unary { expr, .. } => visit(expr, f),
        Expr::Binary { lhs, rhs, .. } => {
            visit(lhs, f);
            visit(rhs, f);
        }
        Expr::Cond { cond, then, other } => {
            for e in [cond, then, other] {
                visit(e, f);
            }
        }
    }
}
