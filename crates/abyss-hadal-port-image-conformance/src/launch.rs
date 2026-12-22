// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Launches for the image adapter, with debug ops on. `HADAL_ADAPTER_IMAGE_BIN` names a prebuilt
//! binary; otherwise the test builds it.

use abyss_hadal_adapter_image::ImageEngine;
use abyss_hadal_port_image::ImagePort;
use port_harness::adapter::Handler;
use port_harness::conformance::{AdapterBinary, Launcher, Transport};
use port_harness::supervisor::Launch;
use std::sync::Arc;

static BINARY: AdapterBinary =
    AdapterBinary::new("abyss-hadal-adapter-image", "hadal-adapter-image", "HADAL_ADAPTER_IMAGE_BIN", env!("CARGO_MANIFEST_DIR"));

/// The real adapter process. With `wrong_major` it reports port major 2.
pub fn process_launch(wrong_major: bool) -> Result<Launch<ImagePort>, String> {
    let (suffix, manifest): (_, &[u8]) = if wrong_major {
        ("conformance-major-2", include_bytes!("../../abyss-hadal-adapter-image/image-fake-major.toml"))
    } else {
        ("conformance", include_bytes!("../../abyss-hadal-adapter-image/image-debug.toml"))
    };
    BINARY.launch(suffix, manifest)
}

/// The engine in this process.
pub fn in_process_launch(wrong_major: bool) -> Launch<ImagePort> {
    Launch::InProcess(Arc::new(move || Box::new(ImageEngine::new(true, wrong_major.then_some(2))) as Box<dyn Handler<ImagePort>>))
}

/// Launch for either transport. A failure to build or write the out-of-process launch panics;
/// the runner reports it as that case's `Fail`.
pub fn launch(transport: Transport, wrong_major: bool) -> Launch<ImagePort> {
    match transport {
        Transport::InProcess => in_process_launch(wrong_major),
        Transport::Process => process_launch(wrong_major).unwrap_or_else(|e| panic!("out-of-process launch: {e}")),
    }
}

/// The launcher to pass to `conformance::run`.
pub fn launcher() -> Launcher<ImagePort> {
    Arc::new(|t| launch(t, false))
}
