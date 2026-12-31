// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A correct and slow adapter that reads the test films and nothing else, so the port and the suite could be
//! built and proven before the real engine. Never ship it.
//!
//! What gives the suite its worth is [`Fault`]: each one breaks the fake the way an engine might be broken,
//! and `tests/faults.rs` checks that the suite notices.

use crate::films::to_rgb;
use crate::h264::{self, Decoder, Yuv};
use crate::mov::{self, SCALE, SoundTrack, TrackIndex, VideoTrack};
use abyss_hadal_port_video::{
    Clip, DebugOp, ExportSpec, MAX_LEVEL, MAX_SAMPLES, Rate, Reply, Request, Seconds, SoundCodec, SoundInfo, SourceId, SourceInfo, Time,
    Timeline, VideoCodec, VideoInfo, VideoPort, level_size, rows_per_slot, slots_for,
};
use port_harness::adapter::{AdapterArgs, Handler, RequestCtx};
use port_harness::pool::{Access, AdapterPool, Lease};
use port_harness::wire::Hello;
use port_harness::{PortDescriptor, PortError, Version, fnv1a64};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// For the correct adapter with debug operations, and for the one that reports port major 2.
pub const MANIFEST: &[u8] = include_bytes!("../video-fake.toml");
pub const MANIFEST_WRONG_MAJOR: &[u8] = include_bytes!("../video-fake-major.toml");

/// Granularity of `DebugOp::Sleep`.
const CHUNK_MS: u32 = 50;

/// One way to be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Counts pictures in the order they are stored.
    ShowsInStoredOrder,
    /// Starts decoding at the wanted picture and not at the key picture before it.
    StartsMidGroup,
    /// Leaves the delay in that the edit list takes out.
    IgnoresTheEditList,
    /// Shows the picture nearest in time and not the one on screen.
    TakesTheNearest,
    /// Takes the pictures of a file for evenly spaced.
    AssumesEvenPictures,
    /// Goes on showing the last picture after the end of the file.
    HoldsTheLast,
    IgnoresTheTurn,
    /// Converts every file with the BT.709 matrix.
    AlwaysBt709,
    /// Takes files that do not name a matrix for BT.709.
    GuessesBt709,
    /// Takes full range for limited.
    IgnoresTheRange,
    /// Crossfades start at 0 and never reach the middle.
    FadesEarly,
    /// Cuts sound where it should crossfade.
    CutsSound,
    /// Draws the tracks top to bottom.
    TracksUpsideDown,
    /// The black beside a picture hides what is below.
    BarsHide,
    /// Previews are the corner of the picture.
    PreviewsCrop,
    /// Leaves whatever was there in all slots of a picture but the first.
    FillsOneSlot,
    /// Reads a file for one clip at a time.
    OneClipPerFile,
    /// Takes 30000/1001 for 30.
    RoundsTheRate,
    /// Sound is one sample late.
    SoundLate,
    MonoOnTheLeft,
    ClampsSound,
    /// Uses a clip as it first was, after any edit.
    KeepsOldClips,
    /// Shows the nearest key picture while scrubbing.
    ScrubsRoughly,
    /// A refused timeline replaces the old one.
    KeepsRefused,
    /// Shows the picture before in place of a damaged one, and says nothing.
    StandsIn,
    /// Damaged sound is silent, and it says nothing.
    SilentWhenDamaged,
    /// Opens whatever it is given.
    OpensAnything,
    ClosesFilesInUse,
    /// The last frame is missing from exports.
    ExportsOneLess,
    /// Exports always start at frame 0.
    ExportsFromTheStart,
    /// The sound of an export is late, as AAC is if its lead-in is not taken out.
    ExportsSoundLate,
    /// Exports do not say how their colours are to be read.
    ExportsUntagged,
}

