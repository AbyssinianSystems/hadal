// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Watch folders (ADR-027): what `tide queue run -watch` does between entries. Each look lists
//! the folders in the `source "watch"` blocks of every watched workflow and queues one run over
//! the files that are new or changed.
//!
//! - A file counts once its size and modified time have held for [`SETTLE`] and it can be
//!   opened, so a file still being copied does not start a run.
//! - A file starts a run once per size and modified time, also across restarts of the runner
//!   ([`Seen`]), whatever became of that run.
//! - A file every build has cached starts nothing, nor does one a pending or waiting run of the
//!   same watch covers: that run reads the file as it is when it runs.
//! - The run is limited to its files, so an approval given to it cannot cover a file that landed
//!   later. A watch never approves anything itself.
//!
//! Folders are polled, as the queue is. The look happens on the runner's own thread: nothing it
//! could queue would start before the running entry ends anyway, and it never reads a workflow's
//! state file while a build writes it.

use crate::state::State as BuildState;
use abyss_hadal_core::paths::portable;
use abyss_hadal_core::queue::{Entry, Queue, Seen, State, Watch};
use abyss_hadal_core::schema::Schema;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// How long a file must stay unchanged before it counts as landed.
pub const SETTLE: Duration = Duration::from_secs(2);

/// Asks the shell for its build and engine versions.
type AskShell<'a> = &'a dyn Fn() -> Result<Schema, Vec<String>>;

/// The runner's memory of the watches.
#[derive(Default)]
pub struct Watcher {
    watches: HashMap<u64, Looked>,
}

struct Looked {
    /// As last written to the store.
    seen: Seen,
    /// Files not dealt with yet: their stamp, and since when it has held.
    settling: BTreeMap<PathBuf, (String, Instant)>,
}

impl Watcher {
    /// Looks at every watch once and returns the runs it queued. Fails only when the queue's own
    /// store does; what is wrong with one watch is recorded on that watch.
    ///
    /// `shell` asks the shell what it is ([`crate::check::shell`]), for the cache keys. It starts a
    /// process, so it is called only once files have landed.
    pub fn look(&mut self, queue: &Queue, shell: AskShell<'_>) -> Result<Vec<Entry>, String> {
        let watches = queue.watches()?;
        self.watches.retain(|id, _| watches.iter().any(|w| w.id == *id));
        let mut queued = vec![];
        for w in &watches {
            let looked = match self.watches.entry(w.id) {
                std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
                std::collections::hash_map::Entry::Vacant(v) => v.insert(Looked { seen: queue.seen(w.id)?, settling: BTreeMap::new() }),
            };
            queued.extend(looked.look(queue, w, shell, Instant::now())?);
        }
        Ok(queued)
    }
}

impl Looked {
    fn look(&mut self, queue: &Queue, w: &Watch, shell: AskShell<'_>, now: Instant) -> Result<Option<Entry>, String> {
        let workflow = Path::new(&w.workflow);
        let mut seen = self.seen.clone();
        let mut queued = None;
        match crate::watched(workflow, &w.vars) {
            Err(errs) => {
                // What was seen stays: a folder that comes back (a network drive) is not new.
                seen.problem = errs.join("\n");
                if seen.problem != self.seen.problem {
                    tracing::warn!(watch = w.id, "{}: {}", w.workflow, seen.problem);
                }
            }
            Ok(files) => {
                seen.problem.clear();
                let base = crate::workflow_dir(workflow);
                let landed = self.landed(&base, files, &mut seen, now);
                if !landed.is_empty() {
                    let run = to_run(queue, w, shell, &base, landed.keys().cloned().collect())?;
                    if !run.is_empty() {
                        queued = Some(queue.add_watched(w, run.iter().map(|p| portable(&base, p)).collect())?);
                    }
                    for (p, stamp) in landed {
                        self.settling.remove(&p);
                        seen.files.insert(portable(&base, &p), stamp);
                    }
                }
            }
        }
        // After the entry: a runner that dies in between queues the files again, and none is lost.
        if seen != self.seen {
            queue.write_seen(w.id, &seen)?;
            self.seen = seen;
        }
        Ok(queued)
    }

