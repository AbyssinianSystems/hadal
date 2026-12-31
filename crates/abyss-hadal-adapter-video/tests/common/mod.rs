// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Launches of the adapter.

use abyss_hadal_adapter_video::{MANIFEST_DEBUG, MANIFEST_FAKE_MAJOR, VideoEngine};
use abyss_hadal_port_video::VideoPort;
use port_harness::adapter::Handler;
use port_harness::conformance::Transport;
use port_harness::manifest::LoadedManifest;
use port_harness::supervisor::Launch;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub fn launch(transport: Transport, wrong_major: bool) -> Launch<VideoPort> {
    match transport {
        Transport::InProcess => {
            let major = wrong_major.then_some(2);
            Launch::InProcess(Arc::new(move || Box::new(VideoEngine::new(true, major)) as Box<dyn Handler<VideoPort>>))
        }
        Transport::Process => process(wrong_major),
    }
}

/// Cargo builds this package's binary for its integration tests and says where. The manifest has to
/// stand next to it.
fn process(wrong_major: bool) -> Launch<VideoPort> {
    let (name, manifest) = if wrong_major { ("major-2", MANIFEST_FAKE_MAJOR) } else { ("debug", MANIFEST_DEBUG) };
    let path = Path::new(env!("CARGO_BIN_EXE_hadal-adapter-video")).with_file_name(format!("hadal-adapter-video.{name}.toml"));
    // Tests that start together may write the same file, and Windows can refuse to replace or open a file
    // while another process does so.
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
