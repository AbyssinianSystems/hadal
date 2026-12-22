// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The queue's watches (ADR-027): workflows whose `source "watch"` folders the runner looks at,
//! queueing a run for the files that land in them.
//!
//! - `watches.toml`: the watches. Changed under `queue.lock`, like the entries.
//! - `watches/<id>.toml`: what the runner has dealt with, and what stops the watch from working.
//!   Only the runner writes it.

use super::{Queue, absolute, settled};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Format of `watches.toml` and of `watches/<id>.toml`.
const FORMAT: u32 = 1;

/// One watched workflow. Which folders it watches is the workflow's to say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// Given once, in order, never reused.
    pub id: u64,
    /// The workflow file, absolute.
    pub workflow: String,
    /// The Tide state file, absolute. Empty: the default, beside the workflow.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state_file: String,
    /// `-var` values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    format: u32,
    next_id: u64,
    #[serde(default)]
    watches: Vec<Watch>,
}

/// What the runner knows about one watch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seen {
    pub format: u32,
    /// Why the watch does not work at the moment (a broken workflow, a missing folder). Empty:
    /// it works.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub problem: String,
    /// Each file dealt with, relative to the workflow's folder, and its size and modified time
    /// then. A file starts a run once per such stamp.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

impl Default for Seen {
    fn default() -> Seen {
        Seen { format: FORMAT, problem: String::new(), files: BTreeMap::new() }
    }
}

/// Reads a store file, or `None` when there is none.
fn read<T: DeserializeOwned>(p: &Path, format: impl Fn(&T) -> u32) -> Result<Option<T>, String> {
    match settled(|| std::fs::read_to_string(p)) {
        Ok(s) => {
            let t: T = toml::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))?;
            match format(&t) {
                FORMAT => Ok(Some(t)),
                other => Err(format!("{}: watch format {other} is not {FORMAT}", p.display())),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// Whether two stored paths lead to one file, through symlinks too. Two watches over one file
/// would run everything twice.
fn same_file(a: &str, b: &str) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

impl Queue {
    fn watches_file(&self) -> PathBuf {
        self.dir.join("watches.toml")
    }

    fn seen_file(&self, id: u64) -> PathBuf {
        self.dir.join("watches").join(format!("{id}.toml"))
    }

    fn load_watches(&self) -> Result<Stored, String> {
        Ok(read(&self.watches_file(), |s: &Stored| s.format)?.unwrap_or(Stored { format: FORMAT, next_id: 1, watches: vec![] }))
    }

    fn change_watches<T>(&self, f: impl FnOnce(&mut Stored) -> Result<T, String>) -> Result<T, String> {
        let _lock = self.lock()?;
        let mut s = self.load_watches()?;
        let out = f(&mut s)?;
        let text = format!(
            "# Workflows the Hadal export queue watches folders for (ADR-027). Change it with `tide queue` or the shell's queue.* commands.\n{}",
            toml::to_string(&s).map_err(|e| e.to_string())?
        );
        let p = self.watches_file();
        settled(|| atomic_file::write(&p, text.as_bytes())).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(out)
    }

    /// Every watch, oldest first.
    pub fn watches(&self) -> Result<Vec<Watch>, String> {
        Ok(self.load_watches()?.watches)
    }

    /// Watches the folders `workflow` names in its `source "watch"` blocks, from the runner's
    /// next look on. The workflow is only checked to be a file; what is wrong inside it shows in
    /// [`Seen::problem`].
    pub fn watch(&self, workflow: &Path, state_file: Option<&Path>, vars: BTreeMap<String, String>) -> Result<Watch, String> {
        if !workflow.is_file() {
            return Err(format!("not a file: {}", workflow.display()));
        }
        let (workflow, state_file) = (absolute(workflow)?, state_file.map(absolute).transpose()?.unwrap_or_default());
        self.change_watches(|s| {
            if let Some(w) =
                s.watches.iter().find(|w| same_file(&w.workflow, &workflow) && same_file(&w.state_file, &state_file) && w.vars == vars)
            {
                return Err(format!("watch {} already watches for {workflow}", w.id));
            }
            let w = Watch { id: s.next_id, workflow, state_file, vars };
            s.next_id += 1;
            s.watches.push(w.clone());
            Ok(w)
        })
    }

    /// Stops a watch. Runs it already queued stay in the queue.
    pub fn unwatch(&self, id: u64) -> Result<Watch, String> {
        let w = self.change_watches(|s| {
            let i = s.watches.iter().position(|w| w.id == id).ok_or_else(|| format!("no watch {id}"))?;
            Ok(s.watches.remove(i))
        })?;
        let _ = std::fs::remove_file(self.seen_file(id));
        Ok(w)
    }

    /// What the runner has recorded for a watch; empty before its first look.
    pub fn seen(&self, id: u64) -> Result<Seen, String> {
        Ok(read(&self.seen_file(id), |s: &Seen| s.format)?.unwrap_or_default())
    }

    /// The runner's call; nothing else writes this file.
    pub fn write_seen(&self, id: u64, seen: &Seen) -> Result<(), String> {
        let p = self.seen_file(id);
        let dir = p.parent().expect("watches/");
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let text = toml::to_string(seen).map_err(|e| e.to_string())?;
        settled(|| atomic_file::write(&p, text.as_bytes())).map_err(|e| format!("{}: {e}", p.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watches_are_kept_once_each_and_their_ids_are_never_reused() {
        let dir = std::env::temp_dir().join(format!("hadal-watches-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wf = dir.join("w.tide.hcl");
        std::fs::write(&wf, "").unwrap();
        let q = Queue::at(dir.join("queue"));
        assert_eq!(q.watches().unwrap(), []);
        let one = q.watch(&wf, None, BTreeMap::new()).unwrap();
        assert!(q.watch(&wf, None, BTreeMap::new()).unwrap_err().contains("watch 1 already"));
        // The same file by another path (macOS: `/var` is `/private/var`).
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&dir, dir.join("link")).unwrap();
            assert!(q.watch(&dir.join("link/w.tide.hcl"), None, BTreeMap::new()).unwrap_err().contains("watch 1 already"));
        }
        let vars = BTreeMap::from([("k".to_string(), "v".to_string())]);
        assert_eq!(q.watch(&wf, None, vars.clone()).unwrap().id, 2, "other values are another watch");
        assert!(q.watch(&dir.join("missing.hcl"), None, BTreeMap::new()).unwrap_err().contains("not a file"));

        assert_eq!(q.seen(2).unwrap(), Seen::default());
        let seen = Seen { problem: "p".into(), files: BTreeMap::from([("in/a".to_string(), "1:2".to_string())]), ..Seen::default() };
        q.write_seen(2, &seen).unwrap();
        assert_eq!(q.seen(2).unwrap(), seen);
        q.unwatch(2).unwrap();
        assert_eq!(q.seen(2).unwrap(), Seen::default());
        assert!(q.unwatch(2).unwrap_err().contains("no watch 2"));
        assert_eq!(q.watch(&wf, None, vars).unwrap().id, 3);
        assert_eq!(Queue::at(q.dir()).watches().unwrap()[0], one);
        assert_eq!(q.list().unwrap(), [], "a watch is not an entry");
        let _ = std::fs::remove_dir_all(dir);
    }
}
