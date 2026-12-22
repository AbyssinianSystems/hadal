// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image codec port (ADR-009, `docs/design-image-port.md`): flat image files to and from
//! host-owned tiles, with their depth and embedded colour data. One adapter
//! (`abyss-hadal-adapter-image`) serves every app and the shell's `file.open` fallback; the host
//! side that knows the suite's types is `abyss-hadal-port-image-host` (ADR-005).

mod client;
pub mod messages;

pub use client::{ImageClient, OpenImage};
pub use messages::*;

use port_harness::{Lane, PortDescriptor, Version, descriptor::Liveness};
use std::time::Duration;

/// Marker type for the image codec port.
pub struct ImagePort;

impl PortDescriptor for ImagePort {
    const NAME: &'static str = "image";
    const RESOURCE_PREFIX: &'static str = "hadal";
    const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
    const WIRE_CONSTS: &'static [u64] = &[TILE as u64, MAX_TILE_BYTES, MAX_PIXELS, MAX_PIXEL_BYTES, MAX_ICC_BYTES as u64];

    type Request = Request;
    type Reply = Reply;
    /// No port events.
    type Event = ();

    fn lane(req: &Request) -> Lane {
        match req {
            Request::BeginEncode { .. } | Request::WriteTile { .. } | Request::FinishEncode { .. } => Lane::Batch,
            Request::Debug(DebugOp::Sleep { .. }) => Lane::Background,
            _ => Lane::Interactive,
        }
    }

    /// The codecs report no progress, so whole-file work has a deadline sized for the largest
    /// image on a slow machine rather than a watchdog.
    fn liveness(req: &Request) -> Liveness {
        match req {
            Request::Open { .. } => Liveness::Deadline(Duration::from_secs(120)),
            Request::FinishEncode { .. } => Liveness::Deadline(Duration::from_secs(600)),
            Request::Debug(DebugOp::Sleep { .. }) => Liveness::Watchdog(Duration::from_secs(1)),
            Request::Debug(DebugOp::HangWorker { .. }) => Liveness::Deadline(Duration::from_millis(500)),
            Request::Debug(_) => Liveness::Deadline(Duration::from_secs(2)),
            _ => Liveness::Deadline(Duration::from_secs(10)),
        }
    }

    /// Nothing is resent after a restart: a file that crashed the decoder would crash it again,
    /// and the new adapter does not hold the image or encode the other requests name.
    fn idempotent(_req: &Request) -> bool {
        false
    }

    fn coalesce_key(_req: &Request) -> Option<u64> {
        None
    }
}

/// Tile grid for an image: `(columns, rows)`, edge tiles included.
pub fn tile_grid(width: u32, height: u32) -> (u32, u32) {
    (width.div_ceil(TILE), height.div_ceil(TILE))
}

/// Every tile position of an image, row by row.
pub fn tiles(width: u32, height: u32) -> impl Iterator<Item = (u32, u32)> {
    let (cols, rows) = tile_grid(width, height);
    (0..rows).flat_map(move |ty| (0..cols).map(move |tx| (tx, ty)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_counts_edge_tiles() {
        assert_eq!(tile_grid(1, 1), (1, 1));
        assert_eq!(tile_grid(TILE, TILE + 1), (1, 2));
        assert_eq!(tiles(300, 270).collect::<Vec<_>>(), [(0, 0), (1, 0), (0, 1), (1, 1)]);
    }

    #[test]
    fn the_largest_tile_fits_a_slot() {
        assert_eq!(Depth::F32.tile_bytes() as u64, MAX_TILE_BYTES);
    }
}
