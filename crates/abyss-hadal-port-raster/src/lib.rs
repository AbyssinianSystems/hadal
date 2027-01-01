// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The raster port (`docs/design-raster-port.md`): layered documents composited into tiles. It
//! speaks in layers, masks and blend modes, never in an engine's own terms. The suite an adapter
//! must pass is `abyss-hadal-port-raster-conformance`.

mod client;
pub mod graph;
pub mod messages;
pub mod outline;
pub mod selection;
mod shared;

pub use client::{BrushImage, LayerTiles, RasterClient, RasterDoc, RenderedTile, TileEdit};
pub use graph::*;
pub use messages::*;
pub use outline::outline;
pub use selection::*;
pub use shared::{check_canvas_tile, check_fill, check_stroke, check_tile_position, level_size, tile_grid, tile_rect, tiles_under};

use port_harness::{Lane, PortDescriptor, Version, descriptor::Liveness};
use std::time::Duration;

/// Marker type for the raster port.
pub struct RasterPort;

impl PortDescriptor for RasterPort {
    const NAME: &'static str = "raster";
    const RESOURCE_PREFIX: &'static str = "hadal";
    const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
    const WIRE_CONSTS: &'static [u64] = &[
        TILE as u64,
        MAX_TILE_BYTES,
        MAX_PIXELS,
        MAX_ICC_BYTES as u64,
        MAX_LEVEL as u64,
        MAX_LAYERS as u64,
        MAX_NESTING as u64,
        MAX_OFFSET as u64,
        MAX_BLUR_RADIUS as u64,
        MAX_MASK_STEPS as u64,
        MAX_BLEND_RANGES as u64,
        MAX_SPREADING as u64,
        TIP.to_bits() as u64,
        MAX_CORNERS as u64,
        MAX_SELECT_RADIUS as u64,
        brush_model::MAX_CURVE_POINTS as u64,
        brush_model::MAX_DRIVES as u64,
        brush_model::MAX_IMAGE_EDGE as u64,
        brush_model::MAX_SECTORS as u64,
        brush_model::MAX_POSITION.to_bits() as u64,
    ];

    type Request = Request;
    type Reply = Reply;
    /// No port events.
    type Event = ();

    fn lane(req: &Request) -> Lane {
        match req {
            Request::Debug(DebugOp::Sleep { .. }) => Lane::Background,
            _ => Lane::Interactive,
        }
    }

    fn liveness(req: &Request) -> Liveness {
        match req {
            // A GPU's start-up check and first shaders.
            Request::Device(_) => Liveness::Deadline(Duration::from_secs(60)),
            // The first tile after an edit may pay for a whole-image operation.
            Request::RenderTile { .. } => Liveness::Deadline(Duration::from_secs(30)),
            // Every pixel of the largest canvas, which at the largest radius takes minutes on one thread. The
            // adapter reports as it goes on.
            Request::Select { .. } | Request::Fill { .. } => Liveness::Watchdog(Duration::from_secs(30)),
            // Hundreds of large dabs, and at the end of a stroke that tapers all of them again.
            Request::StrokeAdd { .. } | Request::StrokeEnd { .. } => Liveness::Deadline(Duration::from_secs(120)),
            Request::Debug(DebugOp::Sleep { .. }) => Liveness::Watchdog(Duration::from_secs(1)),
            Request::Debug(DebugOp::HangWorker { .. }) => Liveness::Deadline(Duration::from_millis(500)),
            Request::Debug(_) => Liveness::Deadline(Duration::from_secs(2)),
            _ => Liveness::Deadline(Duration::from_secs(10)),
        }
    }

    /// The harness never resends: a new adapter holds no document. [`RasterClient`] sends the
    /// document again first, then repeats the call itself.
    fn idempotent(_req: &Request) -> bool {
        false
    }

    fn coalesce_key(_req: &Request) -> Option<u64> {
        None
    }
}
