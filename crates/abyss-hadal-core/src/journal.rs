// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Working folders and crash journals (ADR-056).
//!
//! Under the state folder, `documents/` has one [`Folder`] per open document that needs one:
//!
//! - `lock`: held while the document is open. The OS lets go of it when the process dies, however
//!   it dies, which is how a later start tells a crash from a document open in another window.
//! - `source.<ext>`: for a document that has a Hadal document, the file its edits apply to.
//! - `files/<hash>.<ext>`: the images its strokes' brushes name and the files its edits placed, as they were
//!   when the edit ran (ADR-063).
//! - `kept-<port>`: what an engine had the document keep ([`abyss_hadal_app::PortEngine::keep`]), if it was opened
//!   from a Hadal document.
//! - `journal-<n>.jsonl`: the unsaved edits. The first line ([`Start`]) is the whole history when
//!   the journal began; each later line is what one command changed, so a command is in it whole or
//!   not at all.
//!
//! A line is handed to the OS before its command returns, so it survives the end of the process. The
//! disk is asked to keep it (`fsync`) on another thread right after, for a power cut: an `fsync` can
//! take longer than a frame.

use command_registry::{Change, Invocation, Pins};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

const FORMAT: u32 = 1;

/// A file's size and modification time: whether it is still the file that was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    len: u64,
    /// Since 1970.
    modified_ns: u64,
}

impl Stamp {
    pub(crate) fn of(path: &Path) -> io::Result<Stamp> {
        let m = path.metadata()?;
        let since = m.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default();
        Ok(Stamp { len: m.len(), modified_ns: since.as_nanos() as u64 })
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).truncate(false).write(true).open(path)
}

/// Held to add folders and to clear dead ones, so that neither meets the other half way.
fn lock_root(root: &Path) -> io::Result<File> {
    std::fs::create_dir_all(root)?;
    let lock = open_lock(&root.join("lock"))?;
    lock.lock()?;
    Ok(lock)
}

/// One document's working folder. Dropping the last reference deletes it, unless it holds a journal:
/// that is unsaved work, left for the next start to offer.
#[derive(Debug)]
pub(crate) struct Folder {
    dir: PathBuf,
    /// `None` only while dropping.
    lock: Option<File>,
    /// Which file in `files/` holds what was read from a path, and when.
    captured: Mutex<HashMap<PathBuf, (Stamp, PathBuf)>>,
}

