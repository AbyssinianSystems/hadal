// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Launches for the stub adapter.
//!
//! Out of process: the test builds `hadal-adapter-stub` itself with
//! `cargo build -p abyss-hadal-adapter-stub --bin hadal-adapter-stub --message-format=json` and
//! takes the path cargo reports. A dependency's binaries are not built for another package's
//! tests, `CARGO_BIN_EXE_*` only exists inside the adapter crate, and the test executable's
//! own location depends on cargo's build-dir layout, so asking cargo is the robust way. The
//! build is a no-op when the binary is fresh. `HADAL_ADAPTER_STUB_BIN` overrides it.
//!
//! The test manifests are written next to the binary (in cargo's target dir, so `cargo clean`
//! removes them): `stub.toml` with `args = ["--debug-ops"]`, and a second one that adds
//! `--fake-major 2`.

use abyss_hadal_adapter_stub::StubEngine;
use abyss_hadal_port_stub::Stub;
use port_harness::adapter::Handler;
use port_harness::conformance::{Launcher, Transport};
use port_harness::manifest::LoadedManifest;
use port_harness::supervisor::Launch;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const BIN: &str = "hadal-adapter-stub";
const DEBUG_MANIFEST: &[u8] = include_bytes!("../../abyss-hadal-adapter-stub/stub-debug.toml");
const FAKE_MAJOR_MANIFEST: &[u8] = include_bytes!("../../abyss-hadal-adapter-stub/stub-fake-major.toml");

/// The port major the wrong-major adapter reports.
pub const FAKE_MAJOR: u32 = 2;

/// Path of the freshly built adapter binary. Built once per test process.
pub fn adapter_binary() -> Result<PathBuf, String> {
    static BIN_PATH: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    BIN_PATH.get_or_init(locate_or_build).clone()
}

fn locate_or_build() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("HADAL_ADAPTER_STUB_BIN") {
        let p = PathBuf::from(p);
        return if p.is_file() { Ok(p) } else { Err(format!("HADAL_ADAPTER_STUB_BIN={} is not a file", p.display())) };
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = std::process::Command::new(cargo);
    cmd.current_dir(env!("CARGO_MANIFEST_DIR")).args([
        "build",
        "--quiet",
        "-p",
        "abyss-hadal-adapter-stub",
        "--bin",
        BIN,
        "--message-format=json",
    ]);
    if !cfg!(debug_assertions) {
        cmd.arg("--release");
    }
    let out = cmd.output().map_err(|e| format!("run cargo build for {BIN}: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo build for {BIN} failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    executable_from_json(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| format!("cargo did not report an executable for {BIN}"))
}

/// Finds `"executable":"..."` in the compiler-artifact line for [`BIN`].
fn executable_from_json(stdout: &str) -> Option<PathBuf> {
    stdout.lines().filter(|l| l.contains("\"reason\":\"compiler-artifact\"") && l.contains(&format!("\"name\":\"{BIN}\""))).find_map(|l| {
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

/// The bundled test manifest for `fake_major`, as bytes. Copied verbatim: the adapter reports
/// the hash of its own bundled copy, so any re-serialisation would (rightly) be rejected.
pub fn test_manifest(fake_major: Option<u32>) -> Result<&'static [u8], String> {
    match fake_major {
        None => Ok(DEBUG_MANIFEST),
        Some(FAKE_MAJOR) => Ok(FAKE_MAJOR_MANIFEST),
        Some(n) => Err(format!("no bundled manifest for fake major {n}")),
    }
}

/// Copies the bundled test manifest next to the binary (atomically, so parallel test processes
/// are safe) and loads it.
pub fn process_launch(fake_major: Option<u32>) -> Result<Launch<Stub>, String> {
    let bin = adapter_binary()?;
    let dir = bin.parent().ok_or("binary has no parent dir")?;
    let file = match fake_major {
        None => format!("{BIN}.conformance.toml"),
        Some(n) => format!("{BIN}.conformance-major-{n}.toml"),
    };
    let path = dir.join(file);
    write_atomic(&path, test_manifest(fake_major)?)?;
    let loaded = LoadedManifest::load(&path)?;
    if loaded.program_path() != bin {
        return Err(format!("manifest program {} is not the built binary {}", loaded.program_path().display(), bin.display()));
    }
    Ok(Launch::Process(Box::new(loaded)))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename to {}: {e}", path.display()))
}

/// The stub engine in this process, debug ops on.
pub fn in_process_launch(fake_major: Option<u32>) -> Launch<Stub> {
    Launch::InProcess(Arc::new(move || Box::new(StubEngine::new(true, fake_major)) as Box<dyn Handler<Stub>>))
}

/// Launch for either transport, debug ops on. A failure to build or write the out-of-process
/// launch panics; the runner reports it as that case's `Fail`.
pub fn launch(transport: Transport, fake_major: Option<u32>) -> Launch<Stub> {
    match transport {
        Transport::InProcess => in_process_launch(fake_major),
        Transport::Process => process_launch(fake_major).unwrap_or_else(|e| panic!("out-of-process launch: {e}")),
    }
}

/// The launcher to pass to `conformance::run`.
pub fn launcher() -> Launcher<Stub> {
    Arc::new(|t| launch(t, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use port_harness::manifest::Manifest;

    #[test]
    fn bundled_manifests_carry_the_test_args() {
        let m: Manifest = toml::from_str(std::str::from_utf8(test_manifest(None).unwrap()).unwrap()).unwrap();
        assert_eq!((m.port.as_str(), m.args.as_slice()), ("stub", ["--debug-ops".to_string()].as_slice()));
        let m: Manifest = toml::from_str(std::str::from_utf8(test_manifest(Some(FAKE_MAJOR)).unwrap()).unwrap()).unwrap();
        assert_eq!(m.args, ["--fake-major", "2"]);
        assert!(test_manifest(Some(7)).is_err());
    }

    /// Runs a nested `cargo build`; ignored by default to keep unit tests hermetic.
    #[test]
    #[ignore = "runs cargo build for the adapter binary"]
    fn adapter_binary_is_built_and_found() {
        let bin = adapter_binary().unwrap();
        assert!(bin.is_file(), "{}", bin.display());
        assert!(bin.file_stem().unwrap().to_string_lossy() == BIN);
    }

    #[test]
    fn executable_parsed_from_cargo_json() {
        let json = concat!(
            r#"{"reason":"compiler-artifact","target":{"name":"port_harness"},"executable":null}"#,
            "\n",
            r#"{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"hadal-adapter-stub"},"executable":"C:\\t\\debug\\hadal-adapter-stub.exe","fresh":true}"#,
            "\n",
            r#"{"reason":"build-finished","success":true}"#
        );
        assert_eq!(executable_from_json(json), Some(PathBuf::from(r"C:\t\debug\hadal-adapter-stub.exe")));
        assert_eq!(executable_from_json(r#"{"reason":"build-finished"}"#), None);
    }
}
