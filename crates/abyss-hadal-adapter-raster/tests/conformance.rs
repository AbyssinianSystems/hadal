// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The adapter passes the raster port's suite, out of process and in process.
//!
//! The suite runs on the devices the adapter lists, so it cannot tell when the sandbox hides one.
//! `the_sandbox_hides_no_gpu` compares that list with the one from this process, which has no sandbox.
//! With `HADAL_REQUIRE_GPU=1` (CI sets it) it fails if a GPU is missing or there is none.

use abyss_hadal_adapter_raster::{MANIFEST_DEBUG, MANIFEST_FAKE_MAJOR, RasterEngine};
use abyss_hadal_port_raster::{RasterClient, RasterPort};
use abyss_hadal_port_raster_conformance::{all_cases, part, suite_in_parts};
use port_harness::adapter::Handler;
use port_harness::conformance::{SHUTDOWN_GRACE, Transport, run};
use port_harness::device::{Device, DeviceKind};
use port_harness::manifest::LoadedManifest;
use port_harness::supervisor::Launch;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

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

async fn conforms(transport: Transport, n: usize) {
    let cases = part(all_cases(Arc::new(|t| launch(t, true))), n);
    let report = run(&cases, &(Arc::new(|t| launch(t, false)) as _), &[transport]).await;
    println!("{}", report.to_text());
    assert!(report.passed(), "conformance failed:\n{}", report.to_text());
}

async fn gpus(transport: Transport) -> Vec<Device> {
    let rc = RasterClient::start(launch(transport, false)).await.expect("the adapter starts");
    let devices = rc.devices().await;
    rc.client.shutdown(SHUTDOWN_GRACE).await;
    devices.expect("the adapter lists its devices").into_iter().filter(|d| d.kind.is_gpu()).collect()
}

/// What is wrong with the GPUs the sandboxed adapter lists, given those listed without a sandbox.
fn gpu_problem(sandboxed: &[Device], open: &[Device]) -> Option<String> {
    let hidden: Vec<_> = open.iter().filter(|d| !sandboxed.iter().any(|s| s.id == d.id)).collect();
    if !hidden.is_empty() {
        return Some(format!("the sandbox hides {hidden:?}; the adapter lists {sandboxed:?}"));
    }
    sandboxed.is_empty().then(|| "no GPU".into())
}

#[test]
fn a_hidden_or_missing_gpu_is_a_problem() {
    let gpu = |nth| Device {
        id: Device::gpu_id(0x10de, 0x2191, nth),
        name: "card".into(),
        kind: DeviceKind::DiscreteGpu,
        driver: String::new(),
        threads: 0,
    };
    assert!(gpu_problem(&[gpu(0)], &[gpu(0)]).is_none());
    // A software device that is still there does not make up for a hidden card.
    assert!(gpu_problem(&[gpu(1)], &[gpu(0), gpu(1)]).is_some_and(|p| p.contains("hides")));
    assert!(gpu_problem(&[], &[]).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sandbox_hides_no_gpu() {
    let sandboxed = gpus(Transport::Process).await;
    println!("GPUs the sandboxed adapter lists: {sandboxed:?}");
    if let Some(problem) = gpu_problem(&sandboxed, &gpus(Transport::InProcess).await) {
        println!("{problem}");
        assert!(std::env::var("HADAL_REQUIRE_GPU").as_deref() != Ok("1"), "{problem}");
    }
}

suite_in_parts!(conforms_out_of_process, super::conforms, port_harness::conformance::Transport::Process);
suite_in_parts!(conforms_in_process, super::conforms, port_harness::conformance::Transport::InProcess);