/// Whether `name` is one that [`Folder::capture`] gives.
pub(crate) fn is_captured_name(name: &str) -> bool {
    let (hash, ext) = name.split_once('.').unwrap_or((name, "x"));
    hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && !ext.is_empty()
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Folder {
    pub(crate) fn create(root: &Path) -> Result<Arc<Folder>, String> {
        let make = || {
            let _root = lock_root(root)?;
            let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
            let mut n = 0;
            let dir = loop {
                let dir = root.join(format!("{ms}-{}-{n}", std::process::id()));
                match std::fs::create_dir(&dir) {
                    Ok(()) => break dir,
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => n += 1,
                    Err(e) => return Err(e),
                }
            };
            let lock = open_lock(&dir.join("lock"))?;
            lock.lock()?;
            Ok(Folder::held(dir, lock))
        };
        make().map(Arc::new).map_err(|e: io::Error| format!("{}: {e}", root.display()))
    }

    fn held(dir: PathBuf, lock: File) -> Folder {
        Folder { dir, lock: Some(lock), captured: Mutex::default() }
    }

    /// Takes over a folder whose process is gone. `None` if one still has it open.
    fn adopt(dir: PathBuf) -> io::Result<Option<Folder>> {
        let lock = open_lock(&dir.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Folder::held(dir, lock))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// Where a source with extension `ext` goes. Anything but letters and digits is left out.
    pub(crate) fn source(&self, ext: &str) -> PathBuf {
        let ext: String = ext.chars().filter(char::is_ascii_alphanumeric).collect();
        self.dir.join(format!("source.{ext}"))
    }

    pub(crate) fn holds(&self, path: &Path) -> bool {
        path.parent() == Some(&self.dir)
    }

    /// Where a captured file goes.
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.dir.join("files").join(name)
    }

    /// The name of a captured file, if `path` is one of this folder's.
    pub(crate) fn captured_name<'p>(&self, path: &'p Path) -> Option<&'p str> {
        let name = path.file_name()?.to_str().filter(|n| is_captured_name(n))?;
        (path == self.file(name)).then_some(name)
    }

    /// Copies an image that a brush names into the folder and returns the copy's path. The copy is named by
    /// what is in it, so it never changes, and the same picture is there once. One that is a copy already
    /// stays.
    pub(crate) fn capture(&self, path: &Path) -> Result<PathBuf, String> {
        if self.captured_name(path).is_some() {
            return Ok(path.to_path_buf());
        }
        let mut captured = self.captured.lock().unwrap_or_else(|e| e.into_inner());
        let mut copy = || {
            // Before the read, so a change during it shows the next time.
            let stamp = Stamp::of(path)?;
            if let Some((_, to)) = captured.get(path).filter(|(then, _)| *then == stamp) {
                return Ok(to.clone());
            }
            let bytes = std::fs::read(path)?;
            let mut name: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
            if let Some(ext) = ext.filter(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric())) {
                name = format!("{name}.{ext}");
            }
            let to = self.file(&name);
            if !to.is_file() {
                std::fs::create_dir_all(self.dir.join("files"))?;
                atomic_file::write(&to, &bytes)?;
            }
            captured.insert(path.to_path_buf(), (stamp, to.clone()));
            Ok(to)
        };
        copy().map_err(|e: io::Error| format!("{}: {e}", path.display()))
    }

    /// Where what the engine of `port` keeps goes.
    pub(crate) fn kept(&self, port: &str) -> PathBuf {
        self.dir.join(format!("kept-{port}"))
    }

    /// Deletes its journals.
    pub(crate) fn clear(&self) {
        remove(journals(&self.dir).unwrap_or_default());
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        self.lock.take();
        if journals(&self.dir).is_ok_and(|j| j.is_empty())
            && let Err(e) = std::fs::remove_dir_all(&self.dir)
            && e.kind() != ErrorKind::NotFound
        {
            // The next start clears it.
            tracing::debug!(dir = %self.dir.display(), "cannot remove a document's working folder: {e}");
        }
    }
}

/// The journals in `dir`, newest first.
fn journals(dir: &Path) -> io::Result<Vec<(u32, PathBuf)>> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir)? {
        let path = e?.path();
        let n = path.file_name().and_then(|n| n.to_str()?.strip_prefix("journal-")?.strip_suffix(".jsonl")?.parse().ok());
        out.extend(n.map(|n| (n, path)));
    }
    out.sort_unstable_by(|a, b| b.cmp(a));
    Ok(out)
}

/// A document and its whole history: a journal's first line, and what reading a journal gives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Start {
    pub(crate) journal: u32,
    pub(crate) app: String,
    pub(crate) name: String,
    pub(crate) source: PathBuf,
    pub(crate) stamp: Option<Stamp>,
    /// The Hadal document it was opened from or last saved to.
    pub(crate) file: Option<PathBuf>,
    /// The version of every command set in the build that wrote it.
    pub(crate) pins: Pins,
    pub(crate) done: Vec<Invocation>,
    /// In redo order.
    pub(crate) undone: Vec<Invocation>,
}

impl Start {
    pub(crate) const FORMAT: u32 = FORMAT;

