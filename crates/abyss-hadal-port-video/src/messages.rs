// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Video port messages (`docs/design-video-port.md`). The schema hash covers the shape of these types and
//! of the timeline; the constants are listed in `WIRE_CONSTS` (`lib.rs`). Changing either makes old
//! adapter binaries refuse to connect, which is the point.

use crate::{MAX_FRAMES, Rate, SourceId, Time, Timeline};
use port_harness::PortError;
use port_harness::grant::FileRef;
use port_harness::pool::Lease;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The longest side of the canvas, in pixels. Files may be larger.
pub const MAX_EDGE: u32 = 4096;

/// Bytes of a pool slot.
pub const SLOT_BYTES: u64 = 2 << 20;

/// The smallest preview: level 4 is 1/16 of the size.
pub const MAX_LEVEL: u8 = 4;

/// Sound samples in one request at most. Each is a left and a right `f32`.
pub const MAX_SAMPLES: u32 = 1 << 16;

/// Bits a second an export may ask for, picture or sound.
pub const BIT_RATES: std::ops::RangeInclusive<u32> = 8_000..=1_000_000_000;

/// Size of a picture at `level`: the canvas at 1/2^level, rounded up.
pub fn level_size((width, height): (u32, u32), level: u8) -> (u32, u32) {
    (width.div_ceil(1 << level), height.div_ceil(1 << level))
}

/// Whole rows of a picture `width` pixels wide that one slot holds.
pub fn rows_per_slot(width: u32) -> u32 {
    (SLOT_BYTES / (u64::from(width.max(1)) * 4)) as u32
}

/// Slots a picture takes.
pub fn slots_for((width, height): (u32, u32)) -> u32 {
    height.div_ceil(rows_per_slot(width))
}

