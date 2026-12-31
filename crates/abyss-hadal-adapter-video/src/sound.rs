// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sound of a file at any moment, for a timeline of any sample rate.
//!
//! Decoded sound is kept as stereo at the file's own rate. What a timeline needs between two samples is
//! worked out from the samples around it, each time from scratch. So it does not matter in which pieces
//! or in which order sound is asked for: the same moment always sounds the same.
#![allow(unsafe_code)]

use crate::media::{Codec, Frame, Input, Media, Packet, Read, SoundTrack, Stop, check, engine, reason};
use crate::sys::*;
use abyss_hadal_port_video::{Rate, Seconds};
use port_harness::PortError;
use std::collections::VecDeque;
use std::ptr::null_mut;

pub type Stereo = [f32; 2];

/// Samples of the file on each side of a moment that go into it, where the rates are the same.
const WING: usize = 16;
/// Entries of the weight table for each sample.
const FINE: usize = 256;

struct Resampler(*mut SwrContext);
// SAFETY: FFmpeg does not tie it to a thread.
unsafe impl Send for Resampler {}
impl Drop for Resampler {
    fn drop(&mut self) {
        // SAFETY: made by `swr_alloc_set_opts2` and freed once.
        unsafe { swr_free(&mut self.0) }
    }
}

pub struct Sound {
    input: Input,
    track: SoundTrack,
    dec: Codec,
    packet: Packet,
    pending: bool,
    /// To stereo, and what it was made for: format, channels, rate.
    convert: Option<(Resampler, (i32, i32, i32))>,
    samples: VecDeque<Stereo>,
    /// The number of the first of `samples`, counted from time 0 of the file.
    first: i64,
    /// Decoding has started and `first` is known.
    placed: bool,
    /// Samples before this are not right yet after a jump.
    right_from: i64,
    /// Stretches that could not be decoded.
    damaged: Vec<(i64, i64, String)>,
    ended: bool,
    /// It no longer stands at the start of the file, though nothing is `placed` yet.
    moved: bool,
    /// The place of the last packet in the order of storage.
    stored: i64,
    /// Where time stamps are coarser than samples: how many samples each piece has, and the number of the
    /// first sample of any piece. It places what comes after a jump exactly.
    grid: Option<(i64, i64)>,
    weights: Weights,
}

/// How much each sample around a moment counts: a sinc, faded out by a Kaiser window.
struct Weights {
    table: Vec<f32>,
    wing: usize,
    /// The timeline's rate it is for.
    rate: u32,
}

impl Weights {
    fn new(file: u32, timeline: u32) -> Weights {
        // For a lower rate on the timeline, tones it cannot hold have to go.
        let ratio = (f64::from(timeline) / f64::from(file)).min(1.0);
        let wing = (WING as f64 / ratio).ceil() as usize;
        let cut = ratio * 0.95;
        // The modified Bessel function of order 0.
        let bessel = |x: f64| {
            (1..30)
                .fold((1.0, 1.0), |(sum, term), k| {
                    let t: f64 = term * (x / 2.0 / f64::from(k)).powi(2);
                    (sum + t, t)
                })
                .0
        };
        let table = (0..=wing * FINE + 1)
            .map(|i| {
                let x = i as f64 / FINE as f64;
                let edge = (1.0 - (x / wing as f64).powi(2)).max(0.0).sqrt();
                let a = std::f64::consts::PI * x * cut;
                let sinc = if a == 0.0 { 1.0 } else { a.sin() / a };
                (sinc * bessel(8.0 * edge) / bessel(8.0)) as f32
            })
            .collect();
        Weights { table, wing, rate: timeline }
    }

    fn at(&self, distance: f64) -> f32 {
        let x = distance.abs() * FINE as f64;
        let i = (x as usize).min(self.table.len() - 2);
        let part = (x - i as f64) as f32;
        self.table[i] + (self.table[i + 1] - self.table[i]) * part.min(1.0)
    }
}

