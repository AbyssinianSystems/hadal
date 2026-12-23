// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The adapter passes the raster port's suite, out of process and in process.

use abyss_hadal_adapter_raster::{MANIFEST_DEBUG, MANIFEST_FAKE_MAJOR, RasterEngine};
use abyss_hadal_port_raster::RasterPort;
use abyss_hadal_port_raster_conformance::all_cases;
use port_harness::adapter::Handler;
use port_harness::conformance::{Transport, run};
use port_harness::manifest::LoadedManifest;
use port_harness::supervisor::Launch;
use std::path::Path;
use std::sync::Arc;

fn launch(transport: Transport, wrong_major: bool) -> Launch<RasterPort> {
    match transport {
        Transport::InProcess => {
            let major = wrong_major.then_some(2);
            Launch::InProcess(Arc::new(move || Box::new(RasterEngine::new(true, major)) as Box<dyn Handler<RasterPort>>))
        }
        Transport::Process => process(wrong_major),
    }
}

/// Cargo builds this package's binary for its integration tests and says where. The manifest has to
/// stand next to it.
fn process(wrong_major: bool) -> Launch<RasterPort> {
    let (name, manifest) = if wrong_major { ("major-2", MANIFEST_FAKE_MAJOR) } else { ("debug", MANIFEST_DEBUG) };
    let path = Path::new(env!("CARGO_BIN_EXE_hadal-adapter-raster")).with_file_name(format!("hadal-adapter-raster.{name}.toml"));
    if std::fs::read(&path).ok().as_deref() != Some(manifest) {
        atomic_file::write(&path, manifest).expect("write the manifest next to the binary");
    }
    Launch::Process(Box::new(LoadedManifest::load(&path).expect("the manifest loads")))
}

async fn conforms(transport: Transport) {
    let cases = all_cases(Arc::new(|t| launch(t, true)));
    let report = run(&cases, &(Arc::new(|t| launch(t, false)) as _), &[transport]).await;
    println!("{}", report.to_text());
    assert!(report.passed(), "conformance failed:\n{}", report.to_text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conforms_out_of_process() {
    conforms(Transport::Process).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conforms_in_process() {
    conforms(Transport::InProcess).await;
}