/// What is in an open file. Of each kind it is the first track, or the one the file marks as its default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct SourceInfo {
    pub video: Option<VideoInfo>,
    pub sound: Option<SoundInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct VideoInfo {
    /// Size as shown, after the file's rotation.
    pub width: u32,
    pub height: u32,
    /// `None` if the pictures are not evenly spaced.
    pub rate: Option<Rate>,
    /// From time 0 to the end of the last picture.
    pub duration: Time,
    /// Primaries, transfer function, matrix (ITU-T H.273, 2 is unspecified) and full range flag, as the
    /// file has them. The adapter applies the matrix and the range. The rest is for the host to act on.
    pub colour: [u8; 4],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct SoundInfo {
    pub sample_rate: u32,
    pub channels: u16,
    /// From time 0 to the end of the last sample.
    pub duration: Time,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum VideoCodec {
    H264,
}

impl VideoCodec {
    /// What an adapter that can write it declares.
    pub const fn capability(self) -> &'static str {
        match self {
            VideoCodec::H264 => "video.export.h264",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum SoundCodec {
    Aac,
}

impl SoundCodec {
    /// What an adapter that can write it declares.
    pub const fn capability(self) -> &'static str {
        match self {
            SoundCodec::Aac => "video.export.aac",
        }
    }
}

/// What to write: an MP4 file with the frames from `first`, which becomes time 0, and their sound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct ExportSpec {
    pub first: u64,
    pub frames: u64,
    /// The codec, and the average bits a second to aim for.
    pub video: Option<(VideoCodec, u32)>,
    pub sound: Option<(SoundCodec, u32)>,
}

impl ExportSpec {
    /// The checks both sides make.
    pub fn validate(&self, timeline: &Timeline) -> Result<(), PortError> {
        let invalid = |why: &str| Err(PortError::InvalidRequest(why.into()));
        if self.frames == 0 || self.first.checked_add(self.frames).is_none_or(|end| end > MAX_FRAMES) {
            return invalid("an export needs at least one frame, and none past the longest timeline");
        }
        if self.video.is_none() && self.sound.is_none() {
            return invalid("an export needs pictures or sound");
        }
        if self.video.map(|v| v.1).into_iter().chain(self.sound.map(|s| s.1)).any(|b| !BIT_RATES.contains(&b)) {
            return invalid("the bits a second are out of range");
        }
        // It stores colour for squares of 2 x 2 pixels.
        if matches!(self.video, Some((VideoCodec::H264, _))) && (timeline.width % 2 == 1 || timeline.height % 2 == 1) {
            return invalid("H.264 needs an even width and height");
        }
        Ok(())
    }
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

/// A request that is refused changes nothing in the adapter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Request {
    /// Opens a media file under an id the host makes up. Answers `Opened`. `name` is for messages only.
    ///
    /// The handle may share its position with others of the same file, so read at offsets, or seek
    /// first and never use one handle from two places.
    OpenSource {
        source: SourceId,
        name: String,
        file: FileRef,
    },
    /// `InvalidRequest` while a timeline uses it. Closing one the adapter does not have is fine.
    CloseSource {
        source: SourceId,
    },
    /// Creates timeline `doc`, or replaces it whole: the adapter works out what changed, and keeps
    /// what it has ready for clips that stay. Answers `Done`.
    SetTimeline {
        doc: u64,
        timeline: Timeline,
    },
    /// Draws the picture of `frame` at `level` (1/2^level of the size, see [`level_size`]): RGBA, 8 bits
    /// each, alpha always 255, rows top to bottom without gaps. The rows go into the write leases of
    /// `out` in order, [`rows_per_slot`] in each. Frames past the end are black. Answers `Rendered`.
    ///
    /// `scrub`: the user is looking for a place, and only the latest picture counts. A newer one of the
    /// same timeline replaces those still waiting, which end as `Cancelled`.
    RenderFrame {
        doc: u64,
        frame: u64,
        level: u8,
        scrub: bool,
        out: Vec<Lease>,
    },
    /// Mixes `samples` sound samples from sample `first` into the write lease `out`: `f32`, left and right
    /// in turn, native byte order, not clamped. Silent past the end. Answers `Rendered`.
    RenderSound {
        doc: u64,
        first: u64,
        samples: u32,
        out: Lease,
    },
    /// Writes a file into the granted handle, which is empty and can seek. Reports progress in frames.
    /// It brings its own timeline, so edits do not reach it. Answers `Exported`.
    Export {
        timeline: Timeline,
        spec: ExportSpec,
        file: FileRef,
    },
    /// Drops a timeline. Closing one the adapter does not have is fine.
    Close {
        doc: u64,
    },
    Debug(DebugOp),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Reply {
    Done,
    Opened {
        info: SourceInfo,
    },
    Rendered,
    /// The file is written. `bytes` is its size.
    Exported {
        bytes: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_their_slots() {
        assert_eq!(slots_for((1920, 1080)), 4);
        assert_eq!(slots_for((MAX_EDGE, MAX_EDGE)), 32);
        assert_eq!(slots_for((1, 1)), 1);
        assert_eq!(level_size((1920, 1080), 4), (120, 68));
        assert!(u64::from(MAX_SAMPLES) * 8 <= SLOT_BYTES);
    }

    #[test]
    fn exports_are_checked() {
        let t = |width| Timeline { width, height: 64, rate: Rate::new(30, 1), sample_rate: 48_000, video: vec![], sound: vec![] };
        let good = ExportSpec { first: 0, frames: 1, video: Some((VideoCodec::H264, 1_000_000)), sound: None };
        good.validate(&t(64)).unwrap();
        assert!(good.validate(&t(63)).is_err());
        for bad in [
            ExportSpec { frames: 0, ..good.clone() },
            ExportSpec { first: u64::MAX, ..good.clone() },
            ExportSpec { video: None, ..good.clone() },
            ExportSpec { video: Some((VideoCodec::H264, 0)), ..good.clone() },
        ] {
            assert!(bad.validate(&t(64)).is_err(), "{bad:?}");
        }
    }
}
