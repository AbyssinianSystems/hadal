// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Finds the picture that is on screen at a moment of a file.
//!
//! - Three rules make jumps exact. The file's index can lead to a key picture that shows after the wanted
//!   one, so the search goes back until it does not. Pictures stored after a key picture but shown before
//!   it need the group before, so they do not count after a jump. And when the wanted picture is near,
//!   going on is faster than jumping.
//! - A picture counts only when all it was made from was whole. While nothing is wrong the decoder works on
//!   several pictures at once, and then nobody can tell which of them an error belongs to. So at the first
//!   sign of damage the group is decoded again one picture at a time, and everything from the damaged
//!   packet to the next key picture is an error.
#![allow(unsafe_code)]

use crate::media::{Codec, Frame, Input, LOOSE, Media, Packet, Read, STRICT, Stop, VideoTrack, engine, reason};
use crate::sys::*;
use abyss_hadal_port_video::Seconds;
use port_harness::PortError;
use std::collections::{BTreeSet, VecDeque};
use std::ptr::null;
use std::sync::Arc;

/// Memory for pictures that were already shown, so that single steps back are quick.
const KEEP_BYTES: usize = 48 << 20;
/// Pictures before the wanted one that are decoded too, for the same reason.
const STEPS_BACK: i64 = 4;

struct Slot {
    start: i64,
    /// Where it would end if nothing came after it.
    end: i64,
    picture: Result<Arc<Frame>, String>,
}

enum Found {
    Picture(Arc<Frame>),
    /// Nothing is on screen.
    Nothing,
    Damaged(String),
    /// Not decoded yet.
    Ahead,
    /// Before what is there.
    Behind,
}

pub struct Pictures {
    input: Input,
    track: VideoTrack,
    dec: Codec,
    packet: Packet,
    /// `packet` was read but not decoded.
    pending: bool,
    /// In the order they show, without a hole from `from` on.
    slots: VecDeque<Slot>,
    /// Pictures from here on are known; before it, only if it is the start of the file.
    from: i64,
    at_start: bool,
    /// The last whole picture that came out of the decoder.
    reached: i64,
    /// The time stamp of the last packet, in the order of storage.
    stored: i64,
    ended: bool,
    cut_short: bool,
    /// One picture at a time.
    careful: bool,
    /// The next full fresh start ends that. Set where a request begins after the damage, so that one
    /// request cannot go back and forth.
    calm: bool,
    /// The decoder started at a key picture of H.264 that is not a full fresh start. The pictures after it
    /// name ones from before that they do not use, which is no damage.
    loose: bool,
    /// Since the last key picture something was damaged.
    tainted: Option<String>,
    /// After damage: pictures that show before this need what was damaged, also when stored later.
    whole_from: i64,
    /// Where the last jump led to.
    base: i64,
    /// Pictures were left out on the way to this moment, in half ticks. If it is past the end of the file,
    /// one of them can be the last.
    skipped_for: i64,
    /// Sent to the decoder and not back yet.
    sent: BTreeSet<i64>,
    /// Every packet of this codec is a picture that shows.
    one_to_one: bool,
}

/// The decoder found something wrong.
struct Damage(String);

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(8)
}

impl Pictures {
    pub fn open(media: &Media) -> Result<Pictures, PortError> {
        let track = media.video.clone().ok_or_else(|| engine("there are no pictures"))?;
        let input = media.input(&track.track)?;
        let dec = input.decoder(&track.track, threads())?;
        // SAFETY: the decoder is open.
        let codec = unsafe { (*dec.0).codec_id };
        let one_to_one = [AV_CODEC_ID_H264, AV_CODEC_ID_HEVC, AV_CODEC_ID_PRORES, AV_CODEC_ID_DNXHD, AV_CODEC_ID_MJPEG].contains(&codec);
        let cut_short = input.cut_short(&track.track);
        Ok(Pictures {
            input,
            track,
            dec,
            packet: Packet::new()?,
            pending: false,
            slots: VecDeque::new(),
            from: i64::MIN,
            at_start: true,
            reached: i64::MIN,
            stored: i64::MIN,
            ended: false,
            cut_short,
            careful: false,
            calm: false,
            loose: false,
            tainted: None,
            whole_from: i64::MIN,
            base: i64::MIN,
            skipped_for: i64::MIN,
            sent: BTreeSet::new(),
            one_to_one,
        })
    }

