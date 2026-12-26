// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the engine can run on, and starting it there.

use crate::threads;
use port_harness::PortError;
use port_harness::device::{Device, DeviceChoice, DeviceKind};
use raster_engine::gpu::{Adapter, Gpu, Kind, adapters};
use std::sync::Arc;

/// Every processor of the machine as one: which of several a thread runs on is up to the system.
fn cpu() -> Device {
    let name = format!("CPU ({})", std::env::consts::ARCH);
    Device { id: Device::cpu_id(0), name, kind: DeviceKind::Cpu, driver: String::new(), threads: threads() }
}

/// The GPUs, the likely fastest first, then the CPU. `software`: with drivers that only act as a GPU.
/// Those are for tests: our own CPU code is faster.
pub fn all(software: bool) -> Vec<(Device, Option<Adapter>)> {
    let gpu = |a: Adapter| {
        let kind = match a.kind {
            Kind::Discrete => DeviceKind::DiscreteGpu,
            Kind::Integrated => DeviceKind::IntegratedGpu,
            Kind::Other | Kind::Software => DeviceKind::OtherGpu,
        };
        let id = Device::gpu_id(a.vendor, a.device, a.nth);
        (Device { id, name: a.name.clone(), kind, driver: a.driver.clone(), threads: 0 }, Some(a))
    };
    let gpus = adapters().into_iter().filter(|a| software || a.kind != Kind::Software);
    gpus.map(gpu).chain([(cpu(), None)]).collect()
}

/// Starts the chosen device. `None` for the CPU.
pub fn start(choice: &DeviceChoice, software: bool) -> Result<(Device, Option<Arc<Gpu>>), PortError> {
    if let DeviceChoice::Cpu { .. } = choice {
        // Without a look at the GPUs, whose drivers may be what is wrong.
        let cpu = cpu();
        choice.find(std::slice::from_ref(&cpu))?;
        return Ok((cpu, None));
    }
    let mut all = all(software);
    let devices: Vec<Device> = all.iter().map(|(d, _)| d.clone()).collect();
    if let Some(chosen) = choice.find(&devices)? {
        all.retain(|(d, _)| d == chosen);
    }
    let mut failed = vec![];
    for (device, adapter) in all {
        match adapter.as_ref().map(Gpu::open).transpose() {
            Ok(gpu) => {
                // For whoever asks why it is slow: which of the processors the work is on.
                eprintln!(
                    "raster engine on {} ({:?}){}",
                    device.name,
                    device.kind,
                    if device.driver.is_empty() { String::new() } else { format!(", {}", device.driver) }
                );
                return Ok((device, gpu));
            }
            Err(e) => failed.push(format!("{}: {e}", device.name)),
        }
        eprintln!("{} does not start", failed[failed.len() - 1]);
    }
    Err(PortError::EngineError(failed.join("; ")))
}
