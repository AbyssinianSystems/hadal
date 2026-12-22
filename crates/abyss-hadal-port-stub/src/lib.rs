// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shell 0.1 stub port (`design-engine-ports.md` 3.13). It touches both planes: control
//! messages with desired-state sync, and tiles through the shared pool.

mod client;
pub mod messages;
mod shared;

pub use client::{RenderedTile, StubClient, StubDoc};
pub use messages::*;
pub use shared::{apply_delta, copy_tile, tile_grid, tiles_under};

use port_harness::{Lane, PortDescriptor, Version, descriptor::Liveness};
use std::time::Duration;

/// Marker type for the stub port.
pub struct Stub;

impl PortDescriptor for Stub {
    const NAME: &'static str = "stub";
    const RESOURCE_PREFIX: &'static str = "hadal";
    const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
    const WIRE_CONSTS: &'static [u64] = &[TILE as u64, u32::from_le_bytes(FILE_MAGIC) as u64];

    type Request = Request;
    type Reply = Reply;
    type Event = StubEvent;

    fn lane(req: &Request) -> Lane {
        match req {
            Request::Export { .. } => Lane::Batch,
            Request::Debug(DebugOp::Sleep { .. }) => Lane::Background,
            _ => Lane::Interactive,
        }
    }

    fn liveness(req: &Request) -> Liveness {
        match req {
            Request::Export { .. } | Request::Debug(DebugOp::Sleep { .. }) => Liveness::Watchdog(Duration::from_secs(1)),
            Request::Debug(DebugOp::HangWorker { .. } | DebugOp::HangProcess) => Liveness::Deadline(Duration::from_millis(500)),
            Request::Open { .. } | Request::SetState { .. } => Liveness::Deadline(Duration::from_secs(5)),
            _ => Liveness::Deadline(Duration::from_secs(2)),
        }
    }

    fn idempotent(req: &Request) -> bool {
        !matches!(req, Request::Debug(_) | Request::Export { .. })
    }

    fn coalesce_key(_req: &Request) -> Option<u64> {
        None
    }
}
