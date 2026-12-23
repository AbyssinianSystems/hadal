// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hadal documents on disk (ADR-056): a zip archive, stored without compression, that holds
//!
//! - `document.toml`: the format, the app that owns it and the name of the source entry;
//! - `history.hcl`: the applied edits, as a recipe;
//! - `redo.hcl`: the undone edits in redo order, as a recipe;
//! - `source.<ext>`: the file the edits apply to, byte for byte.
//!
//! Every app's documents share this layout; the extension says whose they are.

use crate::docs::DocId;
use crate::journal::{Folder, Stamp};
use crate::recipe::{self, CommandFile};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const FORMAT: u32 = 1;
const MANIFEST: &str = "document.toml";
const HISTORY: &str = "history.hcl";
const REDO: &str = "redo.hcl";

/// The most text read from one entry. A larger one is not a history anyone made by hand.
const MAX_TEXT: u64 = 256 << 20;

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    app: String,
    source: String,
}

/// One save: everything it writes, as the document was when the command ran.
#[derive(Debug)]
pub(crate) struct Save {
    pub(crate) doc: DocId,
    pub(crate) path: PathBuf,
    pub(crate) app: &'static str,
    /// Both as recipe text.
    pub(crate) done: String,
    pub(crate) undone: String,
    /// The history position the file will hold.
    pub(crate) position: u64,
    pub(crate) source: PathBuf,
    pub(crate) stamp: Option<Stamp>,
    /// Where Hadal's own copy of the source is, or goes if `source` is still the user's file.
    pub(crate) copy: PathBuf,
    /// Holds `copy`.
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
        let manifest = Manifest { format: FORMAT, app: self.app.into(), source: name.into() };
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
        zip.finish()?.flush()?;
        out.commit()
    }
}

/// A Hadal document as read: its source is a file in `folder`.
#[derive(Debug)]
pub(crate) struct Opened {
    pub(crate) app: String,
    pub(crate) source: PathBuf,
    pub(crate) done: CommandFile,
    pub(crate) undone: CommandFile,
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
    if version.is_some_and(|v| v != i64::from(FORMAT)) {
        return Err(format!("document format {} is not supported (this build reads {FORMAT})", version.unwrap_or_default()));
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
    Ok(Opened { app: manifest.app, source, done, undone, folder })
}
