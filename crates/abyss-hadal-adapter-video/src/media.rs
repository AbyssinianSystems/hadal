// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Media files: opening one, saying what is in it, and reading its packets. FFmpeg gets the bytes from
//! the handle the host granted and has no other way to a file.
#![allow(unsafe_code)]

use crate::sys::*;
use abyss_hadal_port_video::{MAX_RATE, MAX_TIME, Rate, Seconds, SoundInfo, SourceInfo, Time, VideoInfo};
use port_harness::PortError;
use std::ffi::{CStr, c_int, c_void};
use std::fs::File;
use std::ptr::{null, null_mut};
use std::sync::Arc;

/// Says whether whoever asked still wants the answer.
pub type Stop<'a> = &'a dyn Fn() -> bool;

/// FFmpeg asks for this many bytes at a time.
const BUFFER: usize = 64 << 10;
/// Pixels of the largest picture that is decoded.
const MAX_PIXELS: i64 = 1 << 27;

pub fn engine(why: impl Into<String>) -> PortError {
    PortError::EngineError(why.into())
}

/// What an error number of FFmpeg means.
pub fn reason(code: c_int) -> String {
    let mut text = [0; 128];
    // SAFETY: it writes at most the given length, and ends it with a 0.
    unsafe {
        av_strerror(code, text.as_mut_ptr(), text.len());
        CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
    }
}

pub fn check(code: c_int, what: &str) -> Result<c_int, PortError> {
    if code < 0 { Err(engine(format!("{what}: {}", reason(code)))) } else { Ok(code) }
}

/// Reads or writes at an offset. Handles of one file can share their position, so nothing may depend on it.
#[cfg(unix)]
mod at {
    use std::os::unix::fs::FileExt;
    pub fn read(f: &std::fs::File, buf: &mut [u8], at: u64) -> std::io::Result<usize> {
        f.read_at(buf, at)
    }
    pub fn write(f: &std::fs::File, buf: &[u8], at: u64) -> std::io::Result<usize> {
        f.write_at(buf, at)
    }
}
#[cfg(windows)]
mod at {
    use std::os::windows::fs::FileExt;
    pub fn read(f: &std::fs::File, buf: &mut [u8], at: u64) -> std::io::Result<usize> {
        f.seek_read(buf, at)
    }
    pub fn write(f: &std::fs::File, buf: &[u8], at: u64) -> std::io::Result<usize> {
        f.seek_write(buf, at)
    }
}

/// A file as FFmpeg sees it, with a position of its own.
struct Cursor {
    file: Arc<File>,
    at: u64,
    len: u64,
    /// Why the file could not be read or written, once that happened.
    error: Option<std::io::Error>,
}

