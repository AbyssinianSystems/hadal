// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The folders a `hadal --steps` run works in (ADR-037): a project folder whose path can appear in
//! a screenshot, and config, state and cache folders that start empty.

use abyss_hadal_log::Paths;
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Emptied and made when a run starts, removed when it ends.
pub struct Stage {
    pub project: PathBuf,
    own: PathBuf,
    /// The paths are the same for every run, so screenshots of them are too. Runs take turns.
    _turn: File,
}

impl Stage {
    /// Waits for its turn, then makes the folders and copies `files` into the project.
    pub fn set(files: &[PathBuf]) -> Result<Stage, String> {
        // `/tmp`, not `$TMPDIR`: macOS puts a random per-user path there. Windows has no such folder,
        // so its screenshots name the user.
        let base = if cfg!(unix) { PathBuf::from("/tmp") } else { std::env::temp_dir() };
        Stage::set_in(&base, files)
    }

    fn set_in(base: &Path, files: &[PathBuf]) -> Result<Stage, String> {
        let lock = base.join("hadal-guide.lock");
        let locked = |e| format!("cannot lock {}: {e}", lock.display());
        let turn = File::options().create(true).truncate(false).write(true).open(&lock).map_err(locked)?;
        match turn.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                eprintln!("waiting for another `hadal --steps` to finish");
                turn.lock().map_err(locked)?;
            }
            Err(TryLockError::Error(e)) => return Err(locked(e)),
        }
        let stage = Stage { project: base.join("hadal-guide"), own: base.join("hadal-guide.state"), _turn: turn };
        for dir in [&stage.project, &stage.own] {
            clear(dir)?;
            // Not `create_dir_all`: a link someone else put here since is refused.
            std::fs::create_dir(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        for f in files {
            let to = stage.project.join(f.file_name().unwrap_or_default());
            std::fs::copy(f, &to).map_err(|e| format!("cannot copy {} into the project folder: {e}", f.display()))?;
        }
        Ok(stage)
    }

    pub fn paths(&self) -> Paths {
        let own = |name| Some(self.own.join(name));
        Paths { config: own("config"), state: own("state"), cache: own("cache") }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        // A panic has just written its crash report in there. The next run clears it.
        if !std::thread::panicking() {
            let _ = clear(&self.project).and_then(|()| clear(&self.own));
        }
    }
}

fn clear(dir: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("cannot empty {}: {e}", dir.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_starts_clean_and_leaves_nothing() {
        let base = std::env::temp_dir().join(format!("hadal-stage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("hadal-guide")).unwrap();
        std::fs::write(base.join("hadal-guide").join("old.txt"), "left by a crash").unwrap();
        std::fs::write(base.join("in.hstb"), "pixels").unwrap();

        let s = Stage::set_in(&base, &[base.join("in.hstb")]).unwrap();
        assert_eq!(std::fs::read(s.project.join("in.hstb")).unwrap(), b"pixels");
        assert!(!s.project.join("old.txt").exists());
        assert!(s.paths().state.unwrap().starts_with(base.join("hadal-guide.state")));
        drop(s);
        assert!(!base.join("hadal-guide").exists() && !base.join("hadal-guide.state").exists());

        let e = Stage::set_in(&base, &[base.join("gone.png")]).err().unwrap();
        assert!(e.contains("gone.png"), "{e}");
        assert!(!base.join("hadal-guide").exists(), "a refused run cleans up too");
        let _ = std::fs::remove_dir_all(&base);
    }
}
