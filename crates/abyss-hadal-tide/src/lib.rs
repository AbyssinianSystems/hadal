// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tide, the workflow orchestrator v0 (`docs/workflow-language.md`, "v0 scope"): HCL workflow
//! files with sources, ordered steps run per file, one pause type, post-processors, plan and
//! build, state with content hashes, restart on failure. Steps are the shell's own commands,
//! sent to a headless shell (`hadal serve`) over local IPC.
//!
//! Parsing, expressions and planning started from the Phase 0a spike (`spikes/hcl-workflow`).

pub mod apply;
pub mod check;
pub mod expr;
pub mod model;
pub mod output;
pub mod parse;
pub mod plan;
pub mod queue;
pub mod state;
pub mod watch;

use abyss_hadal_core::schema::Schema;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Loads, validates and plans a workflow file. Every error, not just the first. The step
/// commands themselves are the shell's to judge: [`check::commands`]. `shell` is the one that will
/// run the plan ([`check::shell`]): its build and engines are part of every cache key.
pub fn load(file: &Path, vars: &BTreeMap<String, String>, state: &state::State, shell: &Schema) -> Result<plan::Plan, Vec<String>> {
    load_files(file, vars, state, shell, None)
}

/// [`load`] for the inputs in `only` (absolute paths) and no others; `None` plans them all.
pub fn load_files(
    file: &Path,
    vars: &BTreeMap<String, String>,
    state: &state::State,
    shell: &Schema,
    only: Option<&BTreeSet<PathBuf>>,
) -> Result<plan::Plan, Vec<String>> {
    let (wf, vars) = read(file, vars)?;
    plan::plan_files(&wf, vars, &workflow_dir(file), state, shell, only)
}

/// The files now in the folders a workflow watches (`source "watch"`).
pub fn watched(file: &Path, vars: &BTreeMap<String, String>) -> Result<Vec<PathBuf>, Vec<String>> {
    let (wf, vars) = read(file, vars)?;
    plan::watched(&wf, vars, &workflow_dir(file))
}

/// Parses and validates a workflow file and settles its variables.
fn read(file: &Path, vars: &BTreeMap<String, String>) -> Result<(model::Workflow, BTreeMap<String, expr::Value>), Vec<String>> {
    let src = std::fs::read_to_string(file).map_err(|e| vec![format!("{}: {e}", file.display())])?;
    let wf = parse::parse_workflow(&src)?;
    let errs = plan::validate(&wf);
    if !errs.is_empty() {
        return Err(errs);
    }
    let vars = plan::resolve_vars(&wf, vars)?;
    Ok((wf, vars))
}

/// The workflow's folder: relative paths in the workflow and in its state resolve against it.
pub fn workflow_dir(file: &Path) -> PathBuf {
    std::path::absolute(file).ok().and_then(|p| p.parent().map(plan::normalize)).unwrap_or_else(|| PathBuf::from("."))
}

/// Default state file: `<workflow without .hcl / .tide.hcl>.tidestate.toml` beside it.
pub fn default_state_path(file: &Path) -> PathBuf {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix(".hcl").unwrap_or(&name);
    let stem = stem.strip_suffix(".tide").unwrap_or(stem);
    file.with_file_name(format!("{stem}.tidestate.toml"))
}