    /// Repeats a command's changes. `false`, with nothing changed, if they do not fit.
    fn apply(&mut self, changes: Vec<Change>) -> bool {
        let counts = changes.iter().try_fold((self.done.len(), self.undone.len()), |(done, undone), c| match c {
            Change::Ran(_) => Some((done + 1, 0)),
            Change::Undid => Some((done.checked_sub(1)?, undone + 1)),
            Change::Redid => Some((done + 1, undone.checked_sub(1)?)),
        });
        if counts.is_none() {
            return false;
        }
        for c in changes {
            match c {
                Change::Ran(inv) => {
                    self.done.push(inv);
                    self.undone.clear();
                }
                Change::Undid => self.undone.insert(0, self.done.pop().expect("counted")),
                Change::Redid => self.done.push(self.undone.remove(0)),
            }
        }
        true
    }
}

/// Reads a journal up to its last whole command. A crash can cut the last line short, and a power
/// cut can leave anything after what the disk had kept.
fn read(path: &Path) -> Result<Start, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut lines = bytes.split_inclusive(|b| *b == b'\n').take_while(|l| l.ends_with(b"\n"));
    let first = lines.next().ok_or("it is empty")?;
    let version = serde_json::from_slice::<serde_json::Value>(first).ok().and_then(|v| v.get("journal")?.as_u64());
    if version.is_some_and(|v| v != u64::from(FORMAT)) {
        return Err("another version of Hadal wrote it".into());
    }
    let mut start: Start = serde_json::from_slice(first).map_err(|e| e.to_string())?;
    for line in lines {
        if !serde_json::from_slice(line).is_ok_and(|changes| start.apply(changes)) {
            break;
        }
    }
    Ok(start)
}

/// The thread that asks the disk to keep what journals wrote.
#[derive(Clone)]
pub(crate) struct Syncer(mpsc::Sender<Arc<File>>);

impl Syncer {
    pub(crate) fn start() -> io::Result<Syncer> {
        let (tx, rx) = mpsc::channel::<Arc<File>>();
        std::thread::Builder::new().name("hadal-journal".into()).spawn(move || {
            while let Ok(first) = rx.recv() {
                // One request covers every line written before it.
                let mut files = vec![first];
                while let Ok(f) = rx.try_recv() {
                    if !files.iter().any(|g| Arc::ptr_eq(g, &f)) {
                        files.push(f);
                    }
                }
                for f in files {
                    if let Err(e) = f.sync_all() {
                        tracing::warn!("a crash journal may not survive a power cut: {e}");
                    }
                }
            }
        })?;
        Ok(Syncer(tx))
    }

    fn sync(&self, file: Arc<File>) {
        let _ = self.0.send(file);
    }

    /// Makes new names in `dir` durable. Windows has no such call, and its file system journals names.
    fn sync_dir(&self, dir: &Path) {
        if cfg!(unix)
            && let Ok(d) = File::open(dir)
        {
            self.sync(d.into());
        }
    }
}

/// The open journal of one document.
pub(crate) struct Journal {
    file: Arc<File>,
    /// A write failed, so the file may end in half a line: nothing more goes into it.
    broken: bool,
    folder: Arc<Folder>,
}

impl Journal {
    /// Begins a journal at `start`, then deletes the folder's earlier ones.
    pub(crate) fn begin(folder: &Arc<Folder>, start: &Start, syncer: &Syncer) -> Result<Journal, String> {
        let begin = || {
            let old = journals(&folder.dir)?;
            let path = folder.dir.join(format!("journal-{}.jsonl", old.first().map_or(1, |(n, _)| n + 1)));
            let mut line = serde_json::to_vec(start)?;
            line.push(b'\n');
            let written = OpenOptions::new().create_new(true).append(true).open(&path).and_then(|mut f| f.write_all(&line).map(|()| f));
            let file = Arc::new(written.inspect_err(|_| drop(std::fs::remove_file(&path)))?);
            syncer.sync(file.clone());
            syncer.sync_dir(&folder.dir);
            folder.dir.parent().inspect(|root| syncer.sync_dir(root));
            remove(old);
            Ok(Journal { file, broken: false, folder: folder.clone() })
        };
        begin().map_err(|e: io::Error| format!("{}: {e}", folder.dir.display()))
    }