/// SAFETY for the three below: FFmpeg calls them with the `Cursor` given to [`Io::new`], which lives as
/// long as the context, from one thread at a time, and with `size` bytes at `buf`.
unsafe extern "C" fn on_read(cursor: *mut c_void, buf: *mut u8, size: c_int) -> c_int {
    // SAFETY: see above.
    let (c, buf) = unsafe { (&mut *cursor.cast::<Cursor>(), std::slice::from_raw_parts_mut(buf, size.max(0) as usize)) };
    loop {
        return match at::read(&c.file, buf, c.at) {
            Ok(0) if c.at < c.len => {
                c.error = Some(std::io::ErrorKind::UnexpectedEof.into());
                IO_FAILED
            }
            Ok(0) => END_OF_FILE,
            Ok(n) => {
                c.at += n as u64;
                n as c_int
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            // Windows reports the end this way for some kinds of handle.
            Err(_) if c.at >= c.len => END_OF_FILE,
            Err(e) => {
                c.error = Some(e);
                IO_FAILED
            }
        };
    }
}

unsafe extern "C" fn on_write(cursor: *mut c_void, buf: *const u8, size: c_int) -> c_int {
    // SAFETY: see above.
    let (c, buf) = unsafe { (&mut *cursor.cast::<Cursor>(), std::slice::from_raw_parts(buf, size.max(0) as usize)) };
    let mut left = buf;
    while !left.is_empty() {
        match at::write(&c.file, left, c.at) {
            Ok(n) if n > 0 => {
                c.at += n as u64;
                c.len = c.len.max(c.at);
                left = &left[n..];
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            other => {
                c.error = Some(other.err().unwrap_or_else(|| std::io::ErrorKind::WriteZero.into()));
                return IO_FAILED;
            }
        }
    }
    size
}

unsafe extern "C" fn on_seek(cursor: *mut c_void, offset: i64, whence: c_int) -> i64 {
    // SAFETY: see above.
    let c = unsafe { &mut *cursor.cast::<Cursor>() };
    let to = match (whence as u32) & !AVSEEK_FORCE {
        AVSEEK_SIZE => return c.len as i64,
        0 => Some(offset),
        1 => (c.at as i64).checked_add(offset),
        2 => (c.len as i64).checked_add(offset),
        _ => None,
    };
    match to {
        Some(to) if to >= 0 => {
            c.at = to as u64;
            to
        }
        _ => NOT_ALLOWED.into(),
    }
}

/// FFmpeg's side of an open file.
pub struct Io {
    pub ctx: *mut AVIOContext,
    cursor: *mut Cursor,
}

impl Io {
    pub fn new(file: Arc<File>, write: bool) -> Result<Io, PortError> {
        let len = file.metadata().map_err(|e| engine(format!("the size of the file: {e}")))?.len();
        let cursor = Box::into_raw(Box::new(Cursor { file, at: 0, len, error: None }));
        // SAFETY: the buffer comes from FFmpeg's own allocator, as it demands. `drop` frees both.
        let ctx = unsafe {
            let buffer = av_malloc(BUFFER).cast::<u8>();
            let (read, put) = if write { (None, Some(on_write as _)) } else { (Some(on_read as _), None) };
            if buffer.is_null() {
                null_mut()
            } else {
                avio_alloc_context(buffer, BUFFER as c_int, write.into(), cursor.cast(), read, put, Some(on_seek))
            }
        };
        let io = Io { ctx, cursor };
        if ctx.is_null() { Err(PortError::ResourceLimit("no memory to open the file".into())) } else { Ok(io) }
    }

    /// Bytes in the file.
    pub fn len(&self) -> u64 {
        // SAFETY: it lives until `drop`, and FFmpeg is not running.
        unsafe { (*self.cursor).len }
    }

    /// Whether this is a Matroska file that is shorter than it says, such as a copy that was not finished.
    /// Everything in one is in its "segment" (RFC 9559, 5.1). One that is still being recorded does not say.
    fn ends_in_segment(&self) -> bool {
        // SAFETY: as in `len`.
        let c = unsafe { &*self.cursor };
        let mut at = 0u64;
        // The header, the segment, and perhaps a filler or two between them.
        for _ in 0..8 {
            let mut head = [0; 12];
            let Ok(got) = at::read(&c.file, &mut head, at) else { return false };
            let Some((id, size, len)) = element(&head[..got]) else { return false };
            let end = size.and_then(|s| at.checked_add(len + s));
            match end {
                _ if id == SEGMENT => return end.is_some_and(|e| e > c.len),
                Some(end) => at = end,
                None => return false,
            }
        }
        false
    }

    /// Why reading or writing failed, if it did.
    pub fn error(&self) -> Option<String> {
        // SAFETY: as above.
        unsafe { (*self.cursor).error.as_ref().map(|e| e.to_string()) }
    }
}

const SEGMENT: u32 = 0x1853_8067;

/// The head of an element of a Matroska file (EBML, RFC 8794, 4 to 6): what it is, how many bytes come
/// after the head if it says so, and how many the head has.
fn element(b: &[u8]) -> Option<(u32, Option<u64>, u64)> {
    let id_len = b.first()?.leading_zeros() as usize + 1;
    let id = b.get(..id_len).filter(|_| id_len <= 4)?.iter().fold(0, |n, b| n << 8 | u32::from(*b));
    let size_len = b.get(id_len)?.leading_zeros() as usize + 1;
    let bytes = b.get(id_len..id_len + size_len).filter(|_| size_len <= 8)?;
    let mask = (1u64 << (7 * size_len)) - 1;
    let size = bytes.iter().fold(0, |n, b| n << 8 | u64::from(*b)) & mask;
    // All ones: it is not known.
    Some((id, (size != mask).then_some(size), (id_len + size_len) as u64))
}

impl Drop for Io {
    fn drop(&mut self) {
        // SAFETY: both were made in `new` and nothing uses them any more: whoever holds an `Io` closes
        // the format context first.
        unsafe {
            if !self.ctx.is_null() {
                av_freep((&raw mut (*self.ctx).buffer).cast());
                avio_context_free(&mut self.ctx);
            }
            drop(Box::from_raw(self.cursor));
        }
    }
}

/// Some files name others. Nothing but the granted file is ever opened.
unsafe extern "C" fn refuse_open(
    _: *mut AVFormatContext,
    _: *mut *mut AVIOContext,
    _: *const std::ffi::c_char,
    _: c_int,
    _: *mut *mut AVDictionary,
) -> c_int {
    NOT_ALLOWED
}

macro_rules! owned {
    ($name:ident, $c:ident, $alloc:ident, $free:ident) => {
        pub struct $name(pub *mut $c);
        // SAFETY: FFmpeg ties none of these to a thread.
        unsafe impl Send for $name {}
        impl $name {
            pub fn new() -> Result<$name, PortError> {
                // SAFETY: plain allocation, freed in `drop`.
                let p = unsafe { $alloc() };
                if p.is_null() { Err(PortError::ResourceLimit("no memory".into())) } else { Ok($name(p)) }
            }
        }
        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: allocated in `new` and freed once.
                unsafe { $free(&mut self.0) }
            }
        }
    };
}