impl Sound {
    pub fn open(media: &Media) -> Result<Sound, PortError> {
        let track = media.sound.clone().ok_or_else(|| engine("there is no sound"))?;
        let input = media.input(&track.track)?;
        let dec = input.decoder(&track.track, 1)?;
        let weights = Weights::new(track.rate, track.rate);
        let mut sound = Sound {
            input,
            track,
            dec,
            packet: Packet::new()?,
            pending: false,
            convert: None,
            samples: VecDeque::new(),
            first: 0,
            placed: false,
            right_from: i64::MIN,
            damaged: vec![],
            ended: false,
            moved: false,
            stored: i64::MIN,
            grid: None,
            weights,
        };
        sound.find_grid()?;
        Ok(sound)
    }

    fn find_grid(&mut self) -> Result<(), PortError> {
        if self.sample(1) <= 1 {
            return Ok(());
        }
        // The first pieces may be shorter, because encoders put something before the sound.
        let mut sizes = [0, 1, 2];
        while !self.ended && self.stored < self.ticks(self.track.rate.into()) {
            let before = self.end();
            self.step()?;
            if self.end() == before {
                continue;
            }
            sizes = [sizes[1], sizes[2], self.end() - before];
            if sizes[0] == sizes[1] && sizes[1] == sizes[2] {
                self.grid = Some((sizes[0], before));
                break;
            }
        }
        Ok(())
    }

    /// The place of a piece whose rounded time stamp says `at`.
    fn on_grid(&self, at: i64) -> i64 {
        let Some((size, first)) = self.grid else { return at };
        let exact = first + (at - first + size / 2).div_euclid(size) * size;
        if (exact - at).abs() <= self.sample(1) { exact } else { at }
    }

    /// The file could not be read, so this is of no use any more.
    pub fn broken(&self) -> bool {
        self.input.readable().is_err()
    }

    pub fn window(&self) -> (f64, f64) {
        let rate = f64::from(self.track.rate);
        (self.first as f64 / rate, self.end() as f64 / rate)
    }

    /// The number after the last decoded sample.
    fn end(&self) -> i64 {
        self.first + self.samples.len() as i64
    }

    /// Where the file says its sound ends, in samples.
    fn declared(&self) -> Option<i64> {
        self.input.end(&self.track.track).map(|e| self.sample(e))
    }

    /// The sample at a time stamp. Files that round their time stamps are off by a part of one.
    fn sample(&self, ticks: i64) -> i64 {
        let t = &self.track.track;
        let n = i128::from(ticks) * i128::from(t.num) * i128::from(self.track.rate);
        (n + i128::from(t.den) / 2).div_euclid(i128::from(t.den)) as i64
    }

    fn ticks(&self, sample: i64) -> i64 {
        let t = &self.track.track;
        (i128::from(sample) * i128::from(t.den)).div_euclid(i128::from(t.num) * i128::from(self.track.rate)) as i64
    }

    /// Adds `out.len()` samples of a timeline of `rate` samples a second to `out`. The first is at `t` in
    /// the file. `weight` says how loud each is, by its number.
    pub fn add(&mut self, t: Seconds, rate: u32, out: &mut [Stereo], weight: impl Fn(usize) -> f32, stop: Stop) -> Result<(), PortError> {
        let own = self.track.rate;
        let far = Seconds::of(1 << 30, Rate::new(1, 1));
        if out.is_empty() || t >= far || t < Seconds::of(-(1 << 30), Rate::new(1, 1)) {
            return Ok(());
        }
        if self.weights.rate != rate {
            self.weights = Weights::new(own, rate);
        }
        // Whole samples of the file, and the part of one after them.
        let base = t.steps(own).0;
        let part = (t - Seconds::of(base, Rate::new(own, 1))).as_f64() * f64::from(own);
        let place = |i: usize| {
            let steps = i as u64 * u64::from(own);
            let x = part + (steps % u64::from(rate)) as f64 / f64::from(rate);
            let whole = x.floor();
            let (n, x) = (base + (steps / u64::from(rate)) as i64 + whole as i64, x - whole);
            if x > 1.0 - 1e-9 { (n + 1, 0.0) } else { (n, if x < 1e-9 { 0.0 } else { x }) }
        };
        let wing = self.weights.wing as i64;
        let (from, to) = (place(0).0.max(0), place(out.len() - 1).0 + 2);
        if to <= 0 || self.declared().is_some_and(|e| from >= e) {
            return Ok(());
        }
        self.load((from - wing).max(0), to + wing, stop)?;
        if let Some((_, _, why)) = self.damaged.iter().find(|(a, b, _)| *a < to - 1 && *b > from) {
            return Err(engine(why.clone()));
        }
        let end = self.declared().map_or(self.end(), |e| e.min(self.end()));
        let samples = self.samples.make_contiguous();
        let (low, high) = (self.first.max(0), end - 1);
        if high < low {
            return Ok(());
        }
        // Beside the sound of the file its first and last sample go on, so that its edges stay sharp.
        let get = |n: i64| samples[(n.clamp(low, high) - self.first) as usize];
        for (i, o) in out.iter_mut().enumerate() {
            let (n, x) = place(i);
            if n < low || n > high {
                continue;
            }
            let v = if x == 0.0 {
                get(n)
            } else {
                let (mut sum, mut all) = ([0f32; 2], 0f32);
                for k in 1 - wing..=wing {
                    let w = self.weights.at(k as f64 - x);
                    let s = get(n + k);
                    all += w;
                    sum = [sum[0] + w * s[0], sum[1] + w * s[1]];
                }
                sum.map(|v| v / all)
            };
            let w = weight(i);
            *o = [o[0] + w * v[0], o[1] + w * v[1]];
        }
        Ok(())
    }

