// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The adapter manifest (3.2, 3.8): a TOML file next to the adapter binary, read by the host
//! before spawn. Enforced in 0.1: granted paths only (passed per request), scrubbed
//! environment, per-adapter temp dir, memory and process limits. Declared and logged only:
//! network and folder access. Slice 2.

use crate::descriptor::Version;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The only manifest `format` this build reads.
const FORMAT: u32 = 1;

/// Parses "major.minor.patch".
pub(crate) fn parse_version(s: &str) -> Result<Version, String> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 3 {
        return Err(format!("{s:?} is not major.minor.patch"));
    }
    let n = |p: &str| p.parse::<u32>().map_err(|_| format!("{s:?} is not major.minor.patch"));
    Ok(Version { major: n(parts[0])?, minor: n(parts[1])?, patch: n(parts[2])? })
}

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
    /// The adapter computes on a GPU: the sandbox opens what a graphics driver needs.
    #[serde(default)]
    pub gpu: bool,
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
    /// Reads and checks the manifest. `hash` covers the exact file bytes, so the adapter's echo
    /// in `Hello` must come from the same file.
    pub fn load(path: &Path) -> Result<LoadedManifest, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("manifest {}: {e}", path.display()))?;
        let text = std::str::from_utf8(&bytes).map_err(|e| format!("manifest {}: not UTF-8: {e}", path.display()))?;
        let manifest: Manifest = toml::from_str(text).map_err(|e| format!("manifest {}: {e}", path.display()))?;
        if manifest.format != FORMAT {
            return Err(format!("manifest {}: format {} not supported (expected {FORMAT})", path.display(), manifest.format));
        }
        parse_version(&manifest.port_version).map_err(|e| format!("manifest {}: port_version: {e}", path.display()))?;
        let dir = match path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => PathBuf::from("."),
        };
        Ok(LoadedManifest { manifest, hash: crate::fnv1a64(&bytes), dir })
    }

    /// The binary next to the manifest. Manifests name it without an extension so one file
    /// serves every OS; the platform's suffix (`.exe` on Windows) is added here.
    pub fn program_path(&self) -> PathBuf {
        let p = self.dir.join(&self.manifest.program);
        if p.extension().is_none() && !std::env::consts::EXE_SUFFIX.is_empty() {
            return p.with_extension(std::env::consts::EXE_EXTENSION);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STUB: &str = include_str!("../tests/fixtures/adapter.toml");

    /// A manifest file in its own temp dir, removed on drop.
    struct File(PathBuf);

    impl std::ops::Deref for File {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn write(name: &str, text: &str) -> File {
        let dir = std::env::temp_dir().join(format!("hadal-manifest-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("adapter.toml");
        std::fs::write(&path, text).unwrap();
        File(path)
    }

    #[test]
    fn loads_stub_manifest_with_hash_and_dir() {
        let path = write("ok", STUB);
        let m = LoadedManifest::load(&path).unwrap();
        assert_eq!(m.manifest.id, "hadal.adapter.stub");
        assert_eq!(m.manifest.port, "stub");
        assert_eq!(m.manifest.limits, Limits { memory_mb: 512, processes: 1 });
        assert_eq!(m.manifest.declared, Declared { network: false, folders: vec![], gpu: false });
        assert_eq!(m.hash, crate::fnv1a64(STUB.as_bytes()));
        assert_eq!(m.dir, path.parent().unwrap());
        assert_eq!(m.program_path(), path.parent().unwrap().join(format!("hadal-adapter-stub{}", std::env::consts::EXE_SUFFIX)));
    }

    #[test]
    fn hash_changes_with_any_byte() {
        let a = LoadedManifest::load(&write("h1", STUB)).unwrap();
        let b = LoadedManifest::load(&write("h2", &format!("{STUB}\n# comment\n"))).unwrap();
        assert_eq!(a.manifest, b.manifest);
        assert_ne!(a.hash, b.hash);
    }

    #[test]
    fn rejects_bad_manifests() {
        let missing = std::env::temp_dir().join("hadal-manifest-test-does-not-exist.toml");
        assert!(LoadedManifest::load(&missing).unwrap_err().contains("hadal-manifest-test-does-not-exist"));
        let unknown = format!("{STUB}\nextra = 1\n");
        assert!(LoadedManifest::load(&write("unknown", &unknown)).is_err());
        let fmt = STUB.replace("format = 1", "format = 2");
        assert!(LoadedManifest::load(&write("fmt", &fmt)).unwrap_err().contains("format 2"));
        let ver = STUB.replace("port_version = \"1.0.0\"", "port_version = \"1.0\"");
        assert!(LoadedManifest::load(&write("ver", &ver)).unwrap_err().contains("port_version"));
    }

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("2.10.3").unwrap(), Version { major: 2, minor: 10, patch: 3 });
        assert!(parse_version("2.x.3").is_err());
    }
}
