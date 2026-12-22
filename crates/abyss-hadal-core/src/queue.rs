// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The export queue's store (ADR-020): a persistent, ordered list of Tide workflow runs, kept as
//! plain text in the Hadal state folder (`queue/`).
//!
//! The store is the whole interface between the processes that touch the queue. The shell's
//! `queue.*` commands and `tide queue add|approve|cancel|remove` change it; the runner
//! (`tide queue run`) reads it, runs the entries and writes their status back; anything may read
//! it. No process talks to another: a cancel is a flag the runner sees on its next look.
//!
//! Files in the folder:
//! - `queue.toml`: the entries. Every change takes `queue.lock`, reads the file, changes it and
//!   writes it back through `atomic-file`, so two processes never lose each other's change and a
//!   reader never sees half a file.
//! - `runner.lock`: held for as long as a runner lives. The OS drops it when the runner dies,
//!   however it dies, so "is a runner up" never depends on a pid file being cleaned up.
//! - `runs/<id>.toml`: one entry's inputs and steps with their states. Only the runner writes it.
//! - `watches.toml` and `watches/<id>.toml`: watch folders ([`Watch`], ADR-027).
//!
//! This module holds the store only. Running a workflow is Tide's (`abyss-hadal-tide`), which
//! the shell does not link.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

mod watch;
pub use watch::{Seen, Watch};

/// Format of `queue.toml` and of `runs/<id>.toml`.
const FORMAT: u32 = 1;

/// The reason a cancelled entry carries. A cancelled entry is `failed` with this reason: the
/// seven states have no "cancelled" (issue #14).
pub const CANCELLED: &str = "cancelled";

/// The seven workflow states (`docs/workflow-language.md`, "Workflow states"). An entry is
/// `pending`, `running`, `waiting`, `complete` or `failed`; inputs and steps use all seven.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// In the queue, not looked at yet.
    Pending,
    /// Planned: will run in this run.
    Planned,
    Running,
    /// Stopped at a pause, for a person.
    Waiting,
    Complete,
    /// Unchanged since it last ran, so skipped.
    Cached,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Pending => "pending",
            State::Planned => "planned",
            State::Running => "running",
            State::Waiting => "waiting",
            State::Complete => "complete",
            State::Cached => "cached",
            State::Failed => "failed",
        }
    }
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(self.as_str())
    }
}

/// One queued workflow run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Given once, in order, never reused. Entries run lowest id first.
    pub id: u64,
    /// The workflow file, absolute.
    pub workflow: String,
    /// The Tide state file, absolute. Empty: the default, beside the workflow.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state_file: String,
    pub status: State,
    /// Why the entry failed (the text `tide build` prints) or what it waits for.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Approvals given through the queue and not yet handed to a run, as `tide build -approve`
    /// takes them: `PAUSE` or `PAUSE=FILE`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub approve: BTreeSet<String>,
    /// Set by a cancel while the entry runs; the runner stops the run when it sees it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel: bool,
    /// The watch that queued the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<u64>,
    /// The only inputs the entry runs (and so the only ones an approval of it covers), relative
    /// to the workflow's folder. Empty: every input the workflow finds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// `-var` values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
}