owned!(Packet, AVPacket, av_packet_alloc, av_packet_free);
owned!(Frame, AVFrame, av_frame_alloc, av_frame_free);
// SAFETY: a frame is only written while one thread owns it.
unsafe impl Sync for Frame {}

/// A decoder or an encoder.
pub struct Codec(pub *mut AVCodecContext);
// SAFETY: FFmpeg does not tie it to a thread.
unsafe impl Send for Codec {}

impl Drop for Codec {
    fn drop(&mut self) {
        // SAFETY: made by `avcodec_alloc_context3` and freed once.
        unsafe { avcodec_free_context(&mut self.0) }
    }
}

/// A track of a file, and how its time stamps are to be read.
#[derive(Clone, Debug)]
pub struct Track {
    pub index: usize,
    /// A tick is `num / den` seconds.
    pub num: u32,
    pub den: u32,
    /// The tick that is time 0.
    pub origin: i64,
    /// Where the file says the track ends, in ticks from time 0.
    pub end: Option<i64>,
}

impl Track {
    pub fn seconds(&self, ticks: i64) -> Seconds {
        Seconds::of(ticks, Rate::new(self.den, self.num))
    }

    /// Whole parts of a tick up to `t`, with `parts` of them in a tick. `None` past what files can hold.
    pub fn ticks(&self, t: Seconds, parts: u32) -> Option<i64> {
        let far = Seconds::of(1 << 30, Rate::new(1, 1));
        let den = self.den.checked_mul(parts)?;
        (t < far && t > Seconds::of(-(1 << 30), Rate::new(1, 1))).then(|| t.steps(den).0.div_euclid(self.num.into()))
    }

    fn time(&self, ticks: i64) -> Time {
        if self.den <= MAX_RATE && self.num <= MAX_RATE && ticks.unsigned_abs() <= MAX_TIME as u64 {
            return Time::new(ticks, Rate::new(self.den, self.num));
        }
        Time::new((self.seconds(ticks).as_f64() * 90_000.0) as i64, Rate::new(90_000, 1))
    }
}

#[derive(Clone, Debug)]
pub struct VideoTrack {
    pub track: Track,
    /// As shown: after the shape of the pixels and the turn.
    pub size: (u32, u32),
    /// Quarter turns clockwise.
    pub turns: u8,
    /// Bytes of one decoded picture.
    pub bytes: u64,
    /// Ticks from one picture to the next, about.
    pub period: i64,
    /// The file rounds its time stamps: a period is not a whole number of ticks.
    pub rounded: bool,
}

#[derive(Clone, Debug)]
pub struct SoundTrack {
    pub track: Track,
    pub rate: u32,
    /// Ticks to decode and drop after a jump, before the sound is right.
    pub lead: i64,
}

/// An open file. Each [`Input`] of it reads by itself.
pub struct Media {
    file: Arc<File>,
    /// Bytes in it when it was opened.
    len: u64,
    pub info: SourceInfo,
    pub video: Option<VideoTrack>,
    pub sound: Option<SoundTrack>,
}