impl Fault {
    pub const ALL: [Fault; 32] = [
        Fault::ShowsInStoredOrder,
        Fault::StartsMidGroup,
        Fault::IgnoresTheEditList,
        Fault::TakesTheNearest,
        Fault::AssumesEvenPictures,
        Fault::HoldsTheLast,
        Fault::IgnoresTheTurn,
        Fault::AlwaysBt709,
        Fault::GuessesBt709,
        Fault::IgnoresTheRange,
        Fault::FadesEarly,
        Fault::CutsSound,
        Fault::TracksUpsideDown,
        Fault::BarsHide,
        Fault::PreviewsCrop,
        Fault::FillsOneSlot,
        Fault::OneClipPerFile,
        Fault::RoundsTheRate,
        Fault::SoundLate,
        Fault::MonoOnTheLeft,
        Fault::ClampsSound,
        Fault::KeepsOldClips,
        Fault::ScrubsRoughly,
        Fault::KeepsRefused,
        Fault::StandsIn,
        Fault::SilentWhenDamaged,
        Fault::OpensAnything,
        Fault::ClosesFilesInUse,
        Fault::ExportsOneLess,
        Fault::ExportsFromTheStart,
        Fault::ExportsSoundLate,
        Fault::ExportsUntagged,
    ];
}

struct Media {
    bytes: Vec<u8>,
    video: Option<TrackIndex>,
    sound: Option<TrackIndex>,
}

#[derive(Default)]
struct State {
    sources: HashMap<SourceId, Arc<Media>>,
    docs: HashMap<u64, Arc<Timeline>>,
}

/// Debug operations are on. In process, `CrashNow` takes the host down with it.
pub struct FakeEngine {
    fault: Option<Fault>,
    wrong_major: bool,
    state: Mutex<State>,
}

/// A timeline and the files it uses, as they were when a request came in.
struct Scene {
    timeline: Arc<Timeline>,
    sources: HashMap<SourceId, Arc<Media>>,
    fault: Option<Fault>,
    rough: bool,
}

fn invalid<T>(why: impl Into<String>) -> Result<T, PortError> {
    Err(PortError::InvalidRequest(why.into()))
}

fn engine(e: impl std::fmt::Display) -> PortError {
    PortError::EngineError(e.to_string())
}

impl Media {
    fn read(mut file: File) -> Result<Media, PortError> {
        let mut bytes = vec![];
        // The handle may stand anywhere.
        file.seek(SeekFrom::Start(0)).and_then(|_| file.read_to_end(&mut bytes)).map_err(engine)?;
        let mut tracks = mov::read(&bytes).map_err(engine)?;
        let mut first = |kind: &[u8; 4]| tracks.iter().position(|t| t.kind == *kind).map(|i| tracks.swap_remove(i));
        let (video, sound) = (first(b"vide"), first(b"soun"));
        if video.is_none() && sound.is_none() {
            return Err(engine("there are no pictures and no sound in it"));
        }
        if video.as_ref().is_some_and(|v| v.codec != *b"avc1") {
            return Err(PortError::Unsupported("only H.264".into()));
        }
        Ok(Media { bytes, video, sound })
    }

    fn data(&self, track: &TrackIndex, i: usize) -> Result<&[u8], PortError> {
        let s = &track.samples[i];
        let start = s.at as usize;
        self.bytes.get(start..start + s.len as usize).ok_or_else(|| engine("the file ends before this"))
    }

    fn info(&self) -> SourceInfo {
        let end = |t: &TrackIndex| Time::new(t.samples.iter().map(|s| i64::from(s.lasts)).sum(), Rate::new(t.scale, 1));
        let video = self.video.as_ref().map(|v| {
            let mut shown: Vec<_> = v.samples.iter().map(|s| s.show).collect();
            shown.sort();
            let step = shown.windows(2).map(|w| w[1] - w[0]).reduce(|a, b| if a == b { a } else { 0 });
            let (w, h) = v.size;
            VideoInfo {
                width: if v.turned { h } else { w },
                height: if v.turned { w } else { h },
                rate: step.filter(|&s| s > 0).map(|s| Rate::new(v.scale, s as u32)),
                duration: end(v),
                colour: v.colour.unwrap_or([2, 2, 2, 0]),
            }
        });
        let sound = self.sound.as_ref().map(|s| SoundInfo { sample_rate: s.scale, channels: s.channels, duration: end(s) });
        SourceInfo { video, sound }
    }
}

