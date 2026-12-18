//! Phase 0a spike 3: parse a Packer-style HCL workflow into the suite's own model,
//! validate it, resolve load-time expressions and print a plan.

pub mod expr;
pub mod model;
pub mod parse;
pub mod plan;

pub use parse::parse_workflow;