    /// The file could not be read, so this is of no use any more.
    pub fn broken(&self) -> bool {
        self.input.readable().is_err()
    }

    /// The part of the file, in seconds, that is there without a jump.
    pub fn window(&self) -> (f64, f64) {
        let s = |ticks| self.track.track.seconds(ticks).as_f64();
        (self.slots.front().map_or(0.0, |f| s(f.start)), if self.reached == i64::MIN { 0.0 } else { s(self.reached) })
    }

    /// The picture on screen at `t`, if there is one.
    pub fn at(&mut self, t: Seconds, stop: Stop) -> Result<Option<Arc<Frame>>, PortError> {
        // In half ticks. Where the file rounds, a picture may have started up to half a tick early.
        let Some(want) = self.track.track.ticks(t, 2) else { return Ok(None) };
        let want = want + i64::from(self.track.rounded);
        if want < 0 {
            return Ok(None);
        }
        if matches!(self.find(want), Found::Ahead) && self.should_jump(want) || matches!(self.find(want), Found::Behind) {
            if std::mem::take(&mut self.careful) {
                self.dec = self.input.decoder(&self.track.track, threads())?;
            }
            self.jump(want, want / 2, stop)?;
        }
        self.calm = self.careful && self.tainted.is_none() && self.whole_from < want / 2;
        let mut further = false;
        loop {
            match self.find(want) {
                Found::Picture(p) => {
                    self.forget(want);
                    return Ok(Some(p));
                }
                Found::Nothing => return Ok(None),
                Found::Damaged(why) => return Err(engine(why)),
                Found::Ahead => {}
                // In files that do not say when pictures show, the key picture may show later than it seemed.
                Found::Behind if !further && self.base != i64::MIN => {
                    further = true;
                    self.jump(want, self.base - 1, stop)?;
                }
                Found::Behind => return Err(engine("there is no key picture before this one")),
            }
            if stop() {
                return Err(PortError::Cancelled);
            }
            if let Err(Damage(why)) = self.step(want) {
                self.input.readable()?;
                if self.careful {
                    return Err(engine(why));
                }
                (self.careful, self.calm) = (true, false);
                self.dec = self.input.decoder(&self.track.track, 1)?;
                self.jump(want, if further { self.base } else { want / 2 }, stop)?;
            }
        }
    }

    fn find(&self, want: i64) -> Found {
        let next = self.slots.partition_point(|s| s.start.saturating_mul(2) <= want);
        let left_out = self.from.max(self.reached).saturating_mul(2) > want || self.ended && want < self.skipped_for;
        if next == 0 && !self.at_start && left_out {
            return Found::Behind;
        }
        if !self.ended && self.reached.saturating_mul(2) <= want {
            return Found::Ahead;
        }
        let Some(slot) = next.checked_sub(1).map(|i| &self.slots[i]) else {
            // Before the first picture. Or there are none at all.
            return if self.ended && self.missing(want, 0) { Found::Damaged("the file ends before this".into()) } else { Found::Nothing };
        };
        if next == self.slots.len() && slot.end.saturating_mul(2) <= want {
            return if self.missing(want, slot.end) { Found::Damaged("the file ends before this".into()) } else { Found::Nothing };
        }
        match &slot.picture {
            Ok(p) => Found::Picture(p.clone()),
            Err(why) => Found::Damaged(why.clone()),
        }
    }

    /// The file says there is something at `want`, after the last picture in it, which ended at `end`.
    fn missing(&self, want: i64, end: i64) -> bool {
        // The two lengths a file gives can differ by a little.
        let slack = if self.cut_short { 0 } else { self.track.period };
        self.input.end(&self.track.track).is_some_and(|e| want < e.saturating_mul(2) && e.saturating_sub(end) > slack)
    }