impl Scene {
    fn has(&self, fault: Fault) -> bool {
        self.fault == Some(fault)
    }

    /// The stored index of the picture on screen at `t`.
    fn find(&self, v: &TrackIndex, t: Seconds) -> Option<usize> {
        let mut units = t.steps(v.scale).0;
        if self.has(Fault::IgnoresTheEditList) {
            units -= v.skip;
        }
        let count = v.samples.len();
        let end: i64 = v.samples.iter().map(|s| i64::from(s.lasts)).sum();
        if units < 0 {
            return None;
        }
        if units >= end && !self.has(Fault::HoldsTheLast) {
            return None;
        }
        if self.has(Fault::AssumesEvenPictures) {
            let nth = (units * count as i64 / end) as usize;
            let mut shown: Vec<_> = (0..count).collect();
            shown.sort_by_key(|&i| v.samples[i].show);
            return shown.get(nth).copied();
        }
        if self.has(Fault::ShowsInStoredOrder) {
            return v.samples.iter().rposition(|s| s.decode <= units);
        }
        if self.has(Fault::TakesTheNearest) {
            return (0..count).min_by_key(|&i| v.samples[i].show.abs_diff(units));
        }
        (0..count).filter(|&i| v.samples[i].show <= units).max_by_key(|&i| v.samples[i].show)
    }

    fn picture(&self, media: &Media, v: &TrackIndex, mut wanted: usize) -> Result<Yuv, PortError> {
        let key = v.samples[..=wanted].iter().rposition(|s| s.key).ok_or_else(|| engine("there is no key picture"))?;
        if self.rough {
            wanted = key;
        }
        let mut d = Decoder::new(v.size.0 as usize, v.size.1 as usize);
        let mut last = None;
        for i in if self.has(Fault::StartsMidGroup) { wanted } else { key }..=wanted {
            match media.data(v, i).and_then(|data| d.decode(data).map_err(engine)) {
                Ok(p) => last = Some(p),
                Err(_) if self.has(Fault::StandsIn) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(last.unwrap_or_else(|| Yuv::new(v.size.0 as usize, v.size.1 as usize)))
    }

    /// The clip whose position in the file is used for `clip`.
    fn clip<'a>(&'a self, clip: &'a Clip, tracks: &'a [abyss_hadal_port_video::Track]) -> &'a Clip {
        let same = |c: &&Clip| c.source == clip.source;
        let one = tracks.iter().flat_map(|t| &t.clips).find(same).filter(|_| self.has(Fault::OneClipPerFile));
        one.unwrap_or(clip)
    }

    /// The picture of a frame at full size, as colours from 0 to 255.
    fn draw(&self, frame: u64) -> Result<Vec<[f32; 3]>, PortError> {
        let t = &self.timeline;
        let mut below = vec![[0f32; 3]; t.width as usize * t.height as usize];
        let mut tracks: Vec<_> = t.video.iter().collect();
        if self.has(Fault::TracksUpsideDown) {
            tracks.reverse();
        }
        for track in tracks {
            let on: Vec<_> = track.at(frame).collect();
            if on.is_empty() {
                continue;
            }
            let mut sum = vec![[0f32; 3]; below.len()];
            for p in &on {
                let mut weight = p.weight as f32;
                if self.has(Fault::FadesEarly) && on.len() == 2 {
                    let half = 0.5 / (on[0].clip.end() - on[1].clip.start) as f32;
                    weight += if p.clip == on[0].clip { half } else { -half };
                }
                let layer = self.layer(p.clip, frame, &below)?;
                sum.iter_mut().zip(layer).for_each(|(s, l)| *s = std::array::from_fn(|i| s[i] + weight * l[i]));
            }
            below = sum;
        }
        Ok(below)
    }