impl Entry {
    /// Done with, one way or the other: nothing will run it again.
    pub fn finished(&self) -> bool {
        matches!(self.status, State::Complete | State::Failed)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    format: u32,
    next_id: u64,
    #[serde(default)]
    entries: Vec<Entry>,
}

/// One entry's run, input by input: `runs/<id>.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub format: u32,
    #[serde(default)]
    pub builds: Vec<RunBuild>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunBuild {
    pub name: String,
    #[serde(default)]
    pub inputs: Vec<RunInput>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunInput {
    /// Relative to the workflow's folder, `/` separators.
    pub path: String,
    pub state: State,
    /// Steps, pauses and post-processors in the order they happen.
    #[serde(default)]
    pub steps: Vec<RunStep>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunStep {
    pub name: String,
    pub state: State,
    /// Set when the row is a pause: what `approve` takes for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<RunPause>,
}

/// A pause as an approval names it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunPause {
    /// `BUILD.NAME`.
    pub name: String,
    /// Each file can be approved on its own (`BUILD.NAME=FILE`). One file's approval does
    /// not release a shared pause, so a UI must not offer it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub per_file: bool,
}

impl Run {
    pub fn new(builds: Vec<RunBuild>) -> Run {
        Run { format: FORMAT, builds }
    }
}

/// Held while a runner lives; dropping it (or the process ending) frees the queue for the next
/// runner.
#[derive(Debug)]
pub struct RunnerLock(#[allow(dead_code)] File);

/// The queue in one folder.
#[derive(Debug, Clone)]
pub struct Queue {
    dir: PathBuf,
}

impl Queue {
    /// The queue kept in `dir` (the state folder's `queue/`). Nothing is created until the
    /// first change.
    pub fn at(dir: impl Into<PathBuf>) -> Queue {
        Queue { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file(&self) -> PathBuf {
        self.dir.join("queue.toml")
    }

    fn run_file(&self, id: u64) -> PathBuf {
        self.dir.join("runs").join(format!("{id}.toml"))
    }

    fn open_lock(&self, name: &str) -> Result<File, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let p = self.dir.join(name);
        File::options().create(true).truncate(false).write(true).open(&p).map_err(|e| format!("{}: {e}", p.display()))
    }

    fn load(&self) -> Result<Stored, String> {
        let p = self.file();
        match settled(|| std::fs::read_to_string(&p)) {
            Ok(s) => {
                let q: Stored = toml::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))?;
                if q.format != FORMAT {
                    return Err(format!("{}: queue format {} is not {FORMAT}", p.display(), q.format));
                }
                Ok(q)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Stored { format: FORMAT, next_id: 1, entries: vec![] }),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// Every entry, in the order they run.
    pub fn list(&self) -> Result<Vec<Entry>, String> {
        Ok(self.load()?.entries)
    }

    pub fn get(&self, id: u64) -> Result<Entry, String> {
        self.list()?.into_iter().find(|e| e.id == id).ok_or_else(|| no_entry(id))
    }

    /// Changes the entries under the queue lock. An `Err` from `f` writes nothing.
    pub fn update<T>(&self, f: impl FnOnce(&mut Vec<Entry>) -> Result<T, String>) -> Result<T, String> {
        self.change(|q| f(&mut q.entries))
    }

    /// Held while a store file is read, changed and written back.
    fn lock(&self) -> Result<File, String> {
        let lock = self.open_lock("queue.lock")?;
        lock.lock().map_err(|e| format!("{}: {e}", self.dir.join("queue.lock").display()))?;
        Ok(lock)
    }

    fn change<T>(&self, f: impl FnOnce(&mut Stored) -> Result<T, String>) -> Result<T, String> {
        let _lock = self.lock()?;
        let mut q = self.load()?;
        let out = f(&mut q)?;
        let text = format!(
            "# The Hadal export queue (ADR-020). Change it with `tide queue` or the shell's queue.* commands.\n{}",
            toml::to_string(&q).map_err(|e| e.to_string())?
        );
        let p = self.file();
        settled(|| atomic_file::write(&p, text.as_bytes())).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(out)
    }

    /// Adds a run of `workflow` at the end of the queue. Paths are stored absolute. The workflow
    /// is only checked to be a file: what is wrong inside it shows when the entry runs, as the
    /// entry's failure.
    pub fn add(&self, workflow: &Path, state_file: Option<&Path>, vars: BTreeMap<String, String>) -> Result<Entry, String> {
        if !workflow.is_file() {
            return Err(format!("not a file: {}", workflow.display()));
        }
        let (workflow, state_file) = (absolute(workflow)?, state_file.map(absolute).transpose()?.unwrap_or_default());
        self.push(workflow, state_file, vars, None, vec![])
    }

    /// Adds a run of a watch's workflow over `files` only. The watch's paths are absolute
    /// already.
    pub fn add_watched(&self, w: &Watch, files: Vec<String>) -> Result<Entry, String> {
        // An empty list would mean every file.
        if files.is_empty() {
            return Err(format!("watch {}: no files to run", w.id));
        }
        self.push(w.workflow.clone(), w.state_file.clone(), w.vars.clone(), Some(w.id), files)
    }

    fn push(
        &self,
        workflow: String,
        state_file: String,
        vars: BTreeMap<String, String>,
        watch: Option<u64>,
        files: Vec<String>,
    ) -> Result<Entry, String> {
        self.change(|q| {
            let e = Entry {
                id: q.next_id,
                workflow,
                state_file,
                status: State::Pending,
                reason: String::new(),
                approve: BTreeSet::new(),
                cancel: false,
                watch,
                files,
                vars,
            };
            q.next_id += 1;
            q.entries.push(e.clone());
            Ok(e)
        })
    }

    /// Records an approval (`PAUSE` or `PAUSE=FILE`) for the entry's next run and puts a waiting
    /// entry back in line. An entry that is pending or running keeps its place and gets the
    /// approval on its next run.
    pub fn approve(&self, id: u64, approval: &str) -> Result<Entry, String> {
        if approval.is_empty() || approval.starts_with('=') {
            return Err("an approval names a pause: PAUSE or PAUSE=FILE".into());
        }
        self.update(|entries| {
            let e = find(entries, id)?;
            if e.finished() {
                return Err(format!("entry {id} is {}; nothing waits for approval", e.status));
            }
            e.approve.insert(approval.to_string());
            if e.status == State::Waiting {
                e.status = State::Pending;
                e.reason.clear();
            }
            Ok(e.clone())
        })
    }

    /// Cancels an entry: it ends `failed` with the reason [`CANCELLED`]. A running entry is
    /// flagged and its runner stops it; with no runner up (it died) the entry is marked at once.
    /// What the run finished stays in the workflow's own state.
    pub fn cancel(&self, id: u64) -> Result<Entry, String> {
        let runner_up = self.runner_up();
        self.update(|entries| {
            let e = find(entries, id)?;
            if e.finished() {
                return Err(format!("entry {id} is already {}", e.status));
            }
            if e.status == State::Running && runner_up {
                e.cancel = true;
            } else {
                e.status = State::Failed;
                e.reason = CANCELLED.into();
                e.cancel = false;
            }
            Ok(e.clone())
        })
    }

    /// Takes an entry out of the queue. A running one must be cancelled first.
    pub fn remove(&self, id: u64) -> Result<Entry, String> {
        let runner_up = self.runner_up();
        let e = self.update(|entries| {
            let i = entries.iter().position(|e| e.id == id).ok_or_else(|| no_entry(id))?;
            if entries[i].status == State::Running && runner_up {
                return Err(format!("entry {id} is running; cancel it first"));
            }
            Ok(entries.remove(i))
        })?;
        let _ = std::fs::remove_file(self.run_file(id));
        Ok(e)
    }

    /// Becomes the queue's runner, or `None` when another process already is.
    pub fn runner_lock(&self) -> Result<Option<RunnerLock>, String> {
        let f = self.open_lock("runner.lock")?;
        match f.try_lock() {
            Ok(()) => Ok(Some(RunnerLock(f))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(format!("{}: {e}", self.dir.join("runner.lock").display())),
        }
    }

    /// Whether a runner holds the queue right now.
    pub fn runner_up(&self) -> bool {
        self.dir.is_dir() && matches!(self.runner_lock(), Ok(None))
    }

    /// The entry's inputs and steps, once it has been planned. `None` before that.
    pub fn run(&self, id: u64) -> Result<Option<Run>, String> {
        let p = self.run_file(id);
        match settled(|| std::fs::read_to_string(&p)) {
            Ok(s) => toml::from_str(&s).map(Some).map_err(|e| format!("{}: {e}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// Writes the entry's run. The runner's call; nothing else writes this file.
    pub fn write_run(&self, id: u64, run: &Run) -> Result<(), String> {
        let p = self.run_file(id);
        let dir = p.parent().expect("runs/");
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let text = toml::to_string(run).map_err(|e| e.to_string())?;
        settled(|| atomic_file::write(&p, text.as_bytes())).map_err(|e| format!("{}: {e}", p.display()))
    }
}

/// Runs a file operation, trying again for up to half a second while Windows refuses it because
/// another process has the file open: it will not replace a file someone is reading, nor open
/// one being replaced. The GUI reads the store twice a second, and a refused write would
/// otherwise stop the runner. Elsewhere this is one plain call.
fn settled<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    for _ in 0..50 {
        match f() {
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION)) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            r => return r,
        }
    }
    f()
}

fn absolute(p: &Path) -> Result<String, String> {
    std::path::absolute(p).map(|a| crate::paths::normalize(&a).display().to_string()).map_err(|e| format!("{}: {e}", p.display()))
}

fn no_entry(id: u64) -> String {
    format!("no queue entry {id}")
}

fn find(entries: &mut [Entry], id: u64) -> Result<&mut Entry, String> {
    entries.iter_mut().find(|e| e.id == id).ok_or_else(|| no_entry(id))
}

/// `NAME=VALUE` lines as `-var` values: how `queue.add` takes them in one text argument.
pub fn parse_vars(text: &str) -> Result<BTreeMap<String, String>, String> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| match l.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => Ok((k.trim().to_string(), v.to_string())),
            _ => Err(format!("vars: `{l}` is not NAME=VALUE")),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> (PathBuf, Queue, PathBuf) {
        let dir = std::env::temp_dir().join(format!("hadal-queue-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wf = dir.join("w.tide.hcl");
        std::fs::write(&wf, "").unwrap();
        (dir.clone(), Queue::at(dir.join("queue")), wf)
    }

    #[test]
    fn entries_keep_their_order_and_ids_are_never_reused() {
        let (dir, q, wf) = temp("order");
        assert_eq!(q.list().unwrap(), []);
        assert!(!q.runner_up(), "an empty folder has no runner");
        let a = q.add(&wf, None, BTreeMap::from([("k".to_string(), "v=1".to_string())])).unwrap();
        let b = q.add(&wf, Some(Path::new("s.toml")), BTreeMap::new()).unwrap();
        assert_eq!((a.id, b.id), (1, 2));
        assert!(Path::new(&a.workflow).is_absolute() && Path::new(&b.state_file).is_absolute());
        q.remove(2).unwrap();
        assert_eq!(q.add(&wf, None, BTreeMap::new()).unwrap().id, 3);
        let again = Queue::at(q.dir());
        assert_eq!(again.list().unwrap().iter().map(|e| e.id).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(again.get(1).unwrap(), a);
        assert!(q.add(&dir.join("missing.hcl"), None, BTreeMap::new()).unwrap_err().contains("not a file"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn approve_puts_a_waiting_entry_back_in_line() {
        let (dir, q, wf) = temp("approve");
        q.add(&wf, None, BTreeMap::new()).unwrap();
        q.update(|e| {
            e[0].status = State::Waiting;
            e[0].reason = "pause review".into();
            Ok(())
        })
        .unwrap();
        let e = q.approve(1, "review=a.hstb").unwrap();
        assert_eq!((e.status, e.reason.as_str()), (State::Pending, ""));
        assert!(e.approve.contains("review=a.hstb"));
        assert!(q.approve(1, "").is_err() && q.approve(9, "review").unwrap_err().contains("no queue entry 9"));
        q.update(|e| {
            e[0].status = State::Complete;
            Ok(())
        })
        .unwrap();
        assert!(q.approve(1, "review").unwrap_err().contains("is complete"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_flags_a_running_entry_only_while_a_runner_is_up() {
        let (dir, q, wf) = temp("cancel");
        for _ in 0..3 {
            q.add(&wf, None, BTreeMap::new()).unwrap();
        }
        // Not running: cancelled at once.
        let e = q.cancel(1).unwrap();
        assert_eq!((e.status, e.reason.as_str()), (State::Failed, CANCELLED));
        assert!(q.cancel(1).unwrap_err().contains("already failed"));
        let running = |id: usize| {
            q.update(|e| {
                e[id - 1].status = State::Running;
                Ok(())
            })
            .unwrap()
        };
        // Running under a live runner: flagged, the runner does the rest.
        running(2);
        let lock = q.runner_lock().unwrap().expect("no other runner");
        assert!(q.runner_up() && q.runner_lock().unwrap().is_none());
        let e = q.cancel(2).unwrap();
        assert_eq!((e.status, e.cancel), (State::Running, true));
        assert!(q.remove(2).unwrap_err().contains("cancel it first"));
        drop(lock);
        // Marked running by a runner that died: cancelled at once, and removable.
        running(3);
        assert!(!q.runner_up());
        assert_eq!(q.cancel(3).unwrap().status, State::Failed);
        q.remove(2).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_run_round_trips_and_a_removed_entry_takes_it_along() {
        let (dir, q, wf) = temp("run");
        q.add(&wf, None, BTreeMap::new()).unwrap();
        assert_eq!(q.run(1).unwrap(), None);
        let run = Run::new(vec![RunBuild {
            name: "b".into(),
            inputs: vec![RunInput {
                path: "in/a.hstb".into(),
                state: State::Running,
                steps: vec![
                    RunStep { name: "stub.invert".into(), state: State::Complete, pause: None },
                    RunStep {
                        name: "pause review".into(),
                        state: State::Waiting,
                        pause: Some(RunPause { name: "b.review".into(), per_file: true }),
                    },
                    RunStep { name: "export".into(), state: State::Planned, pause: None },
                ],
            }],
        }]);
        q.write_run(1, &run).unwrap();
        assert_eq!(q.run(1).unwrap(), Some(run));
        q.remove(1).unwrap();
        assert_eq!(q.run(1).unwrap(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A UI polls the store while the runner writes it: neither side may see an error or half a
    /// file (on Windows a reader can block the replace).
    #[test]
    fn a_polling_reader_never_breaks_a_writer() {
        let (dir, q, wf) = temp("poll");
        q.add(&wf, None, BTreeMap::new()).unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let reader = s.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    assert_eq!(q.list().unwrap().len(), 1);
                    q.run(1).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            });
            let writes: Result<(), String> = (0..100).try_for_each(|i| {
                q.update(|e| {
                    e[0].reason = format!("write {i}");
                    Ok(())
                })?;
                q.write_run(1, &Run::new(vec![]))
            });
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            reader.join().unwrap();
            writes.unwrap();
        });
        assert_eq!(q.get(1).unwrap().reason, "write 99");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn vars_are_name_value_lines() {
        assert_eq!(
            parse_vars("a=1\n\n b =x=y\n").unwrap(),
            BTreeMap::from([("a".to_string(), "1".to_string()), ("b".to_string(), "x=y".to_string())])
        );
        assert!(parse_vars("nope").is_err() && parse_vars("=v").is_err());
    }
}
