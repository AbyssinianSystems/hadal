// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The timeline as the host has it: tracks of clips, in frames. What each frame and sample of it has to
//! be is defined here, so that an adapter and the suite read the same definition.

use crate::{MAX_EDGE, Rate, Seconds, Time};
use port_harness::PortError;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The end of the longest timeline, in frames: over two years at 60 frames a second.
pub const MAX_FRAMES: u64 = 1 << 32;
/// Tracks of each kind.
pub const MAX_TRACKS: usize = 64;
/// Clips on all tracks together.
pub const MAX_CLIPS: usize = 10_000;
/// Frames a second.
pub const MAX_FRAME_RATE: u32 = 240;
/// Sound samples a second.
pub const SAMPLE_RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Schema)]
pub struct SourceId(pub u64);

/// Stays the same through edits, so that an engine can keep what it has ready for the clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Schema)]
pub struct ClipId(pub u64);

/// A piece of a file on a track.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Clip {
    pub id: ClipId,
    pub source: SourceId,
    /// Its first frame on the timeline.
    pub start: u64,
    /// Its length in timeline frames.
    pub frames: u64,
    /// The position in the file that its first frame starts at. Trimming the head moves it.
    pub from: Time,
}

impl Clip {
    /// The frame after its last.
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.frames)
    }
}

/// Clips in the order of their starts. Where a clip starts before the one ahead of it ends, the two
/// crossfade for as long as they overlap. No more than two may overlap, and neither inside the other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Track {
    pub clips: Vec<Clip>,
}

/// A clip that shows or sounds at some moment, and how much of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playing<'a> {
    pub clip: &'a Clip,
    /// 1 outside a crossfade. The two of a crossfade add up to 1.
    pub weight: f64,
}

/// A whole edit. A track the user has hidden or muted is left out by the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Timeline {
    pub width: u32,
    pub height: u32,
    pub rate: Rate,
    /// Sound samples a second. Sound is always stereo.
    pub sample_rate: u32,
    /// Bottom to top.
    pub video: Vec<Track>,
    /// Added up.
    pub sound: Vec<Track>,
}

impl Track {
    /// What the track has at `frame`, the older clip first.
    ///
    /// In a crossfade of `n` frames the incoming clip has the weight `(k + 0.5) / n` in frame `k`, counted
    /// from 0: the straight line from 0 to 1, taken in the middle of each frame.
    pub fn at(&self, frame: u64) -> impl Iterator<Item = Playing<'_>> {
        self.playing(frame, |f| f)
    }

    /// The same for a sound sample of `timeline`, with samples in place of frames.
    pub fn at_sample(&self, timeline: &Timeline, sample: u64) -> impl Iterator<Item = Playing<'_>> {
        self.playing(sample, |f| timeline.first_sample(f))
    }

    fn playing(&self, at: u64, edge: impl Fn(u64) -> u64) -> impl Iterator<Item = Playing<'_>> {
        // Ends are in order too, so the first clip that has not ended is the older one.
        let first = self.clips.partition_point(|c| edge(c.end()) <= at);
        let on = |i: usize| self.clips.get(i).filter(|c| edge(c.start) <= at);
        let (old, new) = (on(first), on(first + 1));
        let fade = old.zip(new).map(|(old, new)| {
            let (start, end) = (edge(new.start), edge(old.end()));
            ((at - start) as f64 + 0.5) / (end - start) as f64
        });
        let new = new.map(|clip| Playing { clip, weight: fade.unwrap_or(1.0) });
        old.map(|clip| Playing { clip, weight: 1.0 - fade.unwrap_or(0.0) }).into_iter().chain(new)
    }
}