impl Media {
    pub fn open(file: File) -> Result<Media, PortError> {
        let file = Arc::new(file);
        let input = Input::open(&file)?;
        let (video, sound) = (input.pick(AVMEDIA_TYPE_VIDEO)?, input.pick(AVMEDIA_TYPE_AUDIO)?);
        if video.is_none() && sound.is_none() {
            return Err(engine("there are no pictures and no sound in it"));
        }
        let video = video.map(|i| input.video(i)).transpose()?;
        let sound = sound.map(|i| input.sound(i)).transpose()?;
        let info = SourceInfo { video: video.as_ref().map(|v| v.1.clone()), sound: sound.as_ref().map(|s| s.1.clone()) };
        Ok(Media { file, len: input.io.len(), info, video: video.map(|v| v.0), sound: sound.map(|s| s.0) })
    }

    /// Reads the packets of one track.
    pub fn input(&self, track: &Track) -> Result<Input, PortError> {
        let input = Input::open(&self.file)?;
        if input.io.len() < self.len {
            return Err(engine("the file is shorter than it was"));
        }
        for i in 0..input.streams() {
            if i != track.index {
                // SAFETY: `i` is below the number of streams.
                unsafe { (*input.stream(i)).discard = AVDISCARD_ALL };
            }
        }
        if track.index >= input.streams() { Err(engine("the file has changed")) } else { Ok(input) }
    }
}

pub enum Read {
    Packet,
    End,
}

pub struct Input {
    fmt: *mut AVFormatContext,
    io: Io,
    /// It ended because nothing more could be made of what is in the file.
    gave_up: bool,
}

fn readable(io: &Io) -> Result<(), PortError> {
    io.error().map_or(Ok(()), |e| Err(engine(format!("the file cannot be read: {e}"))))
}

// SAFETY: FFmpeg does not tie it to a thread, and it is used by one at a time.
unsafe impl Send for Input {}

impl Input {
    fn open(file: &Arc<File>) -> Result<Input, PortError> {
        let io = Io::new(file.clone(), false)?;
        // SAFETY: the context is ours until `avformat_open_input`, which frees it when it fails. `io`
        // outlives it: `Input::drop` closes the context first.
        let fmt = unsafe {
            let mut fmt = avformat_alloc_context();
            if fmt.is_null() {
                return Err(PortError::ResourceLimit("no memory to open the file".into()));
            }
            (*fmt).pb = io.ctx;
            (*fmt).flags |= AVFMT_FLAG_CUSTOM_IO as c_int;
            (*fmt).io_open = Some(refuse_open);
            let code = avformat_open_input(&mut fmt, null(), null(), null_mut());
            if code < 0 {
                readable(&io)?;
            }
            check(code, "it is not a media file")?;
            fmt
        };
        let input = Input { fmt, io, gave_up: false };
        // SAFETY: the context is open.
        let code = unsafe { avformat_find_stream_info(fmt, null_mut()) };
        input.readable()?;
        check(code, "cannot tell what is in it")?;
        Ok(input)
    }

    /// An error if the file itself could not be read. FFmpeg often takes that for the end of the file, and
    /// what it knows of its place is then wrong for good: such an input must not be used again.
    pub fn readable(&self) -> Result<(), PortError> {
        readable(&self.io)
    }

    fn streams(&self) -> usize {
        // SAFETY: the context is open.
        unsafe { (*self.fmt).nb_streams as usize }
    }

    pub fn stream(&self, i: usize) -> *mut AVStream {
        assert!(i < self.streams());
        // SAFETY: checked.
        unsafe { *(*self.fmt).streams.add(i) }
    }

    /// The first track of a kind, or the first one marked as default.
    fn pick(&self, kind: AVMediaType) -> Result<Option<usize>, PortError> {
        // SAFETY: every stream has parameters, and the index is in range.
        let all: Vec<_> = (0..self.streams())
            .map(|i| (i, unsafe { &*self.stream(i) }))
            .filter(|(_, s)| unsafe { (*s.codecpar).codec_type } == kind)
            // The cover of an album is not a film.
            .filter(|(_, s)| s.disposition as u32 & AV_DISPOSITION_ATTACHED_PIC == 0)
            .collect();
        let chosen = all.iter().find(|(_, s)| s.disposition as u32 & AV_DISPOSITION_DEFAULT != 0).or(all.first());
        let Some(&(i, s)) = chosen else { return Ok(None) };
        // SAFETY: as above; the name is a constant of FFmpeg.
        unsafe {
            let id = (*s.codecpar).codec_id;
            if avcodec_find_decoder(id).is_null() {
                let name = CStr::from_ptr(avcodec_get_name(id)).to_string_lossy();
                return Err(PortError::Unsupported(format!("files with {name} in them")));
            }
        }
        Ok(Some(i))
    }

