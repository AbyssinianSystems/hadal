// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Launches for the stub adapter.
//!
//! Out of process: `port_harness::conformance::AdapterBinary` builds `hadal-adapter-stub`;
//! `HADAL_ADAPTER_STUB_BIN` names a prebuilt one instead. The test manifests, written next to the
//! binary, are `stub.toml` with `args = ["--debug-ops", "--pretend-gpu"]`, and a second one that adds
//! `--fake-major 2`.

use abyss_hadal_adapter_stub::StubEngine;
use abyss_hadal_port_stub::Stub;
use port_harness::adapter::Handler;
use port_harness::conformance::{AdapterBinary, Launcher, Transport};
use port_harness::supervisor::Launch;
use std::path::PathBuf;
use std::sync::Arc;

static BINARY: AdapterBinary =
    AdapterBinary::new("abyss-hadal-adapter-stub", "hadal-adapter-stub", "HADAL_ADAPTER_STUB_BIN", env!("CARGO_MANIFEST_DIR"));
const DEBUG_MANIFEST: &[u8] = include_bytes!("../../abyss-hadal-adapter-stub/stub-debug.toml");
const FAKE_MAJOR_MANIFEST: &[u8] = include_bytes!("../../abyss-hadal-adapter-stub/stub-fake-major.toml");

/// The port major the wrong-major adapter reports.
pub const FAKE_MAJOR: u32 = 2;

/// Path of the freshly built adapter binary. Built once per test process.
pub fn adapter_binary() -> Result<PathBuf, String> {
    BINARY.path()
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

/// Runs the built binary with the bundled test manifest.
pub fn process_launch(fake_major: Option<u32>) -> Result<Launch<Stub>, String> {
    let suffix = match fake_major {
        None => "conformance".to_string(),
        Some(n) => format!("conformance-major-{n}"),
    };
    BINARY.launch(&suffix, test_manifest(fake_major)?)
}

/// The stub engine in this process, debug ops and pretend GPU on.
pub fn in_process_launch(fake_major: Option<u32>) -> Launch<Stub> {
    Launch::InProcess(Arc::new(move || Box::new(StubEngine::new(true, fake_major).with_pretend_gpu()) as Box<dyn Handler<Stub>>))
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
        assert_eq!((m.port, m.args), ("stub".to_string(), vec!["--debug-ops".to_string(), "--pretend-gpu".to_string()]));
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
        assert!(bin.file_stem().unwrap().to_string_lossy() == "hadal-adapter-stub");
    }
}
