// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The adapter manifest (3.2, 3.8): a TOML file next to the adapter binary, read by the host
//! before spawn. Enforced in 0.1: granted paths only (passed per request), scrubbed
//! environment, per-adapter temp dir, memory and process limits. Declared and logged only:
//! network and folder access. Slice 2.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub id: String,
    pub adapter: String,
    pub port: String,
    /// "major.minor.patch".
    pub port_version: String,
    pub engine: String,
    pub engine_licence: String,
    /// Binary file name, next to the manifest.
    pub program: String,
    /// Extra arguments after the harness's own (e.g. a test manifest's `--debug-ops`).
    #[serde(default)]
    pub args: Vec<String>,
    pub limits: Limits,
    pub declared: Declared,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub memory_mb: u64,
    pub processes: u32,
}

/// Declared, logged on use, not blocked in 0.1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declared {
    pub network: bool,
    pub folders: Vec<String>,
}

/// A parsed manifest plus what the handshake must echo.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedManifest {
    pub manifest: Manifest,
    /// `fnv1a64` of the file bytes.
    pub hash: u64,
    pub dir: PathBuf,
}

impl LoadedManifest {
    pub fn load(path: &Path) -> Result<LoadedManifest, String> {
        let _ = path;
        todo!("slice 2: supervisor")
    }

    pub fn program_path(&self) -> PathBuf {
        self.dir.join(&self.manifest.program)
    }
}
