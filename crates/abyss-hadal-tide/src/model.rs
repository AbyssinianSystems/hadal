// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The suite's own workflow model. Nothing in this module knows about HCL.

use crate::expr::Expr;
use command_registry::Pins;
use media_policy::Policy;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Workflow {
    /// The command set versions the step commands were written for (`hadal` block, ADR-007).
    pub pins: Pins,
    pub variables: BTreeMap<String, Variable>,
    pub sources: Vec<Source>,
    pub builds: Vec<Build>,
    /// What an `export` can be checked against, by name (`policy = ["name"]`).
    pub policies: Vec<Policy>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub name: String,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub kind: String,
    pub name: String,
    pub attrs: BTreeMap<String, Expr>,
}

impl Source {
    pub fn address(&self) -> String {
        format!("source.{}.{}", self.kind, self.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Build {
    pub name: String,
    pub sources: Vec<String>,
    /// Steps, pauses and post-processors in file order. Order is meaningful.
    pub items: Vec<BuildItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BuildItem {
    Step(Step),
    /// `approval` is `"shared"` (default) or `"per_file"`; evaluated at plan time.
    Pause {
        name: String,
        message: Expr,
        approval: Option<Expr>,
    },
    PostProcessor {
        kind: String,
        attrs: BTreeMap<String, Expr>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// Which app runs the step. Shell 0.1 has one: `stub`.
    pub app: String,
    pub name: String,
    /// Commands in the command-file grammar, run in order.
    pub commands: Vec<CommandBlock>,
    /// A recipe file to apply (`recipe.apply`), after the commands.
    pub recipe: Option<Expr>,
    pub restart: Option<RestartPolicy>,
}

/// `command "id" { name = value ... }`: the same block as in command files.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandBlock {
    pub id: String,
    pub args: Vec<(String, Expr)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RestartPolicy {
    /// Extra tries after the first failure.
    pub attempts: u32,
}
