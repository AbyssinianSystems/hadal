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
    let written = || std::fs::read(&path).ok().as_deref() == Some(manifest);
    // Windows can refuse to replace a file that another part of the suite has just written and is reading.
    if !written()
        && let Err(e) = atomic_file::write(&path, manifest)
    {
        assert!(written(), "write the manifest next to the binary: {e}");
    }
    Launch::Process(Box::new(LoadedManifest::load(&path).expect("the manifest loads")))
}
