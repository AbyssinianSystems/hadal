// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Apps that are programs of their own (ADR-062, `docs/design-app-interface.md`).
//!
//! An app's program is called `hadal-app-NAME` and calls [`main`]. Next to it is its manifest,
//! `hadal-app-NAME.hadal-app`, which the program writes itself. Hadal reads the manifests of a folder with
//! [`find`] and starts no program for that. The first thing that needs one starts it, and it ends with Hadal.
//! One that stops working or hangs is started again, and its documents are brought back to where they were.

mod adapter;
mod app;
mod host;
mod manifest;
mod memory;
mod state;

pub use adapter::adapter_manifest;
pub use app::main;
pub use host::AppProgram;
pub use manifest::{MANIFEST_EXT, manifest_path, read_manifest};

use crate::images::Images;
use crate::link::Link;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Writes a file that others may be reading, in one step. Every user can read it, as any file of a program.
fn publish(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let new = atomic_file::Pending::new(path)?;
    new.file().write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        new.file().set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    new.commit()
}

/// What the name of every app's program starts with.
pub const PREFIX: &str = "hadal-app-";

/// How long Hadal waits for an app's program.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// To start and to say what it is.
    pub start: Duration,
    /// To answer what needs no engine and no file. The window waits for this.
    pub answer: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { start: Duration::from_secs(10), answer: Duration::from_secs(5) }
    }
}

/// The app at `program`, by its manifest. The program is not started, unless the manifest is missing or older
/// than it: then the program writes it. `hadal` is Hadal's version, and `images` reads and writes image files for
/// the app. An error is for the user.
pub fn app(program: &Path, hadal: &str, limits: Limits, images: Option<Arc<dyn Images>>) -> Result<Arc<AppProgram>, String> {
    let file = manifest::fresh(program, limits.start)?;
    let bad = |why: String| format!("{} cannot be used: {why}", program.display());
    let (hello, manifest) = manifest::read(&file, hadal).map_err(bad)?;
    let app = AppProgram::new(program.into(), hello.app, manifest, hadal, limits, images).map_err(bad)?;
    Ok(Arc::new(app))
}

/// The apps of the programs in `folder`, by name, and what is wrong with those that cannot be used.
pub fn find(folder: &Path, hadal: &str, images: Option<&Arc<dyn Images>>) -> (Vec<Arc<dyn Link>>, Vec<String>) {
    let names = match std::fs::read_dir(folder) {
        Ok(entries) => entries.filter_map(|e| e.ok()?.file_name().into_string().ok()),
        Err(e) => return (vec![], vec![format!("cannot look for apps in {}: {e}", folder.display())]),
    };
    // What a compiler leaves next to a program has an extension.
    let is_app = |n: &String| {
        n.strip_prefix(PREFIX).and_then(|n| n.strip_suffix(std::env::consts::EXE_SUFFIX)).is_some_and(|n| !n.is_empty() && !n.contains('.'))
    };
    let mut names: Vec<String> = names.filter(is_app).collect();
    names.sort();
    let (mut apps, mut problems) = (vec![], vec![]);
    for name in names {
        match app(&folder.join(name), hadal, Limits::default(), images.cloned()) {
            Ok(app) => apps.push(app as Arc<dyn Link>),
            Err(why) => problems.push(why),
        }
    }
    (apps, problems)
}
