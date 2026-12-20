// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Replace a file so readers see the old bytes or the new bytes, never a mix, a truncation or
//! an empty file, even after a crash or power loss (archive issue #84).
//!
//! [`write`]:
//! 1. creates a temp file in the target's folder with a random name, `O_EXCL` and mode 0600
//!    on Unix (`tempfile::NamedTempFile`), so a symlink planted at a guessable name cannot
//!    redirect the write;
//! 2. writes the bytes and `fsync`s the file;
//! 3. renames it over the target (`rename(2)`; `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`
//!    on Windows), which replaces a symlink at the target instead of following it;
//! 4. on Unix, `fsync`s the folder so the rename itself survives a power loss.
//!
//! On any error the temp file is removed. The target's permissions are not copied: a new file
//! gets 0600 on Unix. Every caller writes user-private data (state, layout, recipes, exports).
//!
//! Standalone: no suite imports.

use std::io::{self, Write};
use std::path::Path;

/// Writes `bytes` to `path` atomically and durably. See the crate docs.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_with(path, |f| f.write_all(bytes))
}

/// Like [`write`], with the content written by `fill` into a buffered writer. Use it for
/// encoders that stream (PNG, large exports) instead of building the whole file in memory.
pub fn write_with(path: &Path, fill: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
    let (dir, prefix) = temp_place(path)?;
    let tmp = tempfile::Builder::new().prefix(&prefix).suffix(".tmp").tempfile_in(dir)?;
    {
        let mut w = io::BufWriter::new(tmp.as_file());
        fill(&mut w)?;
        w.flush()?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    sync_dir(dir)
}

/// A replacement in progress whose bytes come from somewhere else, such as a sandboxed process
/// writing through a handle (archive issue #71): [`Pending::file`] is the temp file, [`Pending::commit`]
/// syncs it and renames it over the target. Dropping it uncommitted removes the temp file.
pub struct Pending {
    tmp: tempfile::NamedTempFile,
    path: std::path::PathBuf,
}

impl Pending {
    /// Creates the temp file next to `path` (same rules as [`write`]).
    pub fn new(path: &Path) -> io::Result<Pending> {
        let (dir, prefix) = temp_place(path)?;
        let tmp = tempfile::Builder::new().prefix(&prefix).suffix(".tmp").tempfile_in(dir)?;
        Ok(Pending { tmp, path: path.to_path_buf() })
    }

    /// The temp file, open for reading and writing.
    pub fn file(&self) -> &std::fs::File {
        self.tmp.as_file()
    }

    /// Syncs the temp file, renames it over the target and syncs the folder.
    pub fn commit(self) -> io::Result<()> {
        self.tmp.as_file().sync_all()?;
        let dir = temp_place(&self.path)?.0.to_path_buf();
        self.tmp.persist(&self.path).map_err(|e| e.error)?;
        sync_dir(&dir)
    }
}

/// The folder for the temp file and its name prefix: `.<name>.`, so a leftover (only possible
/// if the process is killed between create and rename) says what it was for.
fn temp_place(path: &Path) -> io::Result<(&Path, std::ffi::OsString)> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let name =
        path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{}: not a file path", path.display())))?;
    let mut prefix = std::ffi::OsString::from(".");
    prefix.push(name);
    prefix.push(".");
    Ok((dir, prefix))
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

/// Windows has no directory fsync through std; `MoveFileExW` metadata is journaled by NTFS.
#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn leftovers(d: &Path) -> Vec<String> {
        std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn creates_and_replaces() {
        let d = dir();
        let p = d.path().join("state.toml");
        write(&p, b"one").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"one");
        write(&p, b"two, longer").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two, longer");
        assert!(leftovers(d.path()).is_empty());
    }

    #[test]
    fn failed_fill_keeps_old_file_and_leaves_no_temp() {
        let d = dir();
        let p = d.path().join("recipe.hcl");
        write(&p, b"old").unwrap();
        let r = write_with(&p, |w| {
            w.write_all(b"half")?;
            Err(io::Error::other("encoder failed"))
        });
        assert!(r.is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"old");
        assert!(leftovers(d.path()).is_empty());
    }

    #[test]
    fn pending_commits_or_cleans_up() {
        let d = dir();
        let p = d.path().join("out.hstb");
        write(&p, b"old").unwrap();
        let pending = Pending::new(&p).unwrap();
        Write::write_all(&mut pending.file(), b"from a handle").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"old", "target untouched before commit");
        pending.commit().unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"from a handle");
        let abandoned = Pending::new(&p).unwrap();
        Write::write_all(&mut abandoned.file(), b"half").unwrap();
        drop(abandoned);
        assert_eq!(std::fs::read(&p).unwrap(), b"from a handle");
        assert!(leftovers(d.path()).is_empty());
    }

    #[test]
    fn missing_folder_is_an_error() {
        let d = dir();
        assert!(write(&d.path().join("nope/x"), b"x").is_err());
    }

    /// The old fixed-name pattern (`<path>.tmp`, `<path>.partial`) followed a planted symlink.
    /// The random temp name does not, and the rename replaces a symlink at the target itself.
    #[cfg(unix)]
    #[test]
    fn planted_symlinks_are_not_followed() {
        let d = dir();
        let victim = d.path().join("victim");
        std::fs::write(&victim, b"precious").unwrap();
        let p = d.path().join("state.toml");
        for planted in ["state.tmp", "state.toml.partial", "state.toml.tmp"] {
            std::os::unix::fs::symlink(&victim, d.path().join(planted)).unwrap();
        }
        std::os::unix::fs::symlink(&victim, &p).unwrap();
        write(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
        assert!(!std::fs::symlink_metadata(&p).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
    }

    #[cfg(unix)]
    #[test]
    fn new_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir();
        let p = d.path().join("layout.toml");
        write(&p, b"x").unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