impl Timeline {
    /// The checks both sides make, so that they refuse the same timelines.
    pub fn validate(&self) -> Result<(), PortError> {
        let invalid = |why: String| Err(PortError::InvalidRequest(why));
        let edge = |v: u32| (1..=MAX_EDGE).contains(&v);
        if !edge(self.width) || !edge(self.height) {
            return invalid(format!("a picture of {} x {} is not from 1 to {MAX_EDGE} pixels each way", self.width, self.height));
        }
        self.rate.validate()?;
        if u64::from(self.rate.num) > u64::from(MAX_FRAME_RATE) * u64::from(self.rate.den) {
            return invalid(format!("{}/{} is over {MAX_FRAME_RATE} frames a second", self.rate.num, self.rate.den));
        }
        if !SAMPLE_RATES.contains(&self.sample_rate) {
            return invalid(format!("{} sound samples a second is not in {SAMPLE_RATES:?}", self.sample_rate));
        }
        if self.video.len() > MAX_TRACKS || self.sound.len() > MAX_TRACKS {
            return Err(PortError::ResourceLimit(format!("more than {MAX_TRACKS} tracks of a kind")));
        }
        if self.clips().count() > MAX_CLIPS {
            return Err(PortError::ResourceLimit(format!("more than {MAX_CLIPS} clips")));
        }
        let mut ids = HashSet::new();
        for clip in self.clips() {
            clip.from.validate()?;
            if !ids.insert(clip.id) {
                return invalid(format!("two clips have the id {}", clip.id.0));
            }
            if clip.frames == 0 || clip.end() > MAX_FRAMES {
                return invalid(format!("clip {} is empty or ends after frame {MAX_FRAMES}", clip.id.0));
            }
        }
        for track in self.video.iter().chain(&self.sound) {
            for pair in track.clips.windows(2) {
                if pair[1].start <= pair[0].start || pair[1].end() <= pair[0].end() {
                    return invalid(format!("clip {} is out of order or inside clip {}", pair[1].id.0, pair[0].id.0));
                }
            }
            for three in track.clips.windows(3) {
                if three[2].start < three[0].end() {
                    return invalid(format!("clip {} overlaps two others", three[2].id.0));
                }
            }
        }
        Ok(())
    }

    /// Refuses clips whose file is not open or lacks what their track needs. `has` says whether an open
    /// file has pictures, and whether it has sound.
    pub fn check_sources(&self, has: impl Fn(SourceId) -> Option<(bool, bool)>) -> Result<(), PortError> {
        for (tracks, sound) in [(&self.video, false), (&self.sound, true)] {
            for clip in tracks.iter().flat_map(|t| &t.clips) {
                let why = match has(clip.source) {
                    None => "is not open",
                    Some((false, _)) if !sound => "has no pictures",
                    Some((_, false)) if sound => "has no sound",
                    Some(_) => continue,
                };
                return Err(PortError::InvalidRequest(format!("the file {} of clip {} {why}", clip.source.0, clip.id.0)));
            }
        }
        Ok(())
    }

    pub fn clips(&self) -> impl Iterator<Item = &Clip> {
        self.video.iter().chain(&self.sound).flat_map(|t| &t.clips)
    }

    /// The frame after the last clip.
    pub fn end(&self) -> u64 {
        self.clips().map(Clip::end).max().unwrap_or(0)
    }

    /// The first sound sample of `frame`: the first at or after its start.
    pub fn first_sample(&self, frame: u64) -> u64 {
        Seconds::of(frame as i64, self.rate).steps(self.sample_rate).1 as u64
    }

    /// The position in its file that `clip` has at the start of `frame`.
    pub fn file_time(&self, clip: &Clip, frame: u64) -> Seconds {
        clip.from.seconds() + Seconds::of(frame as i64 - clip.start as i64, self.rate)
    }

    /// The position in its file that `clip` has at a sound sample.
    pub fn file_time_of_sample(&self, clip: &Clip, sample: u64) -> Seconds {
        let start = Seconds::of(clip.start as i64, self.rate);
        clip.from.seconds() + (Seconds::of(sample as i64, Rate::new(self.sample_rate, 1)) - start)
    }

