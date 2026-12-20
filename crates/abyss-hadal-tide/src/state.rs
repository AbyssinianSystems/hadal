// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Build state, Terraform style: per build and input, the key that ran and the outputs it
//! wrote with their content hashes; and which pauses were approved. Stored as TOML next to the
//! workflow (`<name>.tidestate.toml`) unless `-state` says otherwise.
//!
//! Every path in the file (inputs, outputs, per-file approvals) is written relative to the
//! workflow's folder with `/` separators (`paths::portable`, the rule recipes follow in
//! ADR-008), so a project that moves, or is checked out elsewhere, keeps its state. A path with
//! no relative form (another Windows drive) stays absolute. The folder is the workflow's, not
//! the state file's: `-state` may put the file anywhere.

use abyss_hadal_core::paths::{normalize, portable};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// 2: paths relative to the workflow's folder. 1 (absolute paths) is still read and rewritten.
const FORMAT: u32 = 2;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub format: u32,
    #[serde(default)]
    pub builds: BTreeMap<String, BuildState>,
    /// The workflow's folder, which stored paths are relative to. Not stored. Empty (the
    /// `Default`) keeps paths as given.
    #[serde(skip)]
    base: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildState {
    #[serde(default)]
    pub approved: BTreeSet<String>,
    /// Keyed by the input's path, relative to the workflow's folder.
    #[serde(default)]
    pub inputs: BTreeMap<String, InputState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputState {
    pub key: String,
    pub outputs: Vec<OutputState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputState {
    /// Relative to the workflow's folder once recorded; [`State::record`] takes any spelling.
    pub path: String,
    pub sha256: String,
}

/// SHA-256 of a file, streamed: the file is never held in memory whole.
pub fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut std::fs::File::open(p)?, &mut h)?;
    Ok(crate::plan::hex(&h.finalize()))
}

impl State {
    /// An empty state for the workflow in `base`.
    pub fn new(base: &Path) -> State {
        State { format: FORMAT, builds: BTreeMap::new(), base: base.to_path_buf() }
    }

    /// The state for the workflow in `base`. A missing file is an empty state; a malformed one
    /// is an error (never silently reset). A format 1 file has its absolute paths rewritten
    /// relative to `base`, so its approvals carry over.
    pub fn load(p: &Path, base: &Path) -> Result<State, String> {
        match std::fs::read_to_string(p) {
            Ok(s) => {
                let mut st: State = toml::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))?;
                st.base = base.to_path_buf();
                match st.format {
                    FORMAT => {}
                    1 => st.upgrade_from_1(),
                    other => return Err(format!("{}: state format {other} is not {FORMAT}", p.display())),
                }
                Ok(st)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::new(base)),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    fn upgrade_from_1(&mut self) {
        let base = self.base.clone();
        let port = |s: &str| portable(&base, Path::new(s));
        for b in self.builds.values_mut() {
            b.approved = std::mem::take(&mut b.approved)
                .into_iter()
                .map(|a| match a.split_once('=') {
                    Some((pause, file)) => format!("{pause}={}", port(file)),
                    None => a,
                })
                .collect();
            b.inputs = std::mem::take(&mut b.inputs)
                .into_iter()
                .map(|(k, mut v)| {
                    v.outputs.iter_mut().for_each(|o| o.path = port(&o.path));
                    (port(&k), v)
                })
                .collect();
        }
        self.format = FORMAT;
    }

    /// How the state file names `p`.
    fn stored(&self, p: &Path) -> String {
        portable_or(&self.base, p)
    }

    /// The file a stored path names.
    fn resolved(&self, stored: &str) -> PathBuf {
        let p = Path::new(stored);
        if p.is_absolute() || self.base.as_os_str().is_empty() { p.to_path_buf() } else { normalize(&self.base.join(p)) }
    }

    /// Written atomically and durably (`atomic-file`), so a crash or power loss never leaves
    /// half or none of a state file, and a planted temp-name symlink cannot redirect it.
    pub fn save(&self, p: &Path) -> Result<(), String> {
        let text = format!(
            "# Tide build state. Written by `tide build`; safe to delete (everything reruns).\n{}",
            toml::to_string(self).map_err(|e| e.to_string())?
        );
        atomic_file::write(p, text.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))
    }

    pub fn approved(&self, build: &str, pause: &str) -> bool {
        self.builds.get(build).is_some_and(|b| b.approved.contains(pause))
    }

    pub fn approve(&mut self, build: &str, pause: &str) {
        self.builds.entry(build.to_string()).or_default().approved.insert(pause.to_string());
    }

    /// Per-file approvals are stored as `PAUSE=INPUT PATH` (relative to the workflow's folder).
    /// A whole-pause approval covers every file.
    pub fn approved_file(&self, build: &str, pause: &str, input: &Path) -> bool {
        self.approved(build, pause) || self.approved(build, &format!("{pause}={}", self.stored(input)))
    }

    pub fn approve_file(&mut self, build: &str, pause: &str, input: &Path) {
        self.approve(build, &format!("{pause}={}", self.stored(input)));
    }

    /// The input ran with this key and every output it wrote is still on disk, unchanged.
    pub fn is_cached(&self, build: &str, input: &Path, key: &str) -> bool {
        let Some(s) = self.builds.get(build).and_then(|b| b.inputs.get(&self.stored(input))) else { return false };
        s.key == key && s.outputs.iter().all(|o| sha256_file(&self.resolved(&o.path)).is_ok_and(|h| h == o.sha256))
    }

    /// Output paths may be absolute or relative to the workflow's folder; they are stored
    /// relative.
    pub fn record(&mut self, build: &str, input: &Path, key: &str, mut outputs: Vec<OutputState>) {
        for o in &mut outputs {
            o.path = self.stored(&self.resolved(&o.path));
        }
        let input = self.stored(input);
        self.builds.entry(build.to_string()).or_default().inputs.insert(input, InputState { key: key.to_string(), outputs });
    }

    pub fn forget(&mut self, build: &str, input: &Path) {
        if let Some(b) = self.builds.get_mut(build) {
            b.inputs.remove(&portable_or(&self.base, input));
        }
    }
}

fn portable_or(base: &Path, p: &Path) -> String {
    if base.as_os_str().is_empty() { p.display().to_string() } else { portable(base, p) }
}