    /// One clip over what is below it.
    fn layer(&self, clip: &Clip, frame: u64, below: &[[f32; 3]]) -> Result<Vec<[f32; 3]>, PortError> {
        let t = &self.timeline;
        let mut out = below.to_vec();
        let media = &self.sources[&clip.source];
        let v = media.video.as_ref().ok_or_else(|| engine("there are no pictures"))?;
        let Some(wanted) = self.find(v, t.file_time(self.clip(clip, &t.video), frame)) else { return Ok(out) };
        let picture = self.picture(media, v, wanted)?;
        let turned = v.turned && !self.has(Fault::IgnoresTheTurn);
        let (w, h) = if turned { (picture.height, picture.width) } else { (picture.width, picture.height) };
        let bt601 = match v.colour {
            Some([_, _, matrix, _]) => matrix == 6 && !self.has(Fault::AlwaysBt709),
            None => h <= 576 && !self.has(Fault::GuessesBt709),
        };
        let full = v.colour.is_some_and(|c| c[3] == 1) && !self.has(Fault::IgnoresTheRange);
        if self.has(Fault::BarsHide) {
            out.fill([0.0; 3]);
        }
        let [x0, y0, x1, y1] = t.fit(w as u32, h as u32).map(|v| v as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (((x - x0) * 2 + 1) * w / (2 * (x1 - x0)), ((y - y0) * 2 + 1) * h / (2 * (y1 - y0)));
                let (px, py) = if turned { (py, picture.height - 1 - px) } else { (px, py) };
                out[y * t.width as usize + x] = to_rgb(picture.at(px, py), bt601, full).map(|v| v as f32);
            }
        }
        Ok(out)
    }

    fn render(&self, frame: u64, level: u8) -> Result<Vec<u8>, PortError> {
        let full = self.draw(frame)?;
        let (tw, th) = (self.timeline.width, self.timeline.height);
        let (w, h) = level_size((tw, th), level);
        let side = 1u32 << level;
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            for x in 0..w {
                let (xs, ys) = if self.has(Fault::PreviewsCrop) {
                    (x..x + 1, y..y + 1)
                } else {
                    (x * side..(x * side + side).min(tw), y * side..(y * side + side).min(th))
                };
                let count = (xs.len() * ys.len()) as f32;
                let mut sum = [0f32; 3];
                for p in ys.flat_map(|y| xs.clone().map(move |x| (y * tw + x) as usize)) {
                    sum = std::array::from_fn(|i| sum[i] + full[p][i]);
                }
                out.extend(sum.map(|v| (v / count).round() as u8));
                out.push(255);
            }
        }
        Ok(out)
    }

    fn mix(&self, first: u64, samples: u64) -> Result<Vec<f32>, PortError> {
        let t = &self.timeline;
        let mut out = Vec::with_capacity(samples as usize * 2);
        for sample in first..first + samples {
            let mut sum = [0f64; 2];
            for track in &t.sound {
                let on: Vec<_> = track.at_sample(t, sample).collect();
                for p in &on {
                    let weight = match p.weight {
                        w if self.has(Fault::CutsSound) => w.round(),
                        w => w,
                    };
                    let at = self.clip(p.clip, &t.sound);
                    let late = if self.has(Fault::SoundLate) { 1 } else { 0 };
                    let time = t.file_time_of_sample(at, sample) - Seconds::of(late, Rate::new(t.sample_rate, 1));
                    let s = self.sample(&self.sources[&p.clip.source], time)?;
                    sum = [sum[0] + weight * s[0], sum[1] + weight * s[1]];
                }
            }
            if self.has(Fault::ClampsSound) {
                sum = sum.map(|v| v.clamp(-1.0, 1.0));
            }
            out.extend(sum.map(|v| v as f32));
        }
        Ok(out)
    }

    /// The sound of a file at a moment, on a straight line between its samples.
    fn sample(&self, media: &Media, t: Seconds) -> Result<[f64; 2], PortError> {
        let s = media.sound.as_ref().ok_or_else(|| engine("there is no sound"))?;
        let (down, up) = t.steps(s.scale);
        let one = |i: i64| -> Result<[f64; 2], PortError> {
            if i < 0 || i >= s.samples.len() as i64 {
                return Ok([0.0; 2]);
            }
            let data = match media.data(s, i as usize) {
                Err(_) if self.has(Fault::SilentWhenDamaged) => return Ok([0.0; 2]),
                data => data?,
            };
            let v = |c: usize| f64::from(i16::from_le_bytes([data[c * 2], data[c * 2 + 1]])) / 32768.0;
            Ok(if s.channels > 1 {
                [v(0), v(1)]
            } else if self.has(Fault::MonoOnTheLeft) {
                [v(0), 0.0]
            } else {
                [v(0), v(0)]
            })
        };
        let (a, b) = (one(down)?, one(up)?);
        let part = (t.as_f64() * f64::from(s.scale) - down as f64).clamp(0.0, 1.0);
        Ok(if down == up { a } else { std::array::from_fn(|c| a[c] + (b[c] - a[c]) * part) })
    }

    /// The fake's exports are test films too. Their sound is not AAC, only labelled so.
    fn export(&self, spec: &ExportSpec, mut file: File, ctx: &RequestCtx<'_, VideoPort>) -> Result<u64, PortError> {
        let t = &self.timeline;
        if !t.width.is_multiple_of(16) || !t.height.is_multiple_of(16) {
            return Err(PortError::Unsupported("the fake writes whole blocks of 16 pixels only".into()));
        }
        let first = if self.has(Fault::ExportsFromTheStart) { 0 } else { spec.first };
        let frames = spec.frames - u64::from(self.has(Fault::ExportsOneLess));
        let mut pictures = vec![];
        for i in 0..frames {
            if ctx.cancelled() {
                return Err(PortError::Cancelled);
            }
            if spec.video.is_some() {
                pictures.push(to_yuv(&self.draw(first + i)?, t.width as usize, t.height as usize));
            }
            ctx.progress(i + 1, frames);
        }
        let colour = (!self.has(Fault::ExportsUntagged)).then_some([1, 1, 1, 0]);
        let step = |i: u64| Seconds::of(i as i64, t.rate).steps(SCALE).1 as u32;
        let video = spec.video.map(|_| VideoTrack {
            width: t.width,
            height: t.height,
            avcc: h264::avcc(t.width as usize, t.height as usize, colour),
            colour,
            turned: false,
            times: (0..=frames).map(step).collect(),
            samples: h264::encode(&pictures, 12).into_iter().map(|c| (c.shown, c.key, c.data)).collect(),
        });
        let from = t.first_sample(first);
        let sound = spec.sound.map(|_| self.mix(from, t.first_sample(first + frames) - from)).transpose()?.map(|mut s| {
            if self.has(Fault::ExportsSoundLate) {
                s.splice(0..0, [0.0; 2048]);
            }
            let samples = s.iter().map(|v| (v * 32768.0).round() as i16).collect();
            SoundTrack { codec: *b"mp4a", rate: t.sample_rate, channels: 2, samples }
        });
        let bytes = mov::write(video.as_ref(), sound.as_ref(), false).bytes;
        file.write_all(&bytes).map_err(engine)?;
        Ok(bytes.len() as u64)
    }
}