    /// Where a picture of `width` x `height` goes: as large as fits, in the middle, its shape kept.
    /// `[x0, y0, x1, y1]` in canvas pixels, end exclusive.
    pub fn fit(&self, width: u32, height: u32) -> [u32; 4] {
        let (cw, ch, w, h) = (u64::from(self.width), u64::from(self.height), u64::from(width.max(1)), u64::from(height.max(1)));
        // Rounded to the nearest pixel, and never to none.
        let scaled = |side: u64, by: u64, of: u64| ((side * by * 2 + of) / (of * 2)).max(1);
        let (fw, fh) = if cw * h <= ch * w { (cw, scaled(h, cw, w).min(ch)) } else { (scaled(w, ch, h).min(cw), ch) };
        let (x, y) = ((cw - fw) / 2, (ch - fh) / 2);
        [x as u32, y as u32, (x + fw) as u32, (y + fh) as u32]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(id: u64, start: u64, frames: u64) -> Clip {
        Clip { id: ClipId(id), source: SourceId(1), start, frames, from: Time::ZERO }
    }

    fn timeline(clips: Vec<Clip>) -> Timeline {
        let video = vec![Track { clips }];
        Timeline { width: 1920, height: 1080, rate: Rate::new(30, 1), sample_rate: 48_000, video, sound: vec![] }
    }

    #[test]
    fn overlaps_are_crossfades() {
        let t = timeline(vec![clip(1, 0, 10), clip(2, 6, 10), clip(3, 20, 5)]);
        t.validate().unwrap();
        let at = |f| t.video[0].at(f).map(|p| (p.clip.id.0, p.weight)).collect::<Vec<_>>();
        assert_eq!(at(5), [(1, 1.0)]);
        assert_eq!(at(6), [(1, 0.875), (2, 0.125)]);
        assert_eq!(at(9), [(1, 0.125), (2, 0.875)]);
        assert_eq!(at(10), [(2, 1.0)]);
        assert_eq!(at(16), []);
        assert_eq!(at(20), [(3, 1.0)]);
        assert_eq!(at(25), []);
        assert_eq!(t.end(), 25);
        let sound = |s| t.video[0].at_sample(&t, s).map(|p| (p.clip.id.0, p.weight)).collect::<Vec<_>>();
        assert_eq!(sound(6 * 1600 - 1), [(1, 1.0)]);
        assert_eq!(sound(6 * 1600), [(1, 1.0 - 0.5 / 6400.0), (2, 0.5 / 6400.0)]);
        assert_eq!(sound(10 * 1600), [(2, 1.0)]);
    }

    #[test]
    fn impossible_timelines_are_refused() {
        let bad = [
            vec![clip(1, 0, 10), clip(1, 10, 10)],
            vec![clip(1, 0, 0)],
            vec![clip(1, MAX_FRAMES, 1)],
            vec![clip(1, u64::MAX, u64::MAX)],
            vec![clip(1, 5, 10), clip(2, 0, 6)],
            vec![clip(1, 0, 10), clip(2, 2, 5)],
            vec![clip(1, 0, 10), clip(2, 5, 10), clip(3, 8, 10)],
        ];
        for clips in bad {
            assert!(matches!(timeline(clips.clone()).validate(), Err(PortError::InvalidRequest(_))), "{clips:?}");
        }
        for t in [
            Timeline { width: 0, ..timeline(vec![]) },
            Timeline { height: MAX_EDGE + 1, ..timeline(vec![]) },
            Timeline { rate: Rate::new(241, 1), ..timeline(vec![]) },
            Timeline { sample_rate: 0, ..timeline(vec![]) },
        ] {
            assert!(t.validate().is_err(), "{t:?}");
        }
        let many = (0..=MAX_CLIPS as u64).map(|i| clip(i, i, 1)).collect();
        assert!(matches!(timeline(many).validate(), Err(PortError::ResourceLimit(_))));
    }

    #[test]
    fn sources_have_to_fit_their_track() {
        let mut t = timeline(vec![clip(1, 0, 10)]);
        assert!(t.check_sources(|_| None).is_err());
        assert!(t.check_sources(|_| Some((false, true))).is_err());
        t.check_sources(|_| Some((true, false))).unwrap();
        t.sound = std::mem::take(&mut t.video);
        assert!(t.check_sources(|_| Some((true, false))).is_err());
        t.check_sources(|_| Some((false, true))).unwrap();
    }

    #[test]
    fn frames_and_samples_meet_at_odd_rates() {
        let t = Timeline { rate: Rate::new(30_000, 1001), ..timeline(vec![clip(1, 5, 10)]) };
        assert_eq!([0, 1, 2, 5].map(|f| t.first_sample(f)), [0, 1602, 3204, 8008]);
        assert_eq!(t.file_time(&t.video[0].clips[0], 5), Time::ZERO.seconds());
        assert_eq!(t.file_time_of_sample(&t.video[0].clips[0], 8008 + 48), Time::new(1, Rate::new(1000, 1)).seconds());
    }

    #[test]
    fn pictures_keep_their_shape() {
        let t = timeline(vec![]);
        assert_eq!(t.fit(3840, 2160), [0, 0, 1920, 1080]);
        assert_eq!(t.fit(1080, 1920), [656, 0, 1264, 1080]);
        assert_eq!(t.fit(128, 64), [0, 60, 1920, 1020]);
        assert_eq!(t.fit(1, 8192), [959, 0, 960, 1080]);
        assert_eq!(t.fit(8192, 1), [0, 539, 1920, 540]);
    }
}