    /// Adds what one command changed. `false` if it could not: begin a new journal.
    pub(crate) fn append(&mut self, changes: &[Change], syncer: &Syncer) -> bool {
        let mut line = serde_json::to_vec(changes).expect("changes serialise");
        line.push(b'\n');
        self.broken = self.broken || (&*self.file).write_all(&line).is_err();
        if !self.broken {
            syncer.sync(self.file.clone());
        }
        !self.broken
    }

    /// Deletes the journal: its edits are saved, or the user let them go.
    pub(crate) fn discard(self) {
        self.folder.clear();
    }
}

fn remove(journals: Vec<(u32, PathBuf)>) {
    for (_, p) in journals {
        if let Err(e) = std::fs::remove_file(&p) {
            tracing::warn!(path = %p.display(), "cannot delete a crash journal, so the next start will offer it: {e}");
        }
    }
}

/// Unsaved edits of a Hadal that did not close, which `doc.recover` brings back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    /// What `doc.recover` and `doc.discard_recovery` call it.
    pub id: String,
    /// The document's name.
    pub name: String,
    /// The file the user knows it by.
    pub path: PathBuf,
    /// When its last edit was written.
    pub at: SystemTime,
    /// Why it cannot be read, if it cannot. Then `name` and `path` are the journal's own.
    pub problem: Option<String>,
}

/// Every journal under `root` whose process is gone, oldest first, and clears away the folders of
/// dead processes that hold none.
pub(crate) fn recoveries(root: &Path) -> Vec<Recovery> {
    let mut out = vec![];
    let (Ok(_root), Ok(dirs)) = (lock_root(root), std::fs::read_dir(root)) else { return out };
    for dir in dirs.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        // Dropping the folder is what clears it.
        let Ok(Some(folder)) = Folder::adopt(dir) else { continue };
        let Some((path, start)) = newest(&folder) else { continue };
        let at = path.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
        let id = folder.dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        out.push(match start {
            Ok(s) => Recovery { id, name: s.name, path: s.file.unwrap_or(s.source), at, problem: None },
            Err(e) => Recovery { id, name: "Unreadable journal".into(), path, at, problem: Some(e) },
        });
    }
    out.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
    out
}

/// The newest journal that can be read, else the newest with its problem.
fn newest(folder: &Folder) -> Option<(PathBuf, Result<Start, String>)> {
    let mut all: Vec<_> = journals(&folder.dir).ok()?.into_iter().map(|(_, p)| (p.clone(), read(&p))).collect();
    let i = all.iter().position(|(_, r)| r.is_ok()).unwrap_or(0);
    (!all.is_empty()).then(|| all.swap_remove(i))
}

fn adopt(root: &Path, id: &str) -> Result<Folder, String> {
    // `id` may come from a script: it names a folder in `root`, nothing else.
    let named = Path::new(id).components().eq([std::path::Component::Normal(id.as_ref())]) && root.join(id).is_dir();
    let folder = if named { Folder::adopt(root.join(id)).map_err(|e| format!("{id}: {e}"))? } else { None };
    folder.ok_or_else(|| format!("no edits to recover called `{id}`"))
}

/// Takes over the journal called `id`. Its files stay until a new journal in the folder replaces them.
pub(crate) fn take(root: &Path, id: &str) -> Result<(Arc<Folder>, Start), String> {
    let folder = adopt(root, id)?;
    let (_, start) = newest(&folder).ok_or_else(|| format!("no edits to recover called `{id}`"))?;
    Ok((folder.into(), start?))
}

