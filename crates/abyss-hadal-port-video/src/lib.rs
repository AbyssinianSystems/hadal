// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The video port (`docs/design-video-port.md`): media files cut, layered and mixed on a timeline, into
//! pictures, sound and exported files. It speaks in tracks and clips, never in an engine's own terms. The
//! suite an adapter must pass is `abyss-hadal-port-video-conformance`.

mod client;
pub mod messages;
pub mod time;
pub mod timeline;

pub use client::{Picture, Source, VideoClient, VideoDoc};
pub use messages::*;
pub use time::*;
pub use timeline::*;

use port_harness::{Lane, PortDescriptor, Version, descriptor::Liveness};
use std::time::Duration;

/// Marker type for the video port.
pub struct VideoPort;

impl PortDescriptor for VideoPort {
    const NAME: &'static str = "video";
    const RESOURCE_PREFIX: &'static str = "hadal";
    const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
    const WIRE_CONSTS: &'static [u64] = &[
        MAX_EDGE as u64,
        SLOT_BYTES,
        MAX_LEVEL as u64,
        MAX_SAMPLES as u64,
        MAX_FRAMES,
        MAX_TRACKS as u64,
        MAX_CLIPS as u64,
        MAX_FRAME_RATE as u64,
        MAX_RATE as u64,
        MAX_TIME as u64,
    ];

    type Request = Request;
    type Reply = Reply;
    /// No port events.
    type Event = ();

    fn lane(req: &Request) -> Lane {
        match req {
            Request::Export { .. } => Lane::Batch,
            Request::Debug(DebugOp::Sleep { .. }) => Lane::Background,
            _ => Lane::Interactive,
        }
    }

    fn liveness(req: &Request) -> Liveness {
        match req {
            // Some files have to be read through to find their pictures.
            Request::OpenSource { .. } => Liveness::Deadline(Duration::from_secs(60)),
            // Key frames can be far apart, and everything since the last one has to be decoded.
            Request::RenderFrame { .. } | Request::RenderSound { .. } => Liveness::Deadline(Duration::from_secs(30)),
            // Progress comes with every frame.
            Request::Export { .. } => Liveness::Watchdog(Duration::from_secs(30)),
            Request::Debug(DebugOp::Sleep { .. }) => Liveness::Watchdog(Duration::from_secs(1)),
            Request::Debug(DebugOp::HangWorker { .. }) => Liveness::Deadline(Duration::from_millis(500)),
            Request::Debug(_) => Liveness::Deadline(Duration::from_secs(2)),
            _ => Liveness::Deadline(Duration::from_secs(10)),
        }
    }

    /// The client's restore hook has sent the files and timelines again by then. A file that brought the
    /// adapter down while it was opened would do so again, and an export has written half a file.
    fn idempotent(req: &Request) -> bool {
        !matches!(req, Request::OpenSource { .. } | Request::Export { .. } | Request::Debug(_))
    }

    fn coalesce_key(req: &Request) -> Option<u64> {
        match req {
            Request::RenderFrame { doc, scrub: true, .. } => Some(*doc),
            _ => None,
        }
    }
}
