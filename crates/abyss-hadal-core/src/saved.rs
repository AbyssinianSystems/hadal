// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hadal documents on disk (ADR-056, ADR-063): a zip archive that holds
//!
//! - `document.toml`: the format, the app that owns it and the name of the source entry;
//! - `history.hcl`: the applied edits, as a recipe;
//! - `redo.hcl`: the undone edits in redo order, as a recipe;
//! - `source.<ext>`: the file the edits apply to, byte for byte;
//! - `files/<hash>.<ext>`: the images that brushes name and the files that were placed. The histories
//!   name them like this;
//! - `kept/<port>`: what an engine wants back when the document opens, such as painted tiles
//!   ([`PortEngine::keep`](abyss_hadal_app::PortEngine::keep)). A cache: without it the document is the same.
//!
//! The last two are what format 2 adds. A document without them is written as format 1, which older
//! builds read. Only `kept` entries are compressed.
//!
//! Every app's documents share this layout; the extension says whose they are.

use crate::journal::{Folder, Stamp, is_captured_name};
use crate::recipe::{self, CommandFile};
use abyss_hadal_app::{DocId, Kept};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// The latest format, and the one that `files` and `kept` need.
const FORMAT: u32 = 2;
const MANIFEST: &str = "document.toml";
const HISTORY: &str = "history.hcl";
const REDO: &str = "redo.hcl";
/// What the names of a document's own files begin with, in the archive and in its histories.
pub(crate) const FILES: &str = "files/";
const KEPT: &str = "kept/";

/// The most text read from one entry. A larger one is not a history anyone made by hand.
const MAX_TEXT: u64 = 256 << 20;

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    app: String,
    source: String,
}

/// What each engine wants kept, by port, once it has answered.
pub(crate) type Keeping = Vec<(&'static str, mpsc::Receiver<Option<Kept>>)>;

/// One save: everything it writes, as the document was when the command ran.
#[derive(Debug)]
pub(crate) struct Save {
    pub(crate) doc: DocId,
    pub(crate) path: PathBuf,
    pub(crate) app: &'static str,
    /// Both as recipe text.
    pub(crate) done: String,
    pub(crate) undone: String,
    /// The names of the captured files (`Folder::file`) that the edits name.
    pub(crate) files: BTreeSet<String>,
    /// Taken by the one write.
    pub(crate) keeping: Mutex<Keeping>,
    /// The history position the file will hold.
    pub(crate) position: u64,
    pub(crate) source: PathBuf,
    pub(crate) stamp: Option<Stamp>,
    /// Where Hadal's own copy of the source is, or goes if `source` is still the user's file.
    pub(crate) copy: PathBuf,
    /// Holds `copy` and `files`.
    pub(crate) folder: Arc<Folder>,
}

impl Save {
    /// Copies the source if it is still the user's, then writes the document.
    pub(crate) fn write(&self) -> Result<(), String> {
        if self.source != self.copy {
            // Not `fs::copy`: a read-only original would leave a copy Hadal cannot replace or delete.
            let copied = File::open(&self.source).and_then(|mut from| io::copy(&mut from, &mut File::create(&self.copy)?));
            copied.map_err(|e| format!("{}: {e}", self.source.display()))?;
        }
        // After the copy, so a change during it shows too.
        if let Some(opened) = self.stamp
            && Stamp::of(&self.source).ok() != Some(opened)
        {
            return Err(format!(
                "{} changed on disk after it was opened, so a saved copy would not match what you see; undo that change, or export a recipe and apply it to the new file",
                self.source.display()
            ));
        }
        self.write_zip().map_err(|e| format!("{}: {e}", self.path.display()))
    }

    fn write_zip(&self) -> io::Result<()> {
        let mut source = File::open(&self.copy)?;
        let large = source.metadata()?.len() >= u32::MAX.into();
        let name = self.copy.file_name().and_then(|n| n.to_str()).expect("named by Folder::source");
        let keeping = std::mem::take(&mut *self.keeping.lock().unwrap_or_else(|e| e.into_inner()));
        // An engine whose thread is gone keeps nothing.
        let kept: Vec<_> = keeping.into_iter().filter_map(|(port, answer)| Some((port, answer.recv().ok()??))).collect();
        let format = if self.files.is_empty() && kept.is_empty() { 1 } else { FORMAT };
        let manifest = Manifest { format, app: self.app.into(), source: name.into() };
        let manifest = toml::to_string(&manifest).expect("a manifest serialises");

        let out = atomic_file::Pending::new(&self.path)?;
        let mut zip = ZipWriter::new(BufWriter::new(out.file()));
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (entry, text) in [(MANIFEST, &manifest), (HISTORY, &self.done), (REDO, &self.undone)] {
            zip.start_file(entry, stored)?;
            zip.write_all(text.as_bytes())?;
        }
        zip.start_file(name, stored.large_file(large))?;
        io::copy(&mut source, &mut zip)?;
        for name in &self.files {
            let mut file = File::open(self.folder.file(name))?;
            zip.start_file(format!("{FILES}{name}"), stored.large_file(file.metadata()?.len() >= u32::MAX.into()))?;
            io::copy(&mut file, &mut zip)?;
        }
        // Fast, and still a tenth of the size where little was painted.
        let packed = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(1));
        for (port, Kept(parts)) in &kept {
            let large = parts.iter().map(|p| p.len() as u64).sum::<u64>() >= u32::MAX.into();
            zip.start_file(format!("{KEPT}{port}"), packed.large_file(large))?;
            parts.iter().try_for_each(|p| zip.write_all(p))?;
        }
        zip.finish()?.flush()?;
        out.commit()
    }
}