    /// The files of `files` that are new or changed and have settled, with their stamps. Drops
    /// what is remembered of files that are gone.
    fn landed(&mut self, base: &Path, files: Vec<PathBuf>, seen: &mut Seen, now: Instant) -> BTreeMap<PathBuf, String> {
        let there: BTreeMap<PathBuf, String> = files.into_iter().filter_map(|p| stamp(&p).map(|s| (p, s))).collect();
        let names: BTreeSet<String> = there.keys().map(|p| portable(base, p)).collect();
        seen.files.retain(|f, _| names.contains(f));
        self.settling.retain(|p, _| there.contains_key(p));
        let mut landed = BTreeMap::new();
        for (p, s) in there {
            if seen.files.get(&portable(base, &p)) == Some(&s) {
                self.settling.remove(&p);
                continue;
            }
            let (held, since) = self.settling.entry(p.clone()).or_insert_with(|| (s.clone(), now));
            if *held != s {
                (*held, *since) = (s, now);
            } else if now.duration_since(*since) >= SETTLE && std::fs::File::open(&p).is_ok() {
                // Windows refuses the open while another process copies the file in.
                landed.insert(p, s);
            }
        }
        landed
    }
}

/// Size and modified time; `None` when the file is gone.
fn stamp(p: &Path) -> Option<String> {
    let m = std::fs::metadata(p).ok()?;
    let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
    Some(format!("{}:{}", m.len(), modified.as_nanos()))
}

