// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks a plan's step commands against the shell's command registry before anything runs
//! (issue #101). The registry is the shell's: `hadal` links every app, Tide links none
//! (ADR-003), so Tide asks `hadal check` instead of keeping its own list.

use crate::plan::Plan;
use abyss_hadal_core::recipe::encode_commands;
use command_registry::Invocation;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// Every distinct step command in the plan, with the first place it appears. Most inputs share
/// their commands, so a batch of thousands of files is still a handful of commands.
fn distinct(plan: &Plan) -> Vec<(Invocation, String)> {
    let mut seen = BTreeMap::new();
    let mut out = vec![];
    for b in &plan.builds {
        for i in &b.inputs {
            for s in &i.steps {
                for c in &s.commands {
                    if seen.insert(encode_commands(std::slice::from_ref(c)), ()).is_none() {
                        out.push((c.clone(), format!("build `{}` step `{}` ({})", b.name, s.label, i.path.display())));
                    }
                }
            }
        }
    }
    out
}

/// Asks `hadal check` whether the shell accepts every step command: id, version, argument
/// names and types. One error per refused command, naming the build, the step and the first
/// input it is planned for. A `hadal` that cannot be run is an error too: a plan whose
/// commands were not checked must not read as valid.
pub fn commands(plan: &Plan, hadal: &Path) -> Result<(), Vec<String>> {
    let found = distinct(plan);
    if found.is_empty() {
        return Ok(());
    }
    let cannot = |why: String| vec![format!("cannot check the step commands with {}: {why}", hadal.display())];
    let text = encode_commands(&found.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>());
    let mut child = Command::new(hadal)
        .args(["check", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| cannot(format!("{e} (name the shell with -hadal PATH or HADAL_BIN)")))?;
    // `hadal check` reads all of stdin before it prints, so writing first cannot deadlock. A
    // shell that exits early closes the pipe; its exit status below says why.
    let _ = child.stdin.take().expect("piped stdin").write_all(text.as_bytes());
    let out = child.wait_with_output().map_err(|e| cannot(e.to_string()))?;
    if out.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let refused: Vec<String> = stdout.lines().filter_map(|l| refusal(l, &found)).collect();
    if out.status.code() == Some(1) && !refused.is_empty() && refused.len() == stdout.lines().count() {
        return Err(refused);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(cannot(match out.status.code() {
        // Usage: a shell from before `hadal check` existed.
        Some(2) => "this hadal has no `check` command; use a hadal built with this tide".into(),
        _ => format!("{}: {}", out.status, stderr.trim()),
    }))
}

/// `command N: reason` from `hadal check`, as an error at the place command N came from.
fn refusal(line: &str, found: &[(Invocation, String)]) -> Option<String> {
    let (n, reason) = line.strip_prefix("command ")?.split_once(": ")?;
    let (_, place) = found.get(n.parse::<usize>().ok()?.checked_sub(1)?)?;
    Some(format!("{place}: {reason}"))
}
