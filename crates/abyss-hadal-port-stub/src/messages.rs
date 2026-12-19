// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stub port messages. This file's text is the schema hash: any edit makes old adapter
//! binaries refuse to connect, which is the point.

use port_harness::pool::Lease;
use serde::{Deserialize, Serialize};

/// Tile edge in pixels; tiles are RGBA8, straight alpha, sRGB.
pub const TILE: u32 = 64;
pub const TILE_BYTES: u64 = (TILE * TILE * 4) as u64;

/// Stub source file: `HSTB`, u32 LE width, u32 LE height, then width*height RGBA8 rows.
pub const FILE_MAGIC: [u8; 4] = *b"HSTB";

/// The stub engine's whole state for one document (desired-state sync, 2.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StubState {
    pub invert: bool,
    /// sRGB tint multiplied in after invert.
    pub tint: Option<[u8; 3]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StubDelta {
    Invert(bool),
    Tint(Option<[u8; 3]>),
}

/// Test-only operations. The adapter answers `Unsupported` unless started with `--debug-ops`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// Reads a stub file; the adapter keeps decoded pixels as its rebuildable cache.
    Open {
        path: String,
    },
    /// Full state, used on open, restart and recipe reload. Re-reads `source` if the adapter
    /// does not hold `doc` (after a restart).
    SetState {
        doc: u64,
        source: String,
        state: StubState,
    },
    ApplyDelta {
        doc: u64,
        delta: StubDelta,
    },
    /// Renders tile (tx, ty) with the current state into the write lease `out`.
    RenderTile {
        doc: u64,
        tx: u32,
        ty: u32,
        out: Lease,
    },
    /// Writes the rendered image as a stub file. Sleeps `sleep_ms` in chunks with progress, to
    /// exercise the watchdog.
    Export {
        doc: u64,
        path: String,
        sleep_ms: u32,
    },
    Close {
        doc: u64,
    },
    Debug(DebugOp),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    Opened { doc: u64, width: u32, height: u32 },
    Done,
    Rendered { out: Lease },
    Exported { bytes: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StubEvent {
    Note(String),
}