/// A Hadal document as read: its source, its files and what engines kept are in `folder`.
#[derive(Debug)]
pub(crate) struct Opened {
    pub(crate) app: String,
    pub(crate) source: PathBuf,
    pub(crate) done: CommandFile,
    pub(crate) undone: CommandFile,
    /// The names of the files that came with it.
    pub(crate) files: BTreeSet<String>,
    pub(crate) folder: Arc<Folder>,
}

/// Reads the document at `path` and puts its source in `folder`. Errors do not name `path`.
pub(crate) fn read(path: &Path, folder: Arc<Folder>) -> Result<Opened, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut zip = ZipArchive::new(io::BufReader::new(file)).map_err(|e| format!("not a Hadal document: {e}"))?;
    let mut text = |name: &str| {
        let entry = zip.by_name(name).map_err(|e| format!("not a Hadal document: {name}: {e}"))?;
        let mut s = String::new();
        let n = entry.take(MAX_TEXT + 1).read_to_string(&mut s).map_err(|e| format!("{name}: {e}"))?;
        if n as u64 > MAX_TEXT { Err(format!("{name} is too large")) } else { Ok(s) }
    };
    let manifest = text(MANIFEST)?;
    let version = manifest.parse::<toml::Table>().ok().and_then(|t| t.get("format")?.as_integer());
    if let Some(v) = version.filter(|v| !(1..=i64::from(FORMAT)).contains(v)) {
        let newer = if v > i64::from(FORMAT) { "a newer Hadal wrote it, so update Hadal to open it: " } else { "" };
        return Err(format!("{newer}document format {v} is not supported (this build reads 1 to {FORMAT})"));
    }
    let manifest: Manifest = toml::from_str(&manifest).map_err(|e| format!("{MANIFEST}: {e}"))?;
    let mut edits = |name| recipe::parse(&text(name)?).map_err(|e| format!("{name}: {e}"));
    let (done, undone) = (edits(HISTORY)?, edits(REDO)?);
    // The name comes from the file: only its extension reaches the file system.
    let ext = manifest.source.strip_prefix("source.").and_then(|_| Path::new(&manifest.source).extension()?.to_str());
    let source = folder.source(ext.unwrap_or_default());
    if source.file_name() != Some(manifest.source.as_ref()) {
        return Err(format!("{MANIFEST}: bad source name {:?}", manifest.source));
    }
    let mut entry = zip.by_name(&manifest.source).map_err(|e| format!("{}: {e}", manifest.source))?;
    let copied = File::create(&source).and_then(|mut out| io::copy(&mut entry, &mut out));
    copied.map_err(|e| format!("{}: {e}", source.display()))?;
    drop(entry);
    let mut files = BTreeSet::new();
    if manifest.format > 1 {
        let names = names_under(&zip, FILES);
        // Any other name could reach outside the folder.
        for name in names.into_iter().filter(|n| is_captured_name(n)) {
            extract(&mut zip, &format!("{FILES}{name}"), &folder.file(&name))?;
            files.insert(name);
        }
        extract_kept(&mut zip, &folder)?;
    }
    Ok(Opened { app: manifest.app, source, done, undone, files, folder })
}

type Archive = ZipArchive<io::BufReader<File>>;

/// The entries whose names begin with `prefix`, without it.
fn names_under(zip: &Archive, prefix: &str) -> Vec<String> {
    zip.file_names().filter_map(|n| Some(n.ok()?.strip_prefix(prefix)?.to_string())).collect()
}

fn extract(zip: &mut Archive, name: &str, to: &Path) -> Result<(), String> {
    let mut write = || {
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        io::copy(&mut zip.by_name(name)?, &mut File::create(to)?)
    };
    write().map(drop).map_err(|e: io::Error| format!("{name}: {e}"))
}

fn extract_kept(zip: &mut Archive, folder: &Folder) -> Result<(), String> {
    let plain = |p: &String| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    for port in names_under(zip, KEPT).into_iter().filter(plain) {
        let to = folder.kept(&port);
        if let Err(e) = extract(zip, &format!("{KEPT}{port}"), &to) {
            // Only a cache. Half of one is no use.
            tracing::warn!("what the {port} engine kept in a document does not read: {e}");
            let _ = std::fs::remove_file(to);
        }
    }
    Ok(())
}

/// Puts what engines kept in the document at `path` in `folder`, for edits that a crash journal has and
/// the document may have too.
pub(crate) fn read_kept(path: &Path, folder: &Folder) -> Result<(), String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut zip = ZipArchive::new(io::BufReader::new(file)).map_err(|e| e.to_string())?;
    extract_kept(&mut zip, folder)
}