pub(crate) fn discard(root: &Path, id: &str) -> Result<(), String> {
    adopt(root, id).map(|folder| folder.clear())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Start {
        Start {
            journal: FORMAT,
            app: "a".into(),
            name: "x.a".into(),
            source: "/x.a".into(),
            stamp: None,
            file: None,
            pins: Pins::new(),
            done: vec![],
            undone: vec![],
        }
    }

    fn root(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("hadal-journal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    /// Cut at every byte, a journal gives the state after some whole number of commands, never less
    /// than the lines before the cut hold.
    #[test]
    fn a_journal_cut_anywhere_reads_up_to_its_last_whole_command() {
        let root = root("cut");
        let folder = Folder::create(&root).unwrap();
        let syncer = Syncer::start().unwrap();
        let mut j = Journal::begin(&folder, &start(), &syncer).unwrap();
        let ran = |n: f64| Change::Ran(Invocation::new("a.b").arg("n", command_registry::Value::Float(n)));
        let commands = [vec![ran(0.1), ran(1e-7)], vec![Change::Undid], vec![Change::Redid], vec![Change::Undid, ran(3.0)]];
        let mut states = vec![start()];
        for c in &commands {
            assert!(j.append(c, &syncer));
            let mut next = states.last().unwrap().clone();
            assert!(next.apply(c.clone()));
            states.push(next);
        }
        assert_eq!(states[4].done.len(), 2);
        let path = journals(&folder.dir).unwrap()[0].1.clone();
        let whole = std::fs::read(&path).unwrap();
        let cut = root.join("cut.jsonl");
        for n in 0..=whole.len() {
            let lines = whole[..n].iter().filter(|b| **b == b'\n').count();
            for tail in [&b""[..], b"\0\0\0\n\0", b"[\"undid\",\"undid\",\"undid\"]\n"] {
                std::fs::write(&cut, [&whole[..n], tail].concat()).unwrap();
                match lines {
                    0 => assert!(read(&cut).is_err()),
                    l => assert_eq!(read(&cut).unwrap(), states[l - 1], "cut at {n}"),
                }
            }
        }
        j.discard();
        drop(folder);
        assert!(recoveries(&root).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn only_folders_nobody_holds_are_offered_or_cleared() {
        let root = root("held");
        let syncer = Syncer::start().unwrap();
        let folder = Folder::create(&root).unwrap();
        let j = Journal::begin(&folder, &start(), &syncer).unwrap();
        let empty = root.join("1-1-0");
        std::fs::create_dir(&empty).unwrap();
        assert_eq!(recoveries(&root), [], "still open here");
        assert!(!empty.exists(), "a dead folder without a journal is cleared");
        let id = folder.dir.file_name().unwrap().to_str().unwrap().to_string();
        assert!(take(&root, &id).is_err());

        // As the end of the process does: the files stay, the lock goes.
        drop((j, folder));
        let found = recoveries(&root);
        assert_eq!((found.len(), found[0].id.as_str(), found[0].name.as_str()), (1, id.as_str(), "x.a"));
        for bad in ["", "..", ".", "lock", "nope", "../held"] {
            assert!(take(&root, bad).is_err() && discard(&root, bad).is_err(), "{bad}");
        }

        // A newer journal that never got its first line does not hide the one before it.
        std::fs::write(root.join(&id).join("journal-2.jsonl"), "{\"jour").unwrap();
        assert_eq!(recoveries(&root)[0].problem, None);
        let (folder, s) = take(&root, &id).unwrap();
        assert_eq!(s, start());
        let j = Journal::begin(&folder, &s, &syncer).unwrap();
        assert_eq!(journals(&folder.dir).unwrap().len(), 1, "the new journal replaces both");
        drop((j, folder));

        std::fs::write(journals(&root.join(&id)).unwrap()[0].1.clone(), "{\"journal\":2}\n").unwrap();
        assert!(recoveries(&root)[0].problem.as_deref().unwrap().contains("another version"));
        assert!(take(&root, &id).is_err());
        discard(&root, &id).unwrap();
        assert!(!root.join(&id).exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
