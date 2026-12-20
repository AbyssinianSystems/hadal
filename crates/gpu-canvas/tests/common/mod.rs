// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The GPU the integration tests run on, and a visible record of it (#56).
//!
//! With no adapter a test skips and passes, unless `HADAL_REQUIRE_GPU=1` (CI sets it on every
//! OS). Either way the outcome goes to stderr and, under GitHub Actions, to the job summary
//! (`$GITHUB_STEP_SUMMARY`), so a green run shows whether each GPU test ran and on what.

use std::io::Write as _;

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// Adapter name, backend and device type, e.g. `llvmpipe (Vulkan, Cpu)`.
    #[allow(dead_code)] // Each test binary compiles this module; `dirty` never reads the name.
    pub name: String,
}

/// The default adapter, or `None` (after recording the skip) when there is none. `test` names
/// the test in the record.
pub fn gpu(test: &str) -> Option<Gpu> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) {
        Ok(a) => a,
        Err(e) => {
            record(&format!("SKIPPED `{test}`: no GPU adapter ({e}); unverified on this machine"));
            assert!(std::env::var("HADAL_REQUIRE_GPU").as_deref() != Ok("1"), "no GPU adapter: {e}");
            return None;
        }
    };
    let info = adapter.get_info();
    let name = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    record(&format!("ran `{test}` on {name}"));
    Some(Gpu { device, queue, name })
}

/// Writes `line` to stderr and appends it to the GitHub Actions job summary when there is one.
/// A failed summary write is not a test failure.
fn record(line: &str) {
    eprintln!("{line}");
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY")
        && let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(path)
    {
        let _ = writeln!(f, "- GPU: {line}");
    }
}
