// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Launches of the fake adapter.

use abyss_hadal_port_raster::RasterPort;
use abyss_hadal_port_raster_conformance::fake::{FakeEngine, Fault, MANIFEST, MANIFEST_WRONG_MAJOR};
use port_harness::adapter::Handler;
use port_harness::conformance::Transport;
use port_harness::manifest::LoadedManifest;
use port_harness::supervisor::Launch;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[allow(dead_code, reason = "not every test file uses every launch")]
pub fn launch(transport: Transport, wrong_major: bool) -> Launch<RasterPort> {
    match transport {
        Transport::InProcess => in_process(None, wrong_major),
        Transport::Process => process(wrong_major),
    }
}

pub fn in_process(fault: Option<Fault>, wrong_major: bool) -> Launch<RasterPort> {
    Launch::InProcess(Arc::new(move || Box::new(FakeEngine::new(fault, wrong_major)) as Box<dyn Handler<RasterPort>>))
}

/// Cargo builds this package's binaries for its integration tests and says where. The manifest has
/// to stand next to the binary.
fn process(wrong_major: bool) -> Launch<RasterPort> {
    let (name, manifest) = if wrong_major { ("major-2", MANIFEST_WRONG_MAJOR) } else { ("debug", MANIFEST) };
    let path = Path::new(env!("CARGO_BIN_EXE_hadal-raster-fake")).with_file_name(format!("hadal-raster-fake.{name}.toml"));
    // Parts of the suite that start together may write the same file, and Windows can refuse to replace
    // or open a file while another process does so.
    let mut tries = 0;
    loop {
        let written = std::fs::read(&path).ok().as_deref() == Some(manifest) || atomic_file::write(&path, manifest).is_ok();
        match LoadedManifest::load(&path) {
            Ok(loaded) if written => return Launch::Process(Box::new(loaded)),
            other => assert!(tries < 40, "write and load {}: written {written}, {:?}", path.display(), other.err()),
        }
        tries += 1;
        std::thread::sleep(Duration::from_millis(50));
    }
}