    /// Decodes until the samples `from..to` are there, or the file ends.
    fn load(&mut self, from: i64, to: i64, stop: Stop) -> Result<(), PortError> {
        // A second behind, for the next piece and for a second look.
        let keep = i64::from(self.track.rate);
        if self.samples.len() as i64 > keep * 4 && from - keep > self.first {
            let old = (from - keep - self.first).min(self.samples.len() as i64);
            self.samples.drain(..old as usize);
            self.first += old;
            let first = self.first;
            self.damaged.retain(|d| d.1 > first);
        }
        let there = self.placed && from >= self.first.max(self.right_from);
        let near = from <= self.end() + keep * 2 || self.ended;
        let at_front = !self.placed && !self.moved && from <= keep;
        if !(there && near || at_front) {
            self.jump(from, stop)?;
        }
        while !self.ended && (!self.placed || self.end() < to) {
            if stop() {
                return Err(PortError::Cancelled);
            }
            self.step()?;
        }
        if self.ended
            && let Some(declared) = self.declared()
            // A tenth of a second: lengths include padding that decoders leave out.
            && declared - self.end() > keep / 10
            && !self.damaged.iter().any(|d| d.1 >= declared)
        {
            self.damaged.push((self.end(), declared, "the file ends before this".into()));
        }
        Ok(())
    }

    fn jump(&mut self, from: i64, stop: Stop) -> Result<(), PortError> {
        let want = self.ticks(from).saturating_sub(self.track.lead);
        let (mut to, mut back) = (want, self.track.lead.max(1));
        let mut last = None;
        self.moved = true;
        loop {
            // SAFETY: the decoder is open.
            unsafe { avcodec_flush_buffers(self.dec.0) };
            self.samples.clear();
            self.damaged.clear();
            (self.placed, self.pending, self.ended) = (false, false, false);
            if stop() {
                return Err(PortError::Cancelled);
            }
            let found = self.input.seek(&self.track.track, to);
            if !matches!(self.input.read(&mut self.packet, &self.track.track)?, Read::Packet) {
                if to < 0 {
                    self.ended = true;
                    self.placed = true;
                    self.first = 0;
                    self.right_from = i64::MIN;
                    return Ok(());
                }
                to = to.saturating_sub(back).min(to / 2 - 1);
                back = back.saturating_mul(2);
                continue;
            }
            let at = self.packet_time();
            let start = to < 0 && (!found || last.is_some_and(|l| at >= l));
            if at <= want || start {
                self.pending = true;
                self.stored = at;
                // At the start of the file nothing is missing before.
                let lead = if start || at <= 0 { 0 } else { self.track.lead };
                self.right_from = if lead == 0 { i64::MIN } else { self.sample(at.saturating_add(lead)) };
                return Ok(());
            }
            last = Some(at);
            to = at.min(to).saturating_sub(back);
            back = back.saturating_mul(2);
        }
    }

    fn packet_time(&self) -> i64 {
        // SAFETY: the packet is full.
        let (pts, dts) = unsafe { ((*self.packet.0).pts, (*self.packet.0).dts) };
        match (pts, dts) {
            (NO_TIME, NO_TIME) => self.stored.max(0),
            (NO_TIME, t) | (t, _) => t.saturating_sub(self.track.track.origin),
        }
    }

