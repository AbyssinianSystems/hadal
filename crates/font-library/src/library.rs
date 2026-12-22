// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The user's library: a plain folder of font files. The folder is the whole record, so files
//! put there by hand count too.

use crate::{Origin, face, is_font_file};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("{0}: not a font file (.ttf, .otf, .ttc or .otc)")]
    NotAFont(PathBuf),
    #[error("a different `{0}` is already in the font library; remove it first")]
    NameTaken(String),
    #[error("`{0}` is not a font file name in the font library")]
    BadName(String),
    #[error("no `{0}` in the font library")]
    NotThere(String),
    #[error("{0}: {1}")]
    Io(PathBuf, io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    /// The file's name in the library; what [`Library::remove`] takes.
    pub file: String,
    /// Each face, for example `Inter 600`.
    pub faces: Vec<String>,
    /// The same file was there before, so nothing was copied.
    pub already_there: bool,
}

#[derive(Debug, Clone)]
pub struct Library {
    dir: PathBuf,
}

impl Library {
    /// The library kept in `dir`. The folder is created by the first import.
    pub fn at(dir: impl Into<PathBuf>) -> Library {
        Library { dir: dir.into() }
    }

    /// Copies a font file in under its own name. The original is not touched.
    pub fn import(&self, path: &Path) -> Result<Imported, LibraryError> {
        let not_a_font = || LibraryError::NotAFont(path.to_path_buf());
        let file = path.file_name().and_then(|n| n.to_str()).filter(|_| is_font_file(path)).ok_or_else(not_a_font)?.to_string();
        // Checked and written from the same bytes, so what lands is what was checked.
        let bytes = Arc::new(std::fs::read(path).map_err(|e| LibraryError::Io(path.to_path_buf(), e))?);
        let mut db = fontdb::Database::new();
        db.load_font_source(fontdb::Source::Binary(bytes.clone()));
        let faces: Vec<String> = db.faces().filter_map(|f| face(f, path, Origin::Library)).map(|f| f.to_string()).collect();
        if faces.is_empty() {
            return Err(not_a_font());
        }
        let target = self.dir.join(&file);
        match std::fs::read(&target) {
            Ok(old) if old == *bytes => return Ok(Imported { file, faces, already_there: true }),
            Ok(_) => return Err(LibraryError::NameTaken(file)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(LibraryError::Io(target, e)),
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| LibraryError::Io(self.dir.clone(), e))?;
        atomic_file::write(&target, &bytes).map_err(|e| LibraryError::Io(target, e))?;
        Ok(Imported { file, faces, already_there: false })
    }

    /// Deletes a font file from the library folder. `file` is a bare name: a path is refused, so
    /// this never reaches outside the folder.
    pub fn remove(&self, file: &str) -> Result<(), LibraryError> {
        let name = Path::new(file);
        let bare = matches!(name.components().collect::<Vec<_>>()[..], [Component::Normal(n)] if n == name.as_os_str());
        if !bare || !is_font_file(name) {
            return Err(LibraryError::BadName(file.to_string()));
        }
        let target = self.dir.join(name);
        std::fs::remove_file(&target).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => LibraryError::NotThere(file.to_string()),
            _ => LibraryError::Io(target, e),
        })
    }
}