    fn should_jump(&self, want: i64) -> bool {
        let want = want / 2;
        if self.stored == i64::MIN && self.at_start {
            // Nothing is decoded yet.
            return self.input.key_before(&self.track.track, want).map_or(want > self.track.period.saturating_mul(60), |k| k > 0);
        }
        match self.input.key_before(&self.track.track, want) {
            // Every picture up to that key picture would be decoded for nothing.
            Some(key) => key > self.stored,
            None => want.saturating_sub(self.stored) > self.track.period.saturating_mul(60),
        }
    }

    fn clear(&mut self) {
        // SAFETY: the decoder is open.
        unsafe { avcodec_flush_buffers(self.dec.0) };
        self.slots.clear();
        self.sent.clear();
        self.reached = i64::MIN;
        self.ended = false;
        self.tainted = None;
        (self.whole_from, self.skipped_for) = (i64::MIN, i64::MIN);
        self.pending = false;
        self.at_start = false;
    }

    /// Stands at the last key picture that shows at `want` (in half ticks) or before, or at the one that
    /// is stored at `limit` or before, if that is earlier.
    fn jump(&mut self, want: i64, limit: i64, stop: Stop) -> Result<(), PortError> {
        let want = (want / 2).min(limit);
        let (mut to, mut back) = (want, self.track.period);
        let mut last = None;
        loop {
            self.clear();
            if stop() {
                self.from = i64::MAX;
                return Err(PortError::Cancelled);
            }
            let found = self.input.seek(&self.track.track, to);
            let mut first = None;
            while matches!(self.input.read(&mut self.packet, &self.track.track)?, Read::Packet) {
                if self.flag(AV_PKT_FLAG_KEY) {
                    first = Some(self.times());
                    break;
                }
            }
            let Some((shown, stored)) = first else {
                if to < 0 {
                    // Not one key picture in all of it.
                    self.ended = true;
                    self.at_start = true;
                    return Ok(());
                }
                to = to.saturating_sub(back).min(to / 2 - 1);
                back = back.saturating_mul(2);
                continue;
            };
            // It cannot go back further than that. To find the same one again proves nothing before that:
            // without an index a seek may end between two key pictures.
            let start = to < 0 && (!found || last.is_some_and(|l| stored >= l));
            if shown <= want || start {
                self.pending = true;
                // What is stored after it and shows before it needs the group before.
                (self.from, self.whole_from) = (shown, shown);
                self.base = shown;
                self.stored = stored;
                self.at_start = start || self.input.key_before(&self.track.track, stored - 1).is_none_or(|k| k >= stored) && shown <= 0;
                return Ok(());
            }
            last = Some(stored);
            to = stored.min(to).saturating_sub(back);
            back = back.saturating_mul(2);
        }
    }

    fn flag(&self, flag: u32) -> bool {
        // SAFETY: the packet is valid, filled or not.
        unsafe { (*self.packet.0).flags as u32 & flag != 0 }
    }

    /// When the packet shows, and its place in the order of storage.
    fn times(&self) -> (i64, i64) {
        // SAFETY: as above.
        let (pts, dts) = unsafe { ((*self.packet.0).pts, (*self.packet.0).dts) };
        let origin = self.track.track.origin;
        let or = |a: i64, b: i64| if a == NO_TIME { b } else { a };
        let time = |t: i64| if t == NO_TIME { self.stored.max(0) } else { t.saturating_sub(origin) };
        (time(or(pts, dts)), time(or(dts, pts)))
    }

