// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Out-of-process launches for conformance crates.
//!
//! The test builds the adapter itself with `cargo build -p PACKAGE --bin BIN
//! --message-format=json` and takes the path cargo reports. A dependency's binaries are not built
//! for another package's tests, `CARGO_BIN_EXE_*` only exists inside the adapter crate, and the
//! test executable's own location depends on cargo's build-dir layout, so asking cargo is the
//! robust way. The build is a no-op when the binary is fresh.

use crate::descriptor::PortDescriptor;
use crate::manifest::LoadedManifest;
use crate::supervisor::Launch;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// An adapter binary that the conformance tests build and run.
pub struct AdapterBinary {
    package: &'static str,
    bin: &'static str,
    /// Environment variable naming a prebuilt binary, which skips the build.
    env: &'static str,
    /// The conformance crate's folder: where cargo runs.
    dir: &'static str,
    path: OnceLock<Result<PathBuf, String>>,
}

impl AdapterBinary {
    pub const fn new(package: &'static str, bin: &'static str, env: &'static str, dir: &'static str) -> AdapterBinary {
        AdapterBinary { package, bin, env, dir, path: OnceLock::new() }
    }

    /// Path of the freshly built binary. Built once per test process.
    pub fn path(&self) -> Result<PathBuf, String> {
        self.path.get_or_init(|| self.locate_or_build()).clone()
    }

    fn locate_or_build(&self) -> Result<PathBuf, String> {
        let bin = self.bin;
        if let Some(p) = std::env::var_os(self.env) {
            let p = PathBuf::from(p);
            return if p.is_file() { Ok(p) } else { Err(format!("{}={} is not a file", self.env, p.display())) };
        }
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut cmd = std::process::Command::new(cargo);
        cmd.current_dir(self.dir).args(["build", "--quiet", "-p", self.package, "--bin", bin, "--message-format=json"]);
        if !cfg!(debug_assertions) {
            cmd.arg("--release");
        }
        let out = cmd.output().map_err(|e| format!("run cargo build for {bin}: {e}"))?;
        if !out.status.success() {
            return Err(format!("cargo build for {bin} failed:\n{}", String::from_utf8_lossy(&out.stderr)));
        }
        executable_from_json(&String::from_utf8_lossy(&out.stdout), bin)
            .ok_or_else(|| format!("cargo did not report an executable for {bin}"))
    }

    /// Writes `manifest` next to the binary as `BIN.SUFFIX.toml` (atomically, so parallel test
    /// processes are safe; in cargo's target dir, so `cargo clean` removes it) and loads it. The
    /// bytes are copied verbatim: the adapter reports the hash of its own bundled copy.
    pub fn launch<P: PortDescriptor>(&self, suffix: &str, manifest: &[u8]) -> Result<Launch<P>, String> {
        let bin = self.path()?;
        let path = bin.parent().ok_or("binary has no parent dir")?.join(format!("{}.{suffix}.toml", self.bin));
        write_if_changed(&path, manifest)?;
        let loaded = LoadedManifest::load(&path)?;
        if loaded.program_path() != bin {
            return Err(format!("manifest program {} is not the built binary {}", loaded.program_path().display(), bin.display()));
        }
        Ok(Launch::Process(Box::new(loaded)))
    }
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    atomic_file::write(path, bytes).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Finds `"executable":"..."` in the compiler-artifact line for `bin`.
fn executable_from_json(stdout: &str, bin: &str) -> Option<PathBuf> {
    stdout.lines().filter(|l| l.contains("\"reason\":\"compiler-artifact\"") && l.contains(&format!("\"name\":\"{bin}\""))).find_map(|l| {
        let start = l.find("\"executable\":\"")? + "\"executable\":\"".len();
        let mut path = String::new();
        let mut chars = l[start..].chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(PathBuf::from(path)),
                '\\' => path.push(chars.next()?),
                c => path.push(c),
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_parsed_from_cargo_json() {
        let json = concat!(
            r#"{"reason":"compiler-artifact","target":{"name":"port_harness"},"executable":null}"#,
            "\n",
            r#"{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"some-adapter"},"executable":"C:\\t\\debug\\some-adapter.exe","fresh":true}"#,
            "\n",
            r#"{"reason":"build-finished","success":true}"#
        );
        assert_eq!(executable_from_json(json, "some-adapter"), Some(PathBuf::from(r"C:\t\debug\some-adapter.exe")));
        assert_eq!(executable_from_json(r#"{"reason":"build-finished"}"#, "some-adapter"), None);
    }
}
