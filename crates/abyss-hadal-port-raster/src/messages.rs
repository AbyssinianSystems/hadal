// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Raster port messages. The schema hash covers the shape of these types, of the layer graph
//! (`graph.rs`) and of selections (`selection.rs`); the constants are listed in `WIRE_CONSTS` (`lib.rs`). Changing either makes old
//! adapter binaries refuse to connect, which is the point.

use crate::graph::{Graph, GraphDelta, LayerId};
use crate::selection::{FillPaint, SelectStep};
use brush_model::{Point, Setup};
use port_harness::PortError;
use port_harness::device::{DeviceReply, DeviceRequest};
use port_harness::pool::Lease;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// Tile edge in pixels, the canvas's own (ADR-029). Rows run top to bottom, samples are in
/// native byte order at the document's [`Depth`].
pub const TILE: u32 = 256;

/// Bytes of the largest tile (`F32` pixels): what a pool slot must hold. Smaller tiles use the
/// start of the slot.
pub const MAX_TILE_BYTES: u64 = (TILE * TILE * 16) as u64;

/// The largest canvas: 2^27 pixels (about 134 MP), the image codec port's limit.
pub const MAX_PIXELS: u64 = 1 << 27;

/// The largest ICC profile carried, the image codec port's limit.
pub const MAX_ICC_BYTES: usize = 4 << 20;

/// The smallest preview: level 10 is 1/1024 of the size.
pub const MAX_LEVEL: u8 = 10;

/// `[x0, y0, x1, y1]` in canvas pixels, end exclusive.
pub type Rect = [u32; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Depth {
    U8,
    U16,
    F32,
}

impl Depth {
    pub const fn sample_bytes(self) -> usize {
        match self {
            Depth::U8 => 1,
            Depth::U16 => 2,
            Depth::F32 => 4,
        }
    }

    /// What the adapter must declare to take documents of this depth. `U8` always works.
    pub const fn capability(self) -> Option<&'static str> {
        match self {
            Depth::U8 => None,
            Depth::U16 => Some("raster.depth.u16"),
            Depth::F32 => Some("raster.depth.f32"),
        }
    }
}

/// What the document's numbers mean (ADR-043). Carried for operations that need it. Compositing,
/// blend modes and today's operations work on the numbers as stored and convert nothing.
///
/// A file can hold several descriptions of its colours; the host picks one before it gets here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum ColorSpace {
    Srgb,
    /// Linear light with sRGB primaries.
    LinearSrgb,
    /// An RGB profile. One without a valid header (its size, and `acsp` at byte 36) is
    /// `EngineError`.
    Icc(Vec<u8>),
    /// PNG `cICP`: primaries, transfer function, matrix, full range flag.
    Cicp([u8; 4]),
    /// PNG `gAMA` and `cHRM`: the file gamma, and white, red, green and blue x and y, each times
    /// 100,000. Without `chrm` the primaries are sRGB's.
    Gamma {
        gama: u32,
        chrm: Option<[u32; 8]>,
    },
}

/// What stays fixed for a document's life. Resizing the canvas is a new document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct DocSpec {
    pub width: u32,
    pub height: u32,
    pub depth: Depth,
    pub color_space: ColorSpace,
}

impl DocSpec {
    /// The checks both sides make. An adapter may refuse more: `Unsupported` for a depth it did
    /// not declare, `ResourceLimit` for what does not fit its memory.
    pub fn validate(&self) -> Result<(), PortError> {
        if self.width == 0 || self.height == 0 {
            return Err(PortError::InvalidRequest(format!("a {} x {} canvas has no pixels", self.width, self.height)));
        }
        if u64::from(self.width) * u64::from(self.height) > MAX_PIXELS {
            return Err(PortError::ResourceLimit(format!("{} x {} is over the {MAX_PIXELS} pixel limit", self.width, self.height)));
        }
        if let ColorSpace::Icc(icc) = &self.color_space {
            if icc.len() > MAX_ICC_BYTES {
                return Err(PortError::ResourceLimit(format!("the ICC profile has {} bytes, the limit is {MAX_ICC_BYTES}", icc.len())));
            }
            let size = icc.first_chunk::<4>().map(|b| u32::from_be_bytes(*b) as usize);
            if size != Some(icc.len()) || icc.get(36..40) != Some(b"acsp") {
                return Err(PortError::EngineError("the ICC profile has no valid header".into()));
            }
        }
        Ok(())
    }
}

