// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Image codec port messages (`docs/design-image-port.md`). The schema hash covers the shape of these types; the
//! constants are listed in `WIRE_CONSTS` (`lib.rs`). Changing either makes old adapter binaries
//! refuse to connect, which is the point.

use port_harness::grant::FileRef;
use port_harness::pool::Lease;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// Tile edge in pixels. A tile is always `TILE` x `TILE` RGBA, straight alpha, rows top to
/// bottom, samples of the image's [`Depth`] in native byte order. Pixels past the image's right
/// and bottom edges are transparent black.
pub const TILE: u32 = 256;

/// Bytes of the largest tile (`F32`): what a pool slot must hold. Smaller depths use the start
/// of the slot.
pub const MAX_TILE_BYTES: u64 = (TILE * TILE * 16) as u64;

/// The largest image either direction handles: 2^27 pixels (about 134 MP).
pub const MAX_PIXELS: u64 = 1 << 27;

/// The most pixel memory the adapter holds, over all open images and encodes: 1 GiB, in the
/// file's own channels and depth. 134 MP of 16-bit RGBA fits; float RGBA fits up to 67 MP.
pub const MAX_PIXEL_BYTES: u64 = 1 << 30;

/// The largest ICC profile carried. A bigger one is refused, never dropped.
pub const MAX_ICC_BYTES: usize = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Format {
    Png,
    Jpeg,
    Tiff,
    Webp,
}

/// Bits per sample. Palette and 1, 2 and 4 bit files decode to `U8`.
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

    /// Bytes of one RGBA tile at this depth.
    pub const fn tile_bytes(self) -> usize {
        (TILE * TILE * 4) as usize * self.sample_bytes()
    }
}

/// The channels in the file. Tiles are RGBA whatever this says: grey is repeated into R, G and
/// B, and a missing alpha is opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Channels {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
}

impl Channels {
    pub const fn count(self) -> usize {
        match self {
            Channels::Gray => 1,
            Channels::GrayAlpha => 2,
            Channels::Rgb => 3,
            Channels::Rgba => 4,
        }
    }
}

/// Embedded colour data, exactly as the file has it. The adapter converts nothing: pixels are
/// in this space. All `None` means the file is untagged.
///
/// If several are set, the first in this order describes the image (PNG third edition):
/// `cicp`, `icc`, `srgb_intent`, then `gama` with `chrm`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Colour {
    pub icc: Option<Vec<u8>>,
    /// PNG `sRGB`: the image is sRGB, with this rendering intent (0 to 3).
    pub srgb_intent: Option<u8>,
    /// PNG `gAMA`: the file gamma times 100,000.
    pub gama: Option<u32>,
    /// PNG `cHRM`: white, red, green and blue x and y, each times 100,000.
    pub chrm: Option<[u32; 8]>,
    /// PNG `cICP`: primaries, transfer function, matrix, full range flag.
    pub cicp: Option<[u8; 4]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct ImageInfo {
    pub format: Format,
    /// Size as shown, after `orientation`.
    pub width: u32,
    pub height: u32,
    pub depth: Depth,
    pub channels: Channels,
    pub colour: Colour,
    /// The file's EXIF orientation (1 to 8). Already applied to the tiles and the size: for
    /// information only.
    pub orientation: u8,
}

/// What to write, with the options each format has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum EncodeFormat {
    /// 8 or 16 bit.
    Png,
    /// 8-bit `Gray` or `Rgb`, baseline. Quality 1 to 100.
    Jpeg { quality: u8 },
    /// 8 or 16 bit or float, uncompressed. No `GrayAlpha`; float is `Rgb` or `Rgba`.
    Tiff,
    /// 8 bit.
    WebpLossless,
    /// 8 bit. Quality 0 to 100.
    WebpLossy { quality: u8 },
}

/// The file to write. The adapter never changes depth, drops alpha or loses colour data on its
/// own: a spec the format cannot hold is refused, and the caller converts first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct EncodeSpec {
    pub format: EncodeFormat,
    pub width: u32,
    pub height: u32,
    pub depth: Depth,
    /// What to keep of the RGBA tiles. `Gray` and `GrayAlpha` take R as the grey value; `Gray`
    /// and `Rgb` leave alpha out.
    pub channels: Channels,
    pub colour: Colour,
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Request {
    /// Decodes the granted `file` (opened read-only by the host) and keeps the pixels until
    /// `Close`. The format comes from the file's content, not its name. `name` is for messages
    /// only: the adapter never opens it. First image only of an animation or a multi-page file.
    Open {
        name: String,
        file: FileRef,
    },
    /// Reads what the granted `file` is, as `Open` would say it, but no pixels: quick for an image of any
    /// size. A size that `Open` never takes is refused here too. `Open` can still refuse the file. Answers `Probed`.
    Probe {
        file: FileRef,
    },
    /// Writes tile (tx, ty) into the write lease `out`.
    ReadTile {
        image: u64,
        tx: u32,
        ty: u32,
        out: Lease,
    },
    Close {
        image: u64,
    },
    /// Starts an encode. Every tile must be written before `FinishEncode`.
    BeginEncode {
        spec: EncodeSpec,
    },
    /// Takes tile (tx, ty) from the committed read lease `tile`.
    WriteTile {
        encode: u64,
        tx: u32,
        ty: u32,
        tile: Lease,
    },
    /// Encodes into the granted `file`: a fresh temp file the host renames over the target once
    /// the reply is `Encoded`. Ends the encode, also when it fails.
    FinishEncode {
        encode: u64,
        file: FileRef,
    },
    AbortEncode {
        encode: u64,
    },
    Debug(DebugOp),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Reply {
    Opened { image: u64, info: ImageInfo },
    Probed { info: ImageInfo },
    TileRead { out: Lease },
    EncodeStarted { encode: u64 },
    Encoded { bytes: u64 },
    Done,
}