    /// Decodes one more packet.
    fn step(&mut self, want: i64) -> Result<(), Damage> {
        if !std::mem::take(&mut self.pending) {
            match self.input.read(&mut self.packet, &self.track.track) {
                Ok(Read::Packet) => {}
                Ok(Read::End) => return self.finish(),
                Err(e) => return Err(Damage(e.to_string())),
            }
        }
        let (shown, stored) = self.times();
        let key = self.flag(AV_PKT_FLAG_KEY);
        // The decoder is empty, or the group it started in ends.
        let starts = key && (shown == self.base || self.stored == i64::MIN || self.tainted.is_some());
        if key {
            self.loose = starts && self.input.leans_back(&self.track.track, &self.packet);
            if self.loose && !self.careful {
                // Only a decoder with one thread can be told so on the way.
                return Err(Damage("the group leans on the one before".into()));
            }
        }
        if self.stored == i64::MIN {
            // The file starts in the middle of a group, as recordings of broadcasts do.
            if !key {
                return Ok(());
            }
            (self.from, self.whole_from) = (shown, shown);
        }
        self.stored = stored;
        if key && self.tainted.is_some() {
            // A fresh start. What the decoder still holds from before the damage is whole.
            self.drain()?;
            self.tainted = None;
            self.whole_from = shown;
        }
        if key && self.calm && !self.loose && self.input.starts_fresh(&self.track.track, &self.packet) {
            self.drain()?;
            self.dec = self.input.decoder(&self.track.track, threads()).map_err(|e| Damage(e.to_string()))?;
            (self.careful, self.calm) = (false, false);
        }
        // Not for showing: an edit of the file cuts it off.
        let hidden = self.flag(AV_PKT_FLAG_DISCARD);
        if self.flag(AV_PKT_FLAG_CORRUPT) {
            let why = "a picture in the file is damaged or cut off";
            if !self.careful {
                return Err(Damage(why.into()));
            }
            self.tainted = Some(why.into());
        }
        let before = (shown < self.whole_from).then(|| "a picture this one needs is damaged".to_string());
        if let Some(why) = self.tainted.clone().or(before) {
            if !hidden {
                self.insert(shown, self.track.period, Err(why));
            }
            return Ok(());
        }
        // Far before the wanted picture, those that no other needs are left out.
        let skip = !key && shown.saturating_add(self.track.period.saturating_mul(STEPS_BACK)) < want / 2;
        if skip {
            self.skipped_for = self.skipped_for.max(want);
            self.from = self.from.max(shown.saturating_add(1));
            self.at_start = false;
            self.slots.retain(|s| s.start > shown);
        }
        // SAFETY: the decoder is open and the packet full.
        let code = unsafe {
            (*self.dec.0).err_recognition = if self.loose { LOOSE } else { STRICT } as i32;
            (*self.dec.0).skip_frame = if skip { AVDISCARD_NONREF } else { AVDISCARD_DEFAULT };
            avcodec_send_packet(self.dec.0, self.packet.0)
        };
        // Without a time to show, nobody knows when the picture will come back.
        // SAFETY: the packet is still full.
        let timed = unsafe { (*self.packet.0).pts } != NO_TIME;
        if timed && !hidden && !skip && self.one_to_one {
            self.sent.insert(shown);
        }
        let sent = if code < 0 { Err(Damage(format!("a picture in the file is damaged: {}", reason(code)))) } else { Ok(()) };
        match sent.and_then(|()| self.receive()) {
            Err(Damage(why)) if self.careful => {
                self.sent.remove(&shown);
                self.insert(shown, self.track.period, Err(why.clone()));
                self.tainted = Some(why);
                Ok(())
            }
            done => done,
        }
    }

    /// Takes what the decoder has ready.
    fn receive(&mut self) -> Result<(), Damage> {
        loop {
            let frame = Frame::new().map_err(|e| Damage(e.to_string()))?;
            // SAFETY: both are valid.
            let code = unsafe { avcodec_receive_frame(self.dec.0, frame.0) };
            if code == TRY_AGAIN || code == END_OF_FILE {
                return Ok(());
            }
            if code < 0 {
                return Err(Damage(format!("a picture in the file is damaged: {}", reason(code))));
            }
            // SAFETY: the decoder filled it.
            let f = unsafe { &*frame.0 };
            let shown = match f.best_effort_timestamp {
                NO_TIME => self.slots.back().map_or(0, |s| s.end),
                t => t.saturating_sub(self.track.track.origin),
            };
            let damaged = f.flags as u32 & AV_FRAME_FLAG_CORRUPT != 0 || f.decode_error_flags != 0;
            if damaged && !self.careful {
                return Err(Damage("a picture in the file is damaged".into()));
            }
            // They come out in the order they show, so one that did not come by now never will.
            self.sent.remove(&shown);
            while let Some(&lost) = self.sent.range(..shown).next() {
                if !self.careful {
                    return Err(Damage("a picture in the file is missing".into()));
                }
                self.sent.remove(&lost);
                self.insert(lost, self.track.period, Err("a picture in the file cannot be decoded".into()));
            }
            let lasts = if f.duration > 0 { f.duration } else { self.track.period };
            self.reached = self.reached.max(shown);
            if damaged {
                let why = "a picture in the file is damaged";
                self.tainted = Some(why.into());
                self.insert(shown, lasts, Err(why.into()));
            } else {
                self.insert(shown, lasts, Ok(Arc::new(frame)));
            }
        }
    }