    fn track(&self, index: usize) -> Result<Track, PortError> {
        // SAFETY: the index comes from `pick`, and an open file has a format.
        let (s, name, start) = unsafe {
            let name = CStr::from_ptr((*(*self.fmt).iformat).name).to_string_lossy();
            (&*self.stream(index), name, (*self.fmt).start_time)
        };
        let tb = s.time_base;
        let (Ok(num @ 1..), Ok(den @ 1..)) = (u32::try_from(tb.num), u32::try_from(tb.den)) else {
            return Err(engine("the file has no time base"));
        };
        // These two have a clock that starts at 0. In the others the first time stamp can be anything,
        // and the file starts there.
        let from_zero = name.contains("mov") || name.contains("matroska");
        let origin = if from_zero || start == NO_TIME {
            0
        } else {
            // SAFETY: plain arithmetic.
            unsafe { av_rescale_q(start, AVRational { num: 1, den: AV_TIME_BASE as c_int }, tb) }
        };
        let begin = if s.start_time == NO_TIME { origin } else { s.start_time };
        // Otherwise FFmpeg takes it from the last time stamps it finds, and leaves out what comes with them.
        // SAFETY: the context is open.
        let told = unsafe { (*self.fmt).duration_estimation_method } == AVFMT_DURATION_FROM_STREAM;
        let own = (told && s.duration != NO_TIME && s.duration > 0).then(|| begin.saturating_add(s.duration).saturating_sub(origin));
        let track = Track { index, num, den, origin, end: own };
        // Matroska gives one length for all tracks, and a track may well be shorter. But if a part of the
        // file is missing, the tracks do not end where they stop.
        let cut = own.is_none() && told && name.contains("matroska") && self.io.ends_in_segment();
        let end = own.or_else(|| cut.then(|| self.length(&track)).filter(|l| *l > 0));
        Ok(Track { end, ..track })
    }

    /// Where a track has to go on to. Past its last picture or sound something is missing.
    pub fn end(&self, track: &Track) -> Option<i64> {
        track.end.or_else(|| self.gave_up.then(|| self.length(track)))
    }

    /// Where a track ends, in ticks: what the file says of it, or else of all of it.
    fn length(&self, track: &Track) -> i64 {
        track.end.unwrap_or_else(|| {
            // SAFETY: the context is open; plain arithmetic.
            let (all, tb) = unsafe { ((*self.fmt).duration, (*self.stream(track.index)).time_base) };
            // SAFETY: as above.
            if all == NO_TIME { 0 } else { unsafe { av_rescale_q(all, AVRational { num: 1, den: AV_TIME_BASE as c_int }, tb) } }
        })
    }