/// BT.709 in limited range, colour averaged over 2 x 2 pixels.
fn to_yuv(rgb: &[[f32; 3]], width: usize, height: usize) -> Yuv {
    let mut out = Yuv::new(width, height);
    let convert = |[r, g, b]: [f32; 3]| {
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        [16.0 + y * 219.0 / 255.0, 128.0 + (b - y) / 1.8556 * 224.0 / 255.0, 128.0 + (r - y) / 1.5748 * 224.0 / 255.0]
    };
    for (i, p) in rgb.iter().enumerate() {
        out.planes[0][i] = convert(*p)[0].round() as u8;
    }
    let colours = |i: usize| {
        let (x, y) = (i % (width / 2) * 2, i / (width / 2) * 2);
        let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| convert(rgb[(y + dy) * width + x + dx]));
        [1, 2].map(|c| (four.iter().map(|p| p[c]).sum::<f32>() / 4.0).round() as u8)
    };
    let (cb, cr) = (0..width * height / 4).map(colours).map(|[cb, cr]| (cb, cr)).unzip();
    out.planes[1] = cb;
    out.planes[2] = cr;
    out
}

impl FakeEngine {
    pub fn new(fault: Option<Fault>, wrong_major: bool) -> FakeEngine {
        FakeEngine { fault, wrong_major, state: Mutex::default() }
    }