    /// Takes everything the decoder still has, and leaves it empty.
    fn drain(&mut self) -> Result<(), Damage> {
        // SAFETY: the decoder is open; no packet means there are no more.
        unsafe { avcodec_send_packet(self.dec.0, null()) };
        let done = self.receive();
        // SAFETY: as above. This makes it ready for more.
        unsafe { avcodec_flush_buffers(self.dec.0) };
        let lost = std::mem::take(&mut self.sent);
        match done {
            Err(damage) if !self.careful => return Err(damage),
            _ if lost.is_empty() => {}
            _ if !self.careful => return Err(Damage("a picture in the file is missing".into())),
            _ => lost.into_iter().for_each(|l| self.insert(l, self.track.period, Err("a picture in the file cannot be decoded".into()))),
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), Damage> {
        self.drain()?;
        self.ended = true;
        Ok(())
    }

    fn insert(&mut self, start: i64, lasts: i64, picture: Result<Arc<Frame>, String>) {
        // From the group before the one this started at, or left out on the way here.
        if start < self.from && !(self.at_start && picture.is_ok()) {
            return;
        }
        let i = self.slots.partition_point(|s| s.start < start);
        let slot = Slot { start, end: start.saturating_add(lasts), picture };
        match self.slots.get_mut(i).filter(|s| s.start == start) {
            Some(same) => *same = slot,
            None => self.slots.insert(i, slot),
        }
    }

    /// Lets go of pictures long gone.
    fn forget(&mut self, want: i64) {
        // SAFETY: a finished frame is not changed.
        let bytes = self.slots.iter().find_map(|s| s.picture.as_ref().ok()).map_or(1, |p| unsafe {
            let f = &*p.0;
            av_image_get_buffer_size(f.format, f.width, f.height, 1).max(1) as usize
        });
        let keep = (KEEP_BYTES / bytes).clamp(2, 16);
        let on_screen = self.slots.partition_point(|s| s.start.saturating_mul(2) <= want);
        for _ in keep..on_screen {
            self.slots.pop_front();
            self.at_start = false;
        }
        if let Some(first) = self.slots.front()
            && !self.at_start
        {
            self.from = self.from.max(first.start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use abyss_hadal_port_video::Rate;
    use abyss_hadal_port_video_conformance::{films, mov};

    #[test]
    fn after_damage_all_cores_work_again() {
        crate::media::quiet();
        let times = (0..=80).map(|n| n * 3000).collect();
        let film = films::Film { times, group: 20, ..films::film_called("one").clone() };
        let mut bytes = film.file(false).bytes;
        let index = mov::read(&bytes).unwrap().into_iter().find(|t| t.kind == *b"vide").unwrap();
        let lost = index.samples[25];
        bytes[lost.at as usize..][..lost.len as usize].fill(0);
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, &bytes).unwrap();
        let mut pictures = Pictures::open(&Media::open(file).unwrap()).unwrap();
        let mut careful = vec![];
        for n in 0..80 {
            let got = pictures.at(Seconds::of(n, Rate::new(30, 1)), &|| false);
            assert_eq!(got.is_err(), (25..40).contains(&n), "picture {n}");
            if let Ok(p) = got {
                // SAFETY: a finished frame.
                assert_eq!(unsafe { (*p.unwrap().0).best_effort_timestamp }, n * 3000, "picture {n}");
            }
            careful.push(pictures.careful);
        }
        assert!(careful[30] && !careful[79], "{careful:?}");
    }
}