    fn video(&self, index: usize) -> Result<(VideoTrack, VideoInfo), PortError> {
        let track = self.track(index)?;
        let s = self.stream(index);
        // SAFETY: the stream belongs to the open context, and so do its parameters.
        let (par, average, sar, turn) = unsafe {
            let par = &*(*s).codecpar;
            let matrix = av_packet_side_data_get(par.coded_side_data, par.nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX);
            let whole = !matrix.is_null() && (*matrix).size >= 36;
            let turn = if whole { av_display_rotation_get((*matrix).data.cast()) } else { 0.0 };
            (par, (*s).avg_frame_rate, av_guess_sample_aspect_ratio(self.fmt, s, null_mut()), turn)
        };
        let (Ok(w @ 1..), Ok(h @ 1..)) = (u32::try_from(par.width), u32::try_from(par.height)) else {
            return Err(engine("the pictures have no size"));
        };
        // FFmpeg counts degrees against the clock. An odd angle goes to the nearest quarter.
        let turns = if turn.is_finite() { ((-turn / 90.0).round() as i64).rem_euclid(4) as u8 } else { 0 };
        let wide = if sar.num > 0 && sar.den > 0 {
            ((u64::from(w) * sar.num as u64 + sar.den as u64 / 2) / sar.den as u64).clamp(1, 1 << 20) as u32
        } else {
            w
        };
        let size = if turns % 2 == 1 { (h, wide) } else { (wide, h) };
        let rate = self.even_rate(&track, average);
        let period = if average.num > 0 && average.den > 0 {
            (f64::from(average.den) / f64::from(average.num) * f64::from(track.den) / f64::from(track.num)).round() as i64
        } else {
            i64::from(track.den / track.num / 25)
        };
        let rounded =
            rate.is_some_and(|r| !(u128::from(r.den) * u128::from(track.den)).is_multiple_of(u128::from(r.num) * u128::from(track.num)));
        let full = par.color_range == AVCOL_RANGE_JPEG;
        // SAFETY: plain arithmetic. It is negative for a format that is not known yet.
        let bytes = match unsafe { av_image_get_buffer_size(par.format, par.width, par.height, 1) } {
            n @ 1.. => n as u64,
            _ => u64::from(w) * u64::from(h) * 3 / 2,
        };
        let info = VideoInfo {
            width: size.0,
            height: size.1,
            rate,
            duration: track.time(self.length(&track)),
            colour: [par.color_primaries as u8, par.color_trc as u8, par.color_space as u8, full.into()],
        };
        Ok((VideoTrack { track, size, turns, bytes, period: period.max(1), rounded }, info))
    }

    /// The rate of the pictures if they are evenly spaced.
    fn even_rate(&self, track: &Track, average: AVRational) -> Option<Rate> {
        let s = self.stream(track.index);
        let rate = |num: i64, den: i64| {
            let (mut n, mut d) = (0, 0);
            // SAFETY: plain arithmetic into two locals.
            unsafe { av_reduce(&mut n, &mut d, num, den, MAX_RATE.into()) };
            (n > 0 && d > 0).then(|| Rate::new(n as u32, d as u32))
        };
        // Some formats have a list of all pictures, in the order they are stored.
        // SAFETY: the entries are read while the context is open and nothing changes them.
        let times: Vec<i64> = unsafe {
            let count = avformat_index_get_entries_count(s);
            if count > 1 && i64::from(count) == (*s).nb_frames {
                (0..count).map(|i| avformat_index_get_entry(s, i)).filter(|e| !e.is_null()).map(|e| (*e).timestamp).collect()
            } else {
                vec![]
            }
        };
        let steps = times.windows(2).map(|w| w[1].saturating_sub(w[0]));
        match (steps.clone().min(), steps.max()) {
            (Some(a), Some(b)) if a == b && a > 0 => rate(track.den.into(), i64::from(track.num) * a),
            // Rounded to ticks.
            (Some(a), Some(b)) if a > 0 && b - a == 1 => rate(average.num.into(), average.den.into()),
            (Some(_), Some(_)) => None,
            _ => {
                // SAFETY: as above.
                let least = unsafe { (*s).r_frame_rate };
                let same = i64::from(least.num) * i64::from(average.den) == i64::from(average.num) * i64::from(least.den);
                if same { rate(average.num.into(), average.den.into()) } else { None }
            }
        }
    }

    fn sound(&self, index: usize) -> Result<(SoundTrack, SoundInfo), PortError> {
        let track = self.track(index)?;
        // SAFETY: the stream belongs to the open context, and so do its parameters.
        let par = unsafe { &*(*self.stream(index)).codecpar };
        let (Ok(rate @ 1..), Ok(channels @ 1..)) = (u32::try_from(par.sample_rate), u16::try_from(par.ch_layout.nb_channels)) else {
            return Err(engine("the sound has no sample rate or no channels"));
        };
        // SAFETY: looks up a constant.
        let plain = unsafe { av_get_exact_bits_per_sample(par.codec_id) } > 0;
        // A packet of AAC needs the one before it, and MP3 up to ten. Opus asks for 80 ms.
        let lead = if plain { 0 } else { (i64::from(track.den) * 3 / 10 / i64::from(track.num)).max(1) };
        let info = SoundInfo { sample_rate: rate, channels, duration: track.time(self.length(&track)) };
        Ok((SoundTrack { track, rate, lead }, info))
    }

