// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Tide asks the shell before anything runs. [`shell`]: its build and engine versions, for the
//! cache keys (ADR-028). [`commands`]: checks a plan's step commands against the shell's command registry before anything runs
//! (issue #101). The registry is the shell's: `hadal` links every app, Tide links none
//! (ADR-003), so Tide asks `hadal check` instead of keeping its own list.

use crate::plan::Plan;
use abyss_hadal_core::recipe::encode_commands;
use abyss_hadal_core::schema::Schema;
use command_registry::{Invocation, Pins};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// Every distinct command the workflow writes, with the first place it appears. Not the
/// `recipe.apply` Tide adds for a step's recipe: that is Tide's own. Most inputs share
/// their commands, so a batch of thousands of files is still a handful of commands.
fn distinct(plan: &Plan) -> Vec<(Invocation, String)> {
    let mut seen = BTreeMap::new();
    let mut out = vec![];
    for b in &plan.builds {
        for i in &b.inputs {
            for s in &i.steps {
                for c in &s.commands {
                    if seen.insert(encode_commands(&Pins::new(), std::slice::from_ref(c)), ()).is_none() {
                        out.push((c.clone(), format!("build `{}` step `{}` ({})", b.name, s.label, i.path.display())));
                    }
                }
            }
        }
    }
    out
}

/// Asks `hadal commands --json --engines` for the shell's build, apps and engine versions: what a
/// plan's cache keys need. An engine that cannot start is a warning here; a build that needs it
/// fails with the engine's own error.
pub fn shell(hadal: &Path) -> Result<Schema, Vec<String>> {
    let cannot = |why: String| vec![format!("cannot ask {} for its build and engine versions: {why}", hadal.display())];
    let out = Command::new(hadal)
        .args(["commands", "--json", "--engines"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| cannot(format!("{e} (name the shell with -hadal PATH or HADAL_BIN)")))?;
    match out.status.code() {
        Some(0) => {}
        // Usage: a shell from before `--json` existed.
        Some(2) => return Err(cannot("this hadal has no `commands --json --engines`; use a hadal built with this tide".into())),
        _ => return Err(cannot(format!("{}: {}", out.status, String::from_utf8_lossy(&out.stderr).trim()))),
    }
    let schema = Schema::parse(&String::from_utf8_lossy(&out.stdout)).map_err(|e| cannot(format!("its answer is not valid: {e}")))?;
    for e in &schema.engines {
        if let Some(why) = &e.error {
            tracing::warn!(port = e.port, "engine version unknown, so its inputs do not count as cached: {why}");
        }
    }
    Ok(schema)
}

/// Asks `hadal check` whether the shell accepts the workflow's pins and every step command: id,
/// argument names and types, after any upgrade. One error per bad pin, and one per refused command,
/// naming the build, the step and the first input it is planned for. A `hadal` that cannot
/// be run is an error too: a plan whose commands were not checked must not read as valid.
pub fn commands(plan: &Plan, hadal: &Path) -> Result<(), Vec<String>> {
    let found = distinct(plan);
    if found.is_empty() {
        return Ok(());
    }
    let cannot = |why: String| vec![format!("cannot check the step commands with {}: {why}", hadal.display())];
    let pins = plan.builds.iter().flat_map(|b| &b.inputs).flat_map(|i| &i.steps).next().map(|s| (*s.pins).clone()).unwrap_or_default();
    let text = encode_commands(&pins, &found.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>());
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

/// A line from `hadal check`: `command N: reason`, as an error at the place command N came from,
/// or `pins: reason`, about the workflow's `hadal` block.
fn refusal(line: &str, found: &[(Invocation, String)]) -> Option<String> {
    if line.starts_with("pins: ") {
        return Some(line.to_string());
    }
    let (n, reason) = line.strip_prefix("command ")?.split_once(": ")?;
    let (_, place) = found.get(n.parse::<usize>().ok()?.checked_sub(1)?)?;
    Some(format!("{place}: {reason}"))
}
