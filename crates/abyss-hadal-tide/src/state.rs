// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Build state, Terraform style: per build and input, the key that ran and the outputs it
//! wrote with their content hashes; and which pauses were approved. Stored as TOML next to the
//! workflow (`<name>.tidestate.toml`) unless `-state` says otherwise.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const FORMAT: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub format: u32,
    #[serde(default)]
    pub builds: BTreeMap<String, BuildState>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildState {
    #[serde(default)]
    pub approved: BTreeSet<String>,
    /// Keyed by the input's path.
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
    /// A missing file is an empty state; a malformed one is an error (never silently reset).
    pub fn load(p: &Path) -> Result<State, String> {
        match std::fs::read_to_string(p) {
            Ok(s) => {
                let st: State = toml::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))?;
                if st.format != FORMAT {
                    return Err(format!("{}: state format {} is not {FORMAT}", p.display(), st.format));
                }
                Ok(st)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State { format: FORMAT, builds: BTreeMap::new() }),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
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

    /// Per-file approvals are stored as `PAUSE=INPUT PATH`. A whole-pause approval covers every
    /// file.
    pub fn approved_file(&self, build: &str, pause: &str, input: &Path) -> bool {
        self.approved(build, pause) || self.approved(build, &format!("{pause}={}", input.display()))
    }

    pub fn approve_file(&mut self, build: &str, pause: &str, input: &Path) {
        self.approve(build, &format!("{pause}={}", input.display()));
    }

    /// The input ran with this key and every output it wrote is still on disk, unchanged.
    pub fn is_cached(&self, build: &str, input: &Path, key: &str) -> bool {
        let Some(s) = self.builds.get(build).and_then(|b| b.inputs.get(&input.display().to_string())) else { return false };
        s.key == key && s.outputs.iter().all(|o| sha256_file(Path::new(&o.path)).is_ok_and(|h| h == o.sha256))
    }

    pub fn record(&mut self, build: &str, input: &Path, key: &str, outputs: Vec<OutputState>) {
        self.builds
            .entry(build.to_string())
            .or_default()
            .inputs
            .insert(input.display().to_string(), InputState { key: key.to_string(), outputs });
    }

    pub fn forget(&mut self, build: &str, input: &Path) {
        if let Some(b) = self.builds.get_mut(build) {
            b.inputs.remove(&input.display().to_string());
        }
    }
}