    /// A decoder for a track. `threads`: how many pictures it may work on at once.
    pub fn decoder(&self, track: &Track, threads: usize) -> Result<Codec, PortError> {
        // SAFETY: the context is made and freed here or by `Codec`, and the parameters belong to the file.
        unsafe {
            let par = (*self.stream(track.index)).codecpar;
            let codec = avcodec_find_decoder((*par).codec_id);
            let dec = Codec(avcodec_alloc_context3(codec));
            if dec.0.is_null() {
                return Err(PortError::ResourceLimit("no memory for a decoder".into()));
            }
            check(avcodec_parameters_to_context(dec.0, par), "the decoder")?;
            let c = &mut *dec.0;
            c.pkt_timebase = (*self.stream(track.index)).time_base;
            c.max_pixels = MAX_PIXELS;
            c.thread_count = threads as c_int;
            c.err_recognition = STRICT as c_int;
            // Decoders say only in this mode that a picture had to be patched up. It is then not used.
            c.error_concealment = (FF_EC_GUESS_MVS | FF_EC_DEBLOCK) as c_int;
            check(avcodec_open2(dec.0, codec, null_mut()), "the decoder does not start")?;
            Ok(dec)
        }
    }

    /// The next packet of a track.
    pub fn read(&mut self, packet: &mut Packet, track: &Track) -> Result<Read, PortError> {
        // Damage in a file can make single reads fail. After this many in a row nothing more will come.
        let mut failed = 0;
        loop {
            // SAFETY: both are valid, and `av_read_frame` wants the packet empty.
            let code = unsafe {
                av_packet_unref(packet.0);
                av_read_frame(self.fmt, packet.0)
            };
            // Whatever the code says: a packet can be cut off by it, and the end can be no end.
            self.readable()?;
            if code >= 0 {
                // SAFETY: it holds a packet now.
                if unsafe { (*packet.0).stream_index } == track.index as c_int {
                    return Ok(Read::Packet);
                }
                continue;
            }
            failed += 1;
            if code == END_OF_FILE || failed > 100 {
                self.gave_up = code != END_OF_FILE;
                return Ok(Read::End);
            }
        }
    }

    /// Goes to the key picture at or before a time stamp, by the file's own reckoning.
    pub fn seek(&mut self, track: &Track, ticks: i64) -> bool {
        self.gave_up = false;
        let to = ticks.saturating_add(track.origin);
        // SAFETY: the context is open.
        unsafe {
            if av_seek_frame(self.fmt, track.index as c_int, to, AVSEEK_FLAG_BACKWARD as c_int) >= 0 {
                return true;
            }
            // There is nothing that early. It must not go on from where it was.
            if av_seek_frame(self.fmt, track.index as c_int, to, 0) < 0 {
                av_seek_frame(self.fmt, -1, 0, AVSEEK_FLAG_BYTE as c_int);
            }
        }
        false
    }

    /// The time stamp of the last key picture up to `ticks` that the file's index knows.
    pub fn key_before(&self, track: &Track, ticks: i64) -> Option<i64> {
        // SAFETY: the stream is open, and the entry is read at once.
        unsafe {
            let e = avformat_index_get_entry_from_timestamp(
                self.stream(track.index),
                ticks.saturating_add(track.origin),
                AVSEEK_FLAG_BACKWARD as c_int,
            );
            (!e.is_null()).then(|| (*e).timestamp.saturating_sub(track.origin))
        }
    }

    /// Whether this is a key picture of H.264 after which pictures may still name ones from before it.
    pub fn leans_back(&self, track: &Track, packet: &Packet) -> bool {
        self.idr(track, packet) == Some(false)
    }

    /// Whether nothing stored after this key picture needs anything from before it, for sure.
    pub fn starts_fresh(&self, track: &Track, packet: &Packet) -> bool {
        self.idr(track, packet) == Some(true)
    }

    /// Whether a key picture of H.264 is a full fresh start. `None` for other codecs.
    fn idr(&self, track: &Track, packet: &Packet) -> Option<bool> {
        // SAFETY: the stream is open and the packet full, and both hold as many bytes as they say.
        let (codec, extra, data) = unsafe {
            let (par, p) = (&*(*self.stream(track.index)).codecpar, &*packet.0);
            let bytes =
                |at: *const u8, len: c_int| if at.is_null() { &[][..] } else { std::slice::from_raw_parts(at, len.max(0) as usize) };
            (par.codec_id, bytes(par.extradata, par.extradata_size), bytes(p.data, p.size))
        };
        (codec == AV_CODEC_ID_H264).then(|| has_idr(extra, data))
    }

