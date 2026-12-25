// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stub port messages. The schema hash covers the shape of these types; the
//! constants are listed in `WIRE_CONSTS` (`lib.rs`). Changing either makes old adapter binaries
//! refuse to connect, which is the point.

use port_harness::device::{DeviceReply, DeviceRequest};
use port_harness::grant::FileRef;
use port_harness::pool::Lease;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// Tile edge in pixels; tiles are RGBA8, straight alpha, sRGB. The canvas's own tile size, so a
/// rendered tile goes into the document's pyramid whole (ADR-029).
pub const TILE: u32 = 256;
pub const TILE_BYTES: u64 = (TILE * TILE * 4) as u64;

/// Stub source file: `HSTB`, u32 LE width, u32 LE height, then width*height RGBA8 rows.
pub const FILE_MAGIC: [u8; 4] = *b"HSTB";

/// The stub engine's whole state for one document (desired-state sync, 2.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct StubState {
    pub invert: bool,
    /// sRGB tint multiplied in after invert.
    pub tint: Option<[u8; 3]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum StubDelta {
    Invert(bool),
    Tint(Option<[u8; 3]>),
}

/// Test-only operations. The adapter answers `Unsupported` unless started with `--debug-ops`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum DebugOp {
    /// Exit the process at once, mid-request.
    CrashNow,
    /// Block the worker thread for `ms` (pings keep working).
    HangWorker { ms: u32 },
    /// Block every thread, pings included.
    HangProcess,
    /// Write through a read lease's read-only mapping. Must fault.
    WriteToReadLease { lease: Lease },
    /// Sleep `ms` in chunks, checking cancel and sending progress: the cancellable slow request.
    Sleep { ms: u32 },
    /// Try what the sandbox decides (archive issue #71): read `path`, create `<path>.probe`, create a
    /// file in the adapter's temp dir, connect to `127.0.0.1:port` (the test listens there), start
    /// a process. Answers `Probe`
    /// with what worked.
    Probe { path: String, port: u16 },
    /// Act from now on as if the GPU in use were gone. `Unsupported` on a CPU.
    LoseDevice,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Request {
    /// Lists or changes the device. Answers `Device`. Changing it drops every document.
    Device(DeviceRequest),
    /// Reads a stub file from the granted `file` (opened read-only by the host); the adapter
    /// keeps decoded pixels as its rebuildable cache. `source` is the path, for identity and
    /// messages only: the adapter never opens it.
    Open {
        source: String,
        file: FileRef,
    },
    /// Full state, used on open, restart and recipe reload. Re-reads `file` if the adapter
    /// does not hold `doc` with this `source` (after a restart).
    SetState {
        doc: u64,
        source: String,
        file: FileRef,
        state: StubState,
    },
    /// Applies an edit. Answers `Applied` with the pixels the edit can change.
    ApplyDelta {
        doc: u64,
        delta: StubDelta,
    },
    /// Renders tile (tx, ty) with the current state into the write lease `out`. The host keeps
    /// several in flight, so tiles may finish in any order.
    RenderTile {
        doc: u64,
        tx: u32,
        ty: u32,
        out: Lease,
    },
    /// Writes the rendered image as a stub file into the granted `file`: a fresh temp file the
    /// host renames over the target once the reply is `Exported`. Sleeps `sleep_ms` in chunks
    /// with progress, to exercise the watchdog, then reports progress after each block it
    /// writes, so the write of a large image stays inside the watchdog.
    Export {
        doc: u64,
        file: FileRef,
        sleep_ms: u32,
    },
    Close {
        doc: u64,
    },
    Debug(DebugOp),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Reply {
    Opened {
        doc: u64,
        width: u32,
        height: u32,
    },
    Done,
    /// Answers `Request::Device`. `DeviceReply::Lost` can answer any request about a document.
    Device(DeviceReply),
    /// `dirty`: the document's pixels the delta can change, as `[x0, y0, x1, y1]` rects, end
    /// exclusive; the host renders the tiles under them again and keeps the rest. Work it out
    /// from the delta, never by comparing with the state the adapter holds: the request may be a
    /// retry after a restart whose `SetState` already carried this delta, and an empty answer
    /// would leave the old pixels on screen.
    Applied {
        dirty: Vec<[u32; 4]>,
    },
    Rendered {
        out: Lease,
    },
    Exported {
        bytes: u64,
    },
    /// `(probe, allowed)` per `DebugOp::Probe` step.
    Probe {
        results: Vec<(String, bool)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum StubEvent {
    Note(String),
}