    fn step(&mut self) -> Result<(), PortError> {
        let packet = if std::mem::take(&mut self.pending) {
            true
        } else {
            matches!(self.input.read(&mut self.packet, &self.track.track)?, Read::Packet)
        };
        if !packet {
            // SAFETY: the decoder is open; no packet means there are no more.
            unsafe { avcodec_send_packet(self.dec.0, std::ptr::null()) };
            self.receive()?;
            self.ended = true;
            if !self.placed {
                (self.placed, self.first) = (true, 0);
            }
            return Ok(());
        }
        self.stored = self.packet_time();
        // SAFETY: the packet is full.
        let (cut, lasts) = unsafe { ((*self.packet.0).flags as u32 & AV_PKT_FLAG_CORRUPT != 0, (*self.packet.0).duration) };
        let at = self.sample(self.stored);
        let end = self.sample(self.stored.saturating_add(lasts.max(1)));
        if cut {
            return self.lose(at, end, "a piece of the sound is damaged or cut off".into());
        }
        // SAFETY: the decoder is open and the packet full.
        let code = unsafe { avcodec_send_packet(self.dec.0, self.packet.0) };
        if code < 0 {
            return self.lose(at, end, format!("a piece of the sound is damaged: {}", reason(code)));
        }
        match self.receive()? {
            Some(code) => self.lose(at, end, format!("a piece of the sound is damaged: {}", reason(code))),
            None => Ok(()),
        }
    }

    /// Notes that a piece is missing.
    fn lose(&mut self, from: i64, to: i64, why: String) -> Result<(), PortError> {
        if !self.placed {
            (self.placed, self.first) = (true, from);
        }
        self.damaged.push((from, to, why));
        self.fill(to);
        Ok(())
    }

    /// Silence up to a sample.
    fn fill(&mut self, to: i64) {
        // Time stamps can jump by any amount. A minute is more than one request can ask for.
        let gap = (to - self.end()).clamp(0, i64::from(self.track.rate) * 60);
        self.samples.extend(std::iter::repeat_n([0.0; 2], gap as usize));
    }

    /// Takes what the decoder has ready. `Some` is the error it ended with.
    fn receive(&mut self) -> Result<Option<i32>, PortError> {
        loop {
            let frame = Frame::new()?;
            // SAFETY: both are valid.
            let code = unsafe { avcodec_receive_frame(self.dec.0, frame.0) };
            if code == TRY_AGAIN || code == END_OF_FILE {
                return Ok(None);
            }
            if code < 0 {
                return Ok(Some(code));
            }
            self.take(&frame)?;
        }
    }