    /// The file ends before something its index names.
    pub fn cut_short(&self, track: &Track) -> bool {
        let s = self.stream(track.index);
        // SAFETY: as above.
        unsafe {
            let last = avformat_index_get_entries_count(s) - 1;
            let e = if last < 0 { null() } else { avformat_index_get_entry(s, last) };
            !e.is_null() && (*e).pos.saturating_add((*e).size().into()) > self.io.len() as i64
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        // SAFETY: opened in `open` and closed once, before `io` goes.
        unsafe { avformat_close_input(&mut self.fmt) }
    }
}

/// What decoders take for an error. The first also stops at slips that do no harm by themselves, but
/// they are the only sign of most damage.
pub const STRICT: u32 = LOOSE | AV_EF_EXPLODE;
pub const LOOSE: u32 = AV_EF_CRCCHECK | AV_EF_BITSTREAM | AV_EF_BUFFER;

/// Looks for a unit of type 5 (IDR, ITU-T H.264 table 7-1) in a picture. In MP4 files each unit has its
/// length in front, elsewhere they start with 0, 0, 1.
fn has_idr(extra: &[u8], data: &[u8]) -> bool {
    let idr = |unit: Option<&u8>| unit.is_some_and(|u| u & 31 == 5);
    if extra.first() != Some(&1) {
        return data.windows(4).any(|w| w[..3] == [0, 0, 1] && idr(w.last()));
    }
    let size = usize::from(extra.get(4).map_or(3, |b| b & 3)) + 1;
    let mut left = data;
    while let Some((len, rest)) = left.split_at_checked(size) {
        if idr(rest.first()) {
            return true;
        }
        let len = len.iter().fold(0, |n, b| n << 8 | usize::from(*b));
        left = rest.get(len..).unwrap_or(&[]);
    }
    false
}

/// FFmpeg's messages go nowhere: they would repeat for each picture of a damaged file. What matters is in
/// the answers.
pub fn quiet() {
    // SAFETY: sets a number.
    unsafe { av_log_set_level(AV_LOG_QUIET) }
}

pub fn version() -> String {
    // SAFETY: a constant of FFmpeg.
    unsafe { CStr::from_ptr(av_version_info()) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads_of_matroska_elements() {
        assert_eq!(element(&[0x1a, 0x45, 0xdf, 0xa3, 0xa3, 0x42]), Some((0x1a45_dfa3, Some(0x23), 5)));
        let long = [0x18, 0x53, 0x80, 0x67, 0x01, 0, 0, 0, 0, 0, 0xb9, 0x3d];
        assert_eq!(element(&long), Some((SEGMENT, Some(0xb93d), 12)));
        let open = [0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        assert_eq!(element(&open), Some((SEGMENT, None, 12)));
        assert_eq!(element(&[0xec, 0x82, 0]), Some((0xec, Some(2), 2)));
        for bad in [&[][..], &[0x1a, 0x45], &[0, 1, 2], &[0xec], &[0xec, 0x40], &[0xec, 0, 1]] {
            assert_eq!(element(bad), None);
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("closed");
        std::fs::write(&path, [1; 100]).unwrap();
        // Open for writing only.
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let error = Media::open(file).err().unwrap().to_string();
        assert!(error.contains("the file cannot be read"), "{error}");
    }

    #[test]
    fn full_fresh_starts_are_found() {
        let avcc = [1, 100, 0, 30, 0xff];
        assert!(has_idr(&avcc, &[0, 0, 0, 2, 6, 5, 0, 0, 0, 1, 0x65]));
        assert!(!has_idr(&avcc, &[0, 0, 0, 2, 6, 5, 0, 0, 0, 1, 0x41]));
        assert!(!has_idr(&avcc, &[0xff, 0xff, 0xff, 0xff, 0x61]));
        assert!(has_idr(&[], &[0, 0, 0, 1, 9, 16, 0, 0, 1, 0x65, 0]));
        assert!(!has_idr(&[], &[0, 0, 0, 1, 9, 16, 0, 0, 1, 0x61, 0]));
    }
}