    /// The arguments must be exactly those of one of the two manifests.
    pub fn from_args(args: &AdapterArgs) -> Result<FakeEngine, String> {
        match args.extra.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["--debug-ops"] => Ok(FakeEngine::new(None, false)),
            ["--fake-major", "2"] => Ok(FakeEngine::new(None, true)),
            _ => Err(format!("unknown arguments {:?}; use --debug-ops or --fake-major 2", args.extra)),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Entries are replaced whole, so a poisoned lock is still usable.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn has(&self, fault: Fault) -> bool {
        self.fault == Some(fault)
    }

    fn check(&self, state: &State, timeline: &Timeline) -> Result<(), PortError> {
        timeline.validate()?;
        timeline.check_sources(|id| state.sources.get(&id).map(|m| (m.video.is_some(), m.sound.is_some())))
    }

    fn scene(&self, state: &State, timeline: Arc<Timeline>, rough: bool) -> Scene {
        let mut timeline = timeline;
        if self.has(Fault::RoundsTheRate) {
            let r = timeline.rate;
            Arc::make_mut(&mut timeline).rate = Rate::new((r.num + r.den / 2) / r.den, 1);
        }
        Scene { sources: state.sources.clone(), timeline, fault: self.fault, rough }
    }

    fn scene_of(&self, doc: u64, rough: bool) -> Result<Scene, PortError> {
        let state = self.state();
        let timeline = state.docs.get(&doc).cloned();
        let timeline = timeline.ok_or_else(|| PortError::InvalidRequest(format!("there is no timeline {doc}")))?;
        Ok(self.scene(&state, timeline, rough))
    }

    fn set_timeline(&self, doc: u64, mut timeline: Timeline) -> Result<(), PortError> {
        let mut state = self.state();
        let checked = self.check(&state, &timeline);
        if checked.is_ok() || self.has(Fault::KeepsRefused) {
            if let Some(old) = state.docs.get(&doc).filter(|_| self.has(Fault::KeepsOldClips)) {
                let clips = timeline.video.iter_mut().chain(&mut timeline.sound).flat_map(|t| &mut t.clips);
                for clip in clips {
                    if let Some(was) = old.clips().find(|c| c.id == clip.id) {
                        clip.from = was.from;
                    }
                }
            }
            state.docs.insert(doc, Arc::new(timeline));
        }
        checked
    }

    fn open(&self, source: SourceId, file: File) -> Result<Reply, PortError> {
        let media = match Media::read(file) {
            Err(_) if self.has(Fault::OpensAnything) => Media { bytes: vec![], video: None, sound: None },
            media => media?,
        };
        let info = media.info();
        self.state().sources.insert(source, Arc::new(media));
        Ok(Reply::Opened { info })
    }

    fn close_source(&self, source: SourceId) -> Result<(), PortError> {
        let mut state = self.state();
        if state.docs.values().any(|t| t.clips().any(|c| c.source == source)) && !self.has(Fault::ClosesFilesInUse) {
            return invalid(format!("file {} is on a timeline", source.0));
        }
        state.sources.remove(&source);
        Ok(())
    }
}

fn pool<'a>(ctx: &RequestCtx<'a, VideoPort>) -> Result<&'a AdapterPool, PortError> {
    ctx.pool.ok_or_else(|| PortError::InvalidRequest("no shared pool: the host sent none in Accept".into()))
}

fn slot<'a>(ctx: &RequestCtx<'a, VideoPort>, lease: Lease) -> Result<&'a mut [u8], PortError> {
    if lease.access != Access::Write {
        return invalid(format!("{lease:?} is not a write lease"));
    }
    pool(ctx)?.write(lease)
}