/// The kinds of pixels a layer can own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Schema)]
pub enum Plane {
    /// RGBA, straight alpha. Missing tiles are transparent.
    Pixels,
    /// One sample per pixel: 0 hides, full scale shows. The number is the id of a `Painted` shape in
    /// the layer's mask, whose `outside` stands where a tile is missing.
    Mask(u32),
}

impl Plane {
    pub const fn channels(self) -> usize {
        match self {
            Plane::Pixels => 4,
            Plane::Mask(_) => 1,
        }
    }

    /// Bytes of one tile of this plane.
    pub const fn tile_bytes(self, depth: Depth) -> usize {
        (TILE * TILE) as usize * self.channels() * depth.sample_bytes()
    }
}

/// Bytes of one tile of a selection.
pub const fn selection_tile_bytes(depth: Depth) -> usize {
    (TILE * TILE) as usize * depth.sample_bytes()
}

/// What the adapter must declare to take strokes.
pub const BRUSH: &str = "raster.brush";

/// An image a brush uses: 8-bit grey, row by row from the start of the slot, at most
/// [`MAX_IMAGE_EDGE`](brush_model::MAX_IMAGE_EDGE) pixels each way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct ImageLease {
    pub width: u32,
    pub height: u32,
    pub px: Lease,
}

/// Test-only operations. The adapter answers `Unsupported` unless started with `--debug-ops`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum DebugOp {
    /// Exit the process at once, mid-request.
    CrashNow,
    /// Block the worker thread for `ms` (pings keep working).
    HangWorker { ms: u32 },
    /// Write through a read lease's read-only mapping. Must fault.
    WriteToReadLease { lease: Lease },
    /// Sleep `ms` in chunks, checking cancel and sending progress.
    Sleep { ms: u32 },
    /// Act from now on as if the GPU in use were gone. `Unsupported` on a CPU.
    LoseDevice,
}

