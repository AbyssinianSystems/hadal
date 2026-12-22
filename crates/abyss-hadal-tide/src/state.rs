// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Build state, Terraform style: per build and input, the key that ran and the outputs it
//! wrote with their content hashes; and which content each pause was approved for. Stored as TOML
//! next to the workflow (`<name>.tidestate.toml`) unless `-state` says otherwise.
//!
//! Every path in the file (inputs, outputs, per-file approvals) is written relative to the
//! workflow's folder with `/` separators (`paths::portable`, the rule recipes follow in
//! ADR-008), so a project that moves, or is checked out elsewhere, keeps its state. A path with
//! no relative form (another Windows drive) stays absolute. The folder is the workflow's, not
//! the state file's: `-state` may put the file anywhere.
//!
//! An approval names the input and the key it had (ADR-022), so it lapses when the input's bytes
//! or the work planned for it change. The file itself is trusted: anyone who can write it can
//! approve a pause.

use abyss_hadal_core::paths::{normalize, portable};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// 3: approvals carry the approved input's key. 2: paths relative to the workflow's folder.
/// Older files are read and rewritten: 1 has its paths made relative, and both lose their
/// approvals, which don't say what content was approved.
const FORMAT: u32 = 3;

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
    /// Formats 1 and 2: approvals by name only. Read so an old file still loads, then dropped.
    #[serde(default, skip_serializing)]
    approved: BTreeSet<String>,
    /// Pause name -> input path (relative to the workflow's folder) -> the input's key when it
    /// was approved.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub approvals: BTreeMap<String, BTreeMap<String, String>>,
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
    hash_stream(&mut std::fs::File::open(p)?, &mut h)?;
    Ok(crate::plan::hex(&h.finalize()))
}

/// Feeds everything left in `r` to `h` and returns the byte count. sha2 0.11 hashers are not
/// `io::Write`, so `io::copy` can't do this.
pub(crate) fn hash_stream(r: &mut impl std::io::Read, h: &mut Sha256) -> std::io::Result<u64> {
    let mut buf = [0; 8192];
    let mut total = 0;
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(total),
            Ok(n) => {
                h.update(&buf[..n]);
                total += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

impl State {
    /// An empty state for the workflow in `base`.
    pub fn new(base: &Path) -> State {
        State { format: FORMAT, builds: BTreeMap::new(), base: base.to_path_buf() }
    }

    /// The state for the workflow in `base`. A missing file is an empty state; a malformed one
    /// is an error (never silently reset). Older formats are upgraded (see [`FORMAT`]).
    pub fn load(p: &Path, base: &Path) -> Result<State, String> {
        match std::fs::read_to_string(p) {
            Ok(s) => {
                let mut st: State = toml::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))?;
                st.base = base.to_path_buf();
                match st.format {
                    FORMAT => {}
                    1 => {
                        st.paths_from_1();
                        st.approvals_from_2(p);
                    }
                    2 => st.approvals_from_2(p),
                    other => return Err(format!("{}: state format {other} is not {FORMAT}", p.display())),
                }
                Ok(st)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::new(base)),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// Approvals up to format 2 name no content, so they cannot be trusted to cover what is there
    /// now: the pauses ask again.
    fn approvals_from_2(&mut self, p: &Path) {
        let dropped: usize = self.builds.values_mut().map(|b| std::mem::take(&mut b.approved).len()).sum();
        if dropped > 0 {
            tracing::warn!("{}: dropped {dropped} approval(s) from an older state format; approve again", p.display());
        }
        self.format = FORMAT;
    }

    fn paths_from_1(&mut self) {
        let base = self.base.clone();
        let port = |s: &str| portable(&base, Path::new(s));
        for b in self.builds.values_mut() {
            b.inputs = std::mem::take(&mut b.inputs)
                .into_iter()
                .map(|(k, mut v)| {
                    v.outputs.iter_mut().for_each(|o| o.path = port(&o.path));
                    (port(&k), v)
                })
                .collect();
        }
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

    /// The pause was approved for this input as it is now: `key` is the plan's key for it.
    pub fn approved(&self, build: &str, pause: &str, input: &Path, key: &str) -> bool {
        self.builds
            .get(build)
            .and_then(|b| b.approvals.get(pause))
            .and_then(|files| files.get(&self.stored(input)))
            .is_some_and(|k| k == key)
    }

    /// Approves the pause for this input with this key, replacing an approval of other content.
    pub fn approve(&mut self, build: &str, pause: &str, input: &Path, key: &str) {
        let input = self.stored(input);
        let b = self.builds.entry(build.to_string()).or_default();
        b.approvals.entry(pause.to_string()).or_default().insert(input, key.to_string());
    }

    /// Drops the build's approvals of anything but `current` (each input and its key), so an
    /// approval does not come back when a changed input is changed back.
    ///
    /// `partial`: `current` is only some of the build's inputs, so approvals of the others stay;
    /// they are another run's.
    pub fn retain_approvals<'a>(&mut self, build: &str, current: impl Iterator<Item = (&'a Path, &'a str)>, partial: bool) {
        let current: BTreeMap<String, &str> = current.map(|(p, k)| (self.stored(p), k)).collect();
        if let Some(b) = self.builds.get_mut(build) {
            for files in b.approvals.values_mut() {
                files.retain(|p, k| current.get(p).map_or(partial, |c| c == k));
            }
            b.approvals.retain(|_, files| !files.is_empty());
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Digest from Python's hashlib: a file longer than two read buffers, not a multiple of one.
    #[test]
    fn hash_stream_reads_past_one_buffer() {
        let bytes: Vec<u8> = (0..20_001u32).map(|i| (i % 251) as u8).collect();
        let mut h = Sha256::new();
        assert_eq!(hash_stream(&mut bytes.as_slice(), &mut h).unwrap(), 20_001);
        assert_eq!(crate::plan::hex(&h.finalize()), "3eee5646666c9906dba5acca426f9924e1b999588be04b96cfe4c1012a507508");
    }
}
