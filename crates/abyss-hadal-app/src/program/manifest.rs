// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The file that says what an app's program is and has: an [`m::AppFile`]. The program writes it from its own
//! code, so the two cannot differ for long, and Hadal checks it again when the program starts.

use crate::link::{Link, Manifest};
use crate::wire::{self, VERSION, Version, messages as m, settle};
use prost::Message;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

/// The extension of an app's manifest file.
pub const MANIFEST_EXT: &str = "hadal-app";

/// Where the manifest of `program` is.
pub fn manifest_path(program: &Path) -> PathBuf {
    program.with_extension(MANIFEST_EXT)
}

/// What the manifest file at `path` says: the app's name and version, and what it has. An error says why a
/// Hadal of version `hadal` cannot use it.
pub fn read_manifest(path: &Path, hadal: &str) -> Result<(String, String, Manifest), String> {
    let (hello, manifest) = read(path, hadal)?;
    Ok((hello.app, hello.version, wire::read_manifest(manifest)?))
}

pub(super) fn read(path: &Path, hadal: &str) -> Result<(m::Hello, m::Manifest), String> {
    let bad = |e: String| format!("cannot read its manifest {}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| bad(e.to_string()))?;
    let file = m::AppFile::decode(&bytes[..]).map_err(|e| bad(e.to_string()))?;
    let hello = file.hello.ok_or_else(|| bad("it does not say what it is for".into()))?;
    // Before anything else, which another version may say in another way.
    let its = Version { major: hello.major, minor: hello.minor };
    settle(VERSION, &format!("Hadal {hadal}"), its, &format!("{} {}", hello.app, hello.version))?;
    let manifest = file.manifest.ok_or_else(|| bad("it does not say what the app has".into()))?;
    Ok((hello, manifest))
}

/// Writes what an app is and has to `path`.
pub(super) fn write(path: &Path, link: &dyn Link, name: &str, version: &str) -> std::io::Result<()> {
    let hello = m::Hello { major: VERSION.major, minor: VERSION.minor, app: name.into(), version: version.into() };
    let file = m::AppFile { hello: Some(hello), manifest: Some(link.manifest().into()) };
    super::publish(path, &file.encode_to_vec())
}

/// The manifest file of `program`. If it is missing or older than the program, the program writes it first.
pub(super) fn fresh(program: &Path, within: Duration) -> Result<PathBuf, String> {
    let file = manifest_path(program);
    let changed = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let is_old = |f: SystemTime| changed(program).is_some_and(|p| p > f);
    if !changed(&file).is_none_or(is_old) {
        return Ok(file);
    }
    match have_written(program, &file, within) {
        Ok(()) => Ok(file),
        // In a folder that cannot be written to, or another Hadal was faster. It is checked again when the
        // program starts.
        Err(why) if file.is_file() => {
            tracing::info!("{} could not write its manifest again ({why}), so the one that is there is used", program.display());
            Ok(file)
        }
        Err(why) => Err(format!("{} cannot be used: it could not write its manifest: {why}", program.display())),
    }
}

fn have_written(program: &Path, file: &Path, within: Duration) -> Result<(), String> {
    let mut command = Command::new(program);
    command.arg("--manifest").arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let until = Instant::now() + within;
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(format!("it ended ({status})")),
            None if Instant::now() > until => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("it took longer than {} s", within.as_secs_f32()));
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}
