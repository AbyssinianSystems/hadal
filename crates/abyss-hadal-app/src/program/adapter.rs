// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where adapters are, for Hadal and for each app's program.

use std::path::PathBuf;

/// Puts an adapter's manifest (`bytes`, as in its source) next to the adapters and returns its path. They are
/// in `HADAL_ADAPTER_DIR`, else next to this program. An adapter reports this file's hash, so it must be the
/// same byte for byte.
pub fn adapter_manifest(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = match std::env::var_os("HADAL_ADAPTER_DIR") {
        Some(d) => PathBuf::from(d),
        None => std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(PathBuf::from))
            .ok_or("cannot find this program's folder; set HADAL_ADAPTER_DIR")?,
    };
    let manifest = dir.join(name);
    let is_there = || std::fs::read(&manifest).ok().as_deref() == Some(bytes);
    // In one step: another process may be reading it, or writing the same. If that one won, all is well.
    if !is_there()
        && let Err(e) = super::publish(&manifest, bytes)
        && !is_there()
    {
        let why = format!("cannot write the adapter manifest {}: {e}", manifest.display());
        tracing::warn!("{why}; files that need this adapter will not open");
        return Err(why);
    }
    Ok(manifest)
}
