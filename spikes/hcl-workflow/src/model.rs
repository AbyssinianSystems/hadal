//! The suite's own workflow model. Nothing in this module knows about HCL.

use crate::expr::Expr;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Workflow {
    pub variables: BTreeMap<String, Variable>,
    pub sources: Vec<Source>,
    pub builds: Vec<Build>,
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
    Pause { name: String, message: Expr },
    PostProcessor { kind: String, attrs: BTreeMap<String, Expr> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// Which app runs the step: raw, raster, generative, ...
    pub app: String,
    pub name: String,
    pub attrs: BTreeMap<String, Expr>,
    pub restart: Option<RestartPolicy>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RestartPolicy {
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub name: String,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub name: String,
    /// Kept as an expression: evaluated against each output at export time.
    pub condition: Expr,
}