/// The files of `landed` that need a run of their own: not in a pending or waiting run of this
/// watch, and not cached in every build. A workflow that cannot be planned, or a shell that cannot
/// be asked, keeps them all: their run fails and says why.
fn to_run(queue: &Queue, w: &Watch, shell: AskShell<'_>, base: &Path, mut landed: BTreeSet<PathBuf>) -> Result<BTreeSet<PathBuf>, String> {
    for e in queue.list()?.iter().filter(|e| e.watch == Some(w.id) && matches!(e.status, State::Pending | State::Waiting)) {
        for f in &e.files {
            landed.remove(&crate::plan::normalize(&base.join(f)));
        }
    }
    if landed.is_empty() {
        return Ok(landed);
    }
    let workflow = Path::new(&w.workflow);
    let state_path = if w.state_file.is_empty() { crate::default_state_path(workflow) } else { PathBuf::from(&w.state_file) };
    let Ok(state) = BuildState::load(&state_path, base) else { return Ok(landed) };
    let Ok(shell) = shell() else { return Ok(landed) };
    let Ok(plan) = crate::load_files(workflow, &w.vars, &state, &shell, Some(&landed)) else { return Ok(landed) };
    Ok(plan.builds.iter().flat_map(|b| &b.inputs).filter(|i| !i.cached).map(|i| i.path.clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WF: &str = r#"
hadal {
  required_commands {
    stub = 1
  }
}
source "watch" "in" {
  path = "in"
  glob = "*.txt"
}
build "b" {
  sources = ["source.watch.in"]
  step "stub" "invert" {
    command "stub.invert" {}
  }
  post-processor "export" {
    path = "out/${input.name}"
  }
}
"#;

    struct Fixture {
        dir: PathBuf,
        queue: Queue,
        watch: Watch,
        looked: Looked,
        now: Instant,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let dir = std::env::temp_dir().join(format!("tide-watch-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("in")).unwrap();
            std::fs::write(dir.join("w.tide.hcl"), WF).unwrap();
            let queue = Queue::at(dir.join("queue"));
            let watch = queue.watch(&dir.join("w.tide.hcl"), None, BTreeMap::new()).unwrap();
            let looked = Looked { seen: Seen::default(), settling: BTreeMap::new() };
            Fixture { dir, queue, watch, looked, now: Instant::now() }
        }

        fn put(&self, name: &str, text: &str) {
            std::fs::write(self.dir.join("in").join(name), text).unwrap();
        }

        /// The files of the run a look `secs` later queued.
        fn after(&mut self, secs: u64) -> Vec<String> {
            self.now += Duration::from_secs(secs);
            self.looked.look(&self.queue, &self.watch, &|| Ok(Schema::default()), self.now).unwrap().map(|e| e.files).unwrap_or_default()
        }

        fn restart(&mut self) {
            self.looked = Looked { seen: self.queue.seen(self.watch.id).unwrap(), settling: BTreeMap::new() };
        }

        fn set(&self, id: u64, status: State) {
            self.queue
                .update(|es| {
                    es.iter_mut().find(|e| e.id == id).unwrap().status = status;
                    Ok(())
                })
                .unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_file_counts_once_it_stops_changing_and_only_once() {
        let mut f = Fixture::new("settle");
        f.put("a.txt", "1");
        f.put("skipped.jpg", "1");
        assert!(f.after(0).is_empty());
        f.put("a.txt", "still copying");
        assert!(f.after(5).is_empty(), "changed since the last look");
        assert!(f.after(1).is_empty(), "not for long enough");
        assert_eq!(f.after(1), ["in/a.txt"]);
        f.set(1, State::Failed);
        assert!(f.after(5).is_empty());
        f.restart();
        assert!(f.after(0).is_empty() && f.after(5).is_empty(), "nor after a restart, though the run failed");
        f.put("a.txt", "an edit");
        assert!(f.after(1).is_empty());
        assert_eq!(f.after(2), ["in/a.txt"], "a changed file is new work");
        let e = f.queue.get(2).unwrap();
        assert_eq!((e.watch, e.approve.len(), e.status), (Some(1), 0, State::Pending));
    }

    #[test]
    fn files_that_land_during_a_review_get_their_own_run() {
        let mut f = Fixture::new("batch");
        f.put("a.txt", "1");
        f.after(0);
        assert_eq!(f.after(2), ["in/a.txt"]);
        f.set(1, State::Waiting);
        f.put("b.txt", "1");
        f.put("a.txt", "changed while it waits");
        f.after(1);
        assert_eq!(f.after(2), ["in/b.txt"], "a.txt is still run 1's");
        assert_eq!(f.queue.get(1).unwrap().files, ["in/a.txt"]);
        assert_eq!(f.queue.list().unwrap().len(), 2);
    }

    #[test]
    fn finished_files_start_nothing() {
        let mut f = Fixture::new("cached");
        f.put("a.txt", "1");
        f.put("b.txt", "1");
        let wf = f.dir.join("w.tide.hcl");
        let mut state = BuildState::load(&crate::default_state_path(&wf), &f.dir).unwrap();
        let plan = crate::load(&wf, &BTreeMap::new(), &state, &Schema::default()).unwrap();
        state.record("b", &plan.builds[0].inputs[0].path, &plan.builds[0].inputs[0].key, vec![]);
        state.save(&crate::default_state_path(&wf)).unwrap();
        f.after(0);
        assert_eq!(f.after(2), ["in/b.txt"]);
    }

    #[test]
    fn a_shell_that_cannot_be_asked_loses_no_files() {
        let mut f = Fixture::new("no-shell");
        f.put("a.txt", "1");
        assert!(f.after(0).is_empty());
        let e = f.looked.look(&f.queue, &f.watch, &|| Err(vec!["no hadal".into()]), f.now + SETTLE).unwrap();
        assert_eq!(e.expect("a run, to fail with the reason").files, ["in/a.txt"]);
    }

    #[test]
    fn a_watch_says_what_is_wrong_and_recovers() {
        let mut f = Fixture::new("problem");
        f.put("a.txt", "1");
        std::fs::write(f.dir.join("w.tide.hcl"), "build {").unwrap();
        assert!(f.after(0).is_empty());
        assert!(f.queue.seen(1).unwrap().problem.contains("syntax"));
        std::fs::write(f.dir.join("w.tide.hcl"), WF.replace("\"in\"\n  glob", "\"gone\"\n  glob")).unwrap();
        f.after(1);
        assert!(f.queue.seen(1).unwrap().problem.contains("gone"));
        std::fs::write(f.dir.join("w.tide.hcl"), WF).unwrap();
        f.after(1);
        assert_eq!(f.after(2), ["in/a.txt"]);
        assert_eq!(f.queue.seen(1).unwrap().problem, "");
        // A workflow that reads but cannot be planned: the run is queued, to fail with the reason.
        std::fs::write(f.dir.join("w.tide.hcl"), WF.replace("out/", "in/")).unwrap();
        f.put("b.txt", "1");
        f.after(1);
        assert_eq!(f.after(2), ["in/b.txt"]);
    }
}