/// A request that is refused changes nothing in the adapter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Request {
    /// Lists or changes the device. Answers `Device`.
    Device(DeviceRequest),
    /// Creates document `doc` (the host picks the id), or replaces it whole. It starts without
    /// tiles: the host writes them next. Sent on open and after an adapter restart.
    SetDocument {
        doc: u64,
        spec: DocSpec,
        graph: Graph,
    },
    /// Applies the edits in order, then checks the result: all of them take effect or none.
    /// Tiles of planes the new graph no longer has are dropped. Answers `Applied`.
    ApplyDelta {
        doc: u64,
        deltas: Vec<GraphDelta>,
    },
    /// Replaces one tile of a layer. `tx` and `ty` count in the plane's own coordinates, before
    /// its offset, and may be negative; a layer can reach past the canvas. The adapter copies the
    /// tile out of the committed read lease before it answers. `None` clears the tile. Answers
    /// `Applied`.
    ///
    /// In `F32` a sample that is not finite counts as 0, and alpha and mask samples are clamped
    /// to 0..=1. Colour under zero alpha means nothing.
    WriteTile {
        doc: u64,
        layer: LayerId,
        plane: Plane,
        tx: i32,
        ty: i32,
        tile: Option<Lease>,
    },
    /// Composites canvas tile (tx, ty) at `level` into the write lease `out`: straight alpha RGBA,
    /// transparent black past the canvas edge. The host keeps several in flight, so tiles may
    /// finish in any order.
    ///
    /// Level `n` is the canvas at 1/2^n of its size, rounded up. Each of its pixels stands for the
    /// canvas pixels under it, averaged with premultiplied alpha. Levels above 0 are previews: an
    /// engine may shrink the layers first and composite after.
    RenderTile {
        doc: u64,
        level: u8,
        tx: u32,
        ty: u32,
        out: Lease,
    },
    /// Starts a stroke on one plane of a layer. The host makes up its id, `stroke`, and never uses one
    /// twice for a document: a late request of a stroke given up must not touch the next one. `images` are those
    /// [`Brush::images`](brush_model::Brush::images) names, in its order. The adapter copies them out
    /// of their read leases before it answers. Answers `Done`.
    ///
    /// The stroke shows as it is painted: `RenderTile` has all of it so far. While it is open, edits of
    /// the document are `InvalidRequest`.
    StrokeBegin {
        doc: u64,
        stroke: u64,
        layer: LayerId,
        plane: Plane,
        setup: Box<Setup>,
        images: [Option<ImageLease>; 3],
    },
    /// Paints on through `points`. The result depends on all points in order, never on how they were
    /// split into requests, so the host waits for each answer. Answers `Applied`.
    ///
    /// `ResourceLimit` ends the stroke and leaves the layer as it was before.
    StrokeAdd {
        doc: u64,
        stroke: u64,
        points: Vec<Point>,
    },
    /// Ends the stroke. Answers `Painted`; the tiles are then the layer's own.
    StrokeEnd {
        doc: u64,
        stroke: u64,
    },
    /// Ends the stroke and leaves the layer as it was before. Answers `Applied`.
    StrokeCancel {
        doc: u64,
        stroke: u64,
    },
    /// Copies one of a layer's tiles, as the adapter has it, into the write lease `out`: the host
    /// fetches what a stroke painted. Answers `Rendered`, or `Done` if there is no such tile, as after a
    /// stroke that erased all of it.
    ReadTile {
        doc: u64,
        layer: LayerId,
        plane: Plane,
        tx: i32,
        ty: i32,
        out: Lease,
    },
    /// Changes what is selected. While a document has a selection, strokes and fills change each pixel only
    /// as much as it is selected: the result is mixed with what was there, with premultiplied colour.
    /// Answers `Selected`. Like the two below it is `InvalidRequest` while a stroke is open.
    Select {
        doc: u64,
        step: SelectStep,
    },
    /// Replaces a tile of the selection the document has, as `WriteTile` does one of a layer. `None`:
    /// nothing in it is selected. Answers `Done`.
    WriteSelection {
        doc: u64,
        tx: u32,
        ty: u32,
        tile: Option<Lease>,
    },
    /// Puts a colour on a plane, wherever the canvas reaches. Answers `Painted`. `InvalidRequest` where a
    /// stroke would be.
    Fill {
        doc: u64,
        layer: LayerId,
        plane: Plane,
        paint: FillPaint,
    },
    /// Copies a tile of the selection into the write lease `out`, as `ReadTile` does one of a layer.
    /// Answers `Rendered`, or `Done` if nothing in it is selected.
    ReadSelection {
        doc: u64,
        tx: u32,
        ty: u32,
        out: Lease,
    },
    /// Drops the document. Closing one the adapter does not have is fine.
    Close {
        doc: u64,
    },
    Debug(DebugOp),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Reply {
    Done,
    /// Answers `Request::Device`. `DeviceReply::Lost` can answer any request about a document.
    Device(DeviceReply),
    /// The canvas pixels the edit can have changed. The host renders the tiles under them again,
    /// at every level it shows, and keeps the rest: too large costs time, too small leaves old
    /// pixels on screen. Include what operations above the edit spread further.
    Applied {
        dirty: Vec<Rect>,
    },
    Rendered {
        out: Lease,
    },
    /// Answers `StrokeEnd`: the canvas pixels it can have changed since the last answer, as in
    /// `Applied`, and every tile of the plane that the whole stroke changed. And `Fill`, the same way.
    Painted {
        dirty: Vec<Rect>,
        tiles: Vec<(i32, i32)>,
    },
    /// Answers `Select`: every tile whose samples are all full, and every other one in which something is
    /// selected. The host fetches those.
    Selected {
        full: Vec<(u32, u32)>,
        partly: Vec<(u32, u32)>,
    },
}