fn debug(op: DebugOp, ctx: &RequestCtx<'_, VideoPort>) -> Result<Reply, PortError> {
    match op {
        DebugOp::CrashNow => std::process::abort(),
        DebugOp::HangWorker { ms } => std::thread::sleep(Duration::from_millis(ms.into())),
        DebugOp::WriteToReadLease { lease } => {
            pool(ctx)?.debug_write_through_read_lease(lease);
            return Err(PortError::EngineError("write through a read lease did not fault".into()));
        }
        DebugOp::Sleep { ms } => {
            let mut done = 0;
            while done < ms {
                if ctx.cancelled() {
                    return Err(PortError::Cancelled);
                }
                let step = CHUNK_MS.min(ms - done);
                std::thread::sleep(Duration::from_millis(step.into()));
                done += step;
                ctx.progress(done.into(), ms.into());
            }
        }
    }
    Ok(Reply::Done)
}

impl Handler<VideoPort> for FakeEngine {
    fn hello(&self) -> Hello {
        let version = env!("CARGO_PKG_VERSION").to_string();
        Hello {
            // Filled in by the runtime.
            wire_version: 0,
            port: VideoPort::NAME.into(),
            port_version: Version { major: if self.wrong_major { 2 } else { VideoPort::VERSION.major }, ..VideoPort::VERSION },
            adapter: "hadal-video-fake".into(),
            adapter_version: version.clone(),
            engine: "video-reference".into(),
            engine_version: version,
            engine_licence: "GPL-3.0-or-later".into(),
            capabilities: [VideoCodec::H264.capability(), SoundCodec::Aac.capability(), "debug.ops"].map(String::from).into(),
            max_concurrency: 2,
            manifest_id: "hadal.adapter.video-fake".into(),
            manifest_hash: fnv1a64(if self.wrong_major { MANIFEST_WRONG_MAJOR } else { MANIFEST }),
            // Filled in by the runtime.
            pid: 0,
        }
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, VideoPort>) -> Result<Reply, PortError> {
        match req {
            Request::OpenSource { source, file, .. } => self.open(source, ctx.file(file)?),
            Request::CloseSource { source } => self.close_source(source).map(|()| Reply::Done),
            Request::SetTimeline { doc, timeline } => self.set_timeline(doc, timeline).map(|()| Reply::Done),
            Request::RenderFrame { doc, frame, level, scrub, out } => {
                if level > MAX_LEVEL {
                    return invalid(format!("level {level} is past {MAX_LEVEL}"));
                }
                let scene = self.scene_of(doc, scrub && self.has(Fault::ScrubsRoughly))?;
                let size = level_size((scene.timeline.width, scene.timeline.height), level);
                if out.len() != slots_for(size) as usize {
                    return invalid(format!("{} slots for a picture of {size:?}", out.len()));
                }
                let px = scene.render(frame, level)?;
                let per_slot = (rows_per_slot(size.0) * size.0 * 4) as usize;
                for (i, (part, lease)) in px.chunks(per_slot).zip(out).enumerate() {
                    let to = &mut slot(ctx, lease)?[..part.len()];
                    if i > 0 && self.has(Fault::FillsOneSlot) {
                        to.fill(0x3F);
                    } else {
                        to.copy_from_slice(part);
                    }
                }
                Ok(Reply::Rendered)
            }
            Request::RenderSound { doc, first, samples, out } => {
                if samples == 0 || samples > MAX_SAMPLES || first.checked_add(samples.into()).is_none_or(|end| end > i64::MAX as u64 >> 8) {
                    return invalid(format!("{samples} samples from {first}"));
                }
                let sound = self.scene_of(doc, false)?.mix(first, samples.into())?;
                let to = &mut slot(ctx, out)?[..sound.len() * 4];
                to.as_chunks_mut::<4>().0.iter_mut().zip(sound).for_each(|(b, v)| *b = v.to_ne_bytes());
                Ok(Reply::Rendered)
            }
            Request::Export { timeline, spec, file } => {
                let scene = {
                    let state = self.state();
                    self.check(&state, &timeline)?;
                    spec.validate(&timeline)?;
                    self.scene(&state, Arc::new(timeline), false)
                };
                scene.export(&spec, ctx.file(file)?, ctx).map(|bytes| Reply::Exported { bytes })
            }
            Request::Close { doc } => {
                self.state().docs.remove(&doc);
                Ok(Reply::Done)
            }
            Request::Debug(op) => debug(op, ctx),
        }
    }
}