    fn take(&mut self, frame: &Frame) -> Result<(), PortError> {
        // SAFETY: the decoder filled it.
        let f = unsafe { &*frame.0 };
        let count = f.nb_samples.max(0) as usize;
        let own = f.sample_rate == self.track.rate as i32;
        if count == 0 || !own {
            return if own { Ok(()) } else { Err(PortError::Unsupported("sound that changes its sample rate".into())) };
        }
        let mut got = vec![[0f32; 2]; count];
        let kind = (f.format, f.ch_layout.nb_channels, f.sample_rate);
        let mono = f.ch_layout.nb_channels == 1;
        if self.convert.as_ref().is_none_or(|c| c.1 != kind) {
            // SAFETY: the layouts live through the call, and the result is freed by `Resampler`.
            let made = unsafe {
                let mut out: AVChannelLayout = std::mem::zeroed();
                av_channel_layout_default(&mut out, if mono { 1 } else { 2 });
                let mut from: AVChannelLayout = std::mem::zeroed();
                // Some files give the number of channels and not which is where.
                if f.ch_layout.order == AV_CHANNEL_ORDER_UNSPEC {
                    av_channel_layout_default(&mut from, f.ch_layout.nb_channels);
                } else {
                    check(av_channel_layout_copy(&mut from, &f.ch_layout), "the channels")?;
                }
                let mut swr = null_mut();
                let code = swr_alloc_set_opts2(
                    &mut swr,
                    &out,
                    AV_SAMPLE_FMT_FLT,
                    f.sample_rate,
                    &from,
                    f.format as _,
                    f.sample_rate,
                    0,
                    null_mut(),
                );
                let swr = Resampler(swr);
                av_channel_layout_uninit(&mut from);
                check(code, "the channels")?;
                check(swr_init(swr.0), "the channels")?;
                swr
            };
            self.convert = Some((made, kind));
        }
        if let Some((swr, _)) = &self.convert {
            // SAFETY: `got` holds `count` samples of two floats, and at most `count` of one or two are
            // written. `extended_data` has a pointer for each plane.
            let n = unsafe {
                let to = [got.as_mut_ptr().cast::<u8>()];
                check(swr_convert(swr.0, to.as_ptr(), count as i32, f.extended_data as *const *const u8, count as i32), "the channels")?
            };
            got.truncate(n as usize);
        }
        if mono {
            // They stand one after the other in the first half.
            let flat: Vec<f32> = got.as_flattened()[..got.len()].to_vec();
            got.iter_mut().zip(flat).for_each(|(g, v)| *g = [v; 2]);
        }
        let stamp = match f.best_effort_timestamp {
            NO_TIME => None,
            t => Some(self.sample(t.saturating_sub(self.track.track.origin))),
        };
        if !self.placed {
            self.first = self.on_grid(stamp.unwrap_or(0));
            self.placed = true;
        }
        // Pieces follow one another. Only a gap larger than any rounding is one.
        let slack = self.sample(1).max(i64::from(self.track.rate) / 500);
        let at = stamp.filter(|s| (s - self.end()).abs() > slack).unwrap_or(self.end());
        self.fill(at);
        let twice = (self.end() - at).max(0) as usize;
        self.samples.extend(got.into_iter().skip(twice));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Weighs a wave at moments between samples.
    fn off(file: u32, timeline: u32, tone: f64) -> f64 {
        let w = Weights::new(file, timeline);
        let wave = |n: f64| (std::f64::consts::TAU * tone * n / f64::from(file)).sin();
        (0..50)
            .map(|i| {
                let x = f64::from(i) / 50.0;
                let (mut sum, mut all) = (0.0, 0.0);
                for k in 1 - w.wing as i64..=w.wing as i64 {
                    let v = f64::from(w.at(k as f64 - x));
                    sum += v * wave(k as f64);
                    all += v;
                }
                (sum / all - wave(x)).abs()
            })
            .fold(0.0, f64::max)
    }

    #[test]
    fn tones_come_out_as_they_went_in() {
        for (file, timeline) in [(48_000, 48_000), (44_100, 48_000), (48_000, 44_100), (96_000, 48_000)] {
            for tone in [50.0, 1000.0, 10_000.0, 15_000.0] {
                let off = off(file, timeline, tone);
                assert!(off < 2e-3, "{tone} Hz from {file} to {timeline} is off by {off}");
            }
        }
    }

    #[test]
    fn a_cancelled_jump_leaves_no_silence() {
        use std::cell::Cell;
        crate::media::quiet();
        let film = abyss_hadal_port_video_conformance::films::film_called("one").file(false).bytes;
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, &film).unwrap();
        let media = Media::open(file).unwrap();
        let at = |s: &mut Sound, tenth: i64, stop: Stop| {
            let mut out = [[0.0; 2]; 480];
            s.add(Seconds::of(tenth, Rate::new(10, 1)), 48_000, &mut out, |_| 1.0, stop).map(|()| out)
        };
        let want = at(&mut Sound::open(&media).unwrap(), 5, &|| false).unwrap();
        for after in 0..3 {
            let mut sound = Sound::open(&media).unwrap();
            let asked = Cell::new(0);
            let stop = || asked.replace(asked.get() + 1) >= after;
            assert!(at(&mut sound, 19, &stop).is_err(), "cancelled at question {after}");
            assert!(at(&mut sound, 5, &|| false).unwrap() == want, "after a cancel at question {after}");
        }
    }

    #[test]
    fn tones_too_high_for_the_timeline_are_gone() {
        let w = Weights::new(96_000, 48_000);
        let sum: f64 = (-(w.wing as i64)..=w.wing as i64)
            .map(|k| f64::from(w.at(k as f64)) * (std::f64::consts::TAU * 30_000.0 * k as f64 / 96_000.0).cos())
            .sum();
        assert!(sum.abs() < 0.01, "{sum}");
    }
}
