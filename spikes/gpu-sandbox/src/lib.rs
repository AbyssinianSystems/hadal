// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Spike for issue #198: does the GPU work inside the adapter sandbox, how long does a 4K frame
//! take to come back, and can one kernel source serve CPU and GPU? Results: `docs/gpu-sandbox.md`.

use port_harness::descriptor::{Lane, Liveness, PortDescriptor, Version};
use port_harness::pool::Lease;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const WIDTH: u32 = 3840;
pub const HEIGHT: u32 = 2160;
pub const TILE: u32 = 256;
pub const TILES: u32 = WIDTH.div_ceil(TILE) * HEIGHT.div_ceil(TILE);
/// One RGBA tile with 16-bit floats.
pub const SLOT_BYTES: u64 = (TILE * TILE * 8) as u64;

pub const GPU_MANIFEST: &[u8] = include_bytes!("../probe-gpu.toml");
pub const NO_GPU_MANIFEST: &[u8] = include_bytes!("../probe-nogpu.toml");

pub struct Probe;

#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
pub enum Request {
    /// Every adapter wgpu finds.
    Devices,
    /// Draws five 4K layers on adapter `device` and puts the first `leases.len()` tiles in the pool.
    Frame { device: u32, float: bool, leases: Vec<Lease> },
    /// One blend mode and one blur: WGSL, CubeCL on the same device and plain Rust.
    Kernels { device: u32 },
    /// The same kernels through CubeCL's CPU runtime.
    CubeCpu,
    /// Tries what the sandbox must still refuse.
    Escape { file: String, port: u16 },
}

#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
pub enum Reply {
    Lines(Vec<String>),
    /// Milliseconds: drawing, copy and map, tiles into the pool.
    Frame {
        draw: f32,
        map: f32,
        pool: f32,
    },
}

impl PortDescriptor for Probe {
    const NAME: &'static str = "gpu-probe";
    const RESOURCE_PREFIX: &'static str = "hadal";
    const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
    const WIRE_CONSTS: &'static [u64] = &[SLOT_BYTES];
    type Request = Request;
    type Reply = Reply;
    type Event = ();

    fn lane(_: &Request) -> Lane {
        Lane::Interactive
    }
    fn liveness(_: &Request) -> Liveness {
        Liveness::Deadline(Duration::from_secs(300))
    }
    fn idempotent(_: &Request) -> bool {
        false
    }
    fn coalesce_key(_: &Request) -> Option<u64> {
        None
    }
}

pub mod cpu;
pub mod cube;
pub mod gpu;
