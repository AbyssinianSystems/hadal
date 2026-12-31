// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The open decoders. Each stands somewhere in a file, and who asks for a moment gets the one that is
//! closest to it. That way playback goes on where it was, two clips of one file do not chase each other,
//! and an edit finds again what was ready before it. The number open at once has a limit, so a timeline
//! may have any number of clips.

use crate::media::Media;
use crate::pictures::Pictures;
use crate::sound::Sound;
use abyss_hadal_port_video::ClipId;
use port_harness::PortError;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Who a decoder works for: a timeline and a clip on it.
pub type Claim = (u64, ClipId);

/// Bytes of one picture of each open decoder together: 32 of 1920 x 1080 or 8 of 3840 x 2160 in 8-bit 4:2:0,
/// 3 of 3840 x 2160 in 10-bit 4:2:2. Each holds up to some 30 pictures, which makes about 3 GiB.
const BUDGET: u64 = 32 * 1920 * 1088 * 3 / 2;
/// The same for sound, where one is as large as another.
const SOUNDS: u64 = 64;
/// Going on is taken to be better than a jump up to this far, in seconds.
const NEAR: f64 = 1.0;
/// Requests for neighbouring moments may arrive in the wrong order.
const BACK: f64 = 0.1;
/// From one picture to the next.
const STEP: f64 = 0.1;

pub trait Reader: Sized + Send {
    const BUDGET: u64;
    fn open(media: &Media) -> Result<Self, PortError>;
    /// From where to where it can answer at once, in seconds.
    fn window(&self) -> (f64, f64);
    /// It must not be used again.
    fn broken(&self) -> bool;
    /// What one of this file takes of the budget.
    fn cost(media: &Media) -> u64;
}

impl Reader for Pictures {
    const BUDGET: u64 = BUDGET;
    fn open(media: &Media) -> Result<Self, PortError> {
        Pictures::open(media)
    }
    fn window(&self) -> (f64, f64) {
        self.window()
    }
    fn broken(&self) -> bool {
        self.broken()
    }
    fn cost(media: &Media) -> u64 {
        // Never nothing, so small files have a limit too.
        media.video.as_ref().map_or(0, |v| v.bytes).max(BUDGET / 64)
    }
}

impl Reader for Sound {
    const BUDGET: u64 = SOUNDS;
    fn open(media: &Media) -> Result<Self, PortError> {
        Sound::open(media)
    }
    fn window(&self) -> (f64, f64) {
        self.window()
    }
    fn broken(&self) -> bool {
        self.broken()
    }
    fn cost(_: &Media) -> u64 {
        1
    }
}

struct Entry<R> {
    media: Arc<Media>,
    reader: Mutex<Option<R>>,
    state: Mutex<State>,
}

#[derive(Clone, Copy)]
struct State {
    claim: Option<Claim>,
    window: (f64, f64),
    used: u64,
}

pub struct Readers<R> {
    open: Mutex<Vec<Arc<Entry<R>>>>,
    clock: AtomicU64,
}

impl<R> Default for Readers<R> {
    fn default() -> Self {
        Readers { open: Mutex::default(), clock: AtomicU64::new(0) }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // What they hold is replaced whole, so it is still good after a panic. A decoder that was in use then
    // is thrown away in `with`.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<R: Reader> Readers<R> {
    /// Runs `f` on the best decoder for the moment `at` of a file, in seconds. Waits for it if it is busy.
    /// Without `share` it is one that no other clip plays from, for what is needed only later. Once the
    /// timeline is `gone`, nothing is opened or claimed for it that outlives this call.
    pub fn with<T>(
        &self,
        media: &Arc<Media>,
        claim: Claim,
        at: f64,
        share: bool,
        gone: &AtomicBool,
        f: impl FnOnce(&mut R) -> Result<T, PortError>,
    ) -> Result<T, PortError> {
        let entry = self.choose(media, claim, at, share, gone);
        // Taken out while it works: if `f` panics, FFmpeg's state is unknown and it must not come back.
        let mut slot = lock(&entry.reader);
        let mut reader = match slot.take() {
            Some(r) => r,
            None => match R::open(media) {
                Ok(r) => r,
                Err(e) => {
                    drop(slot);
                    lock(&self.open).retain(|o| !Arc::ptr_eq(o, &entry));
                    return Err(e);
                }
            },
        };
        let done = f(&mut reader);
        lock(&entry.state).window = reader.window();
        // One whose file could not be read is not kept: the next request tries anew.
        *slot = Some(reader).filter(|r| !r.broken());
        done
    }

    fn choose(&self, media: &Arc<Media>, claim: Claim, at: f64, share: bool, gone: &AtomicBool) -> Arc<Entry<R>> {
        let mut open = lock(&self.open);
        // Whoever sets it comes for this lock afterwards, to close or free what is there by then.
        let gone = gone.load(Ordering::Acquire);
        let used = self.clock.fetch_add(1, Ordering::Relaxed);
        let state = |e: &Arc<Entry<R>>| *lock(&e.state);
        let same = || open.iter().filter(|e| Arc::ptr_eq(&e.media, media));
        let away = |e: &&Arc<Entry<R>>| {
            let State { claim: by, window: (from, to), .. } = state(e);
            let own = by.is_none_or(|by| by == claim);
            // Another clip may still play from it. To move it far would send that one back again, so it is
            // only taken where it stands: at a cut within a take, or for the same moment on two tracks.
            let (from, to) = if own { (from - BACK, to + NEAR) } else { (from, to + STEP) };
            ((own || share) && at >= from && at <= to).then_some((at - to).max(0.0))
        };
        let near = same().filter_map(|e| away(&e).map(|d| (d, e))).min_by(|a, b| a.0.total_cmp(&b.0));
        let own = || same().find(|e| state(e).claim == Some(claim));
        let free = || same().find(|e| state(e).claim.is_none());
        // One that has the moment ready may be another's. If this clip has one too, that keeps them apart.
        let ready = same().find(|e| state(e).claim == Some(claim) && away(e).is_some());
        if let Some(e) = ready.or(near.map(|(_, e)| e)).or_else(own).or_else(free).cloned() {
            let mut s = lock(&e.state);
            let (from, to) = s.window;
            // Where it will stand, for whoever comes while it works.
            s.window = if at >= from - BACK && at <= to + NEAR { (from.min(at), to.max(at)) } else { (at, at) };
            s.used = used;
            if !gone {
                s.claim = Some(claim);
            }
            drop(s);
            return e;
        }
        let new = State { claim: Some(claim), window: (at, at), used };
        let e = Arc::new(Entry { media: media.clone(), reader: Mutex::new(None), state: Mutex::new(new) });
        if gone {
            return e;
        }
        let mut cost: u64 = open.iter().map(|e| R::cost(&e.media)).sum::<u64>() + R::cost(media);
        while cost > R::BUDGET {
            // Whoever holds a decoder now holds a second count of it.
            let idle = open.iter().enumerate().filter(|(_, e)| Arc::strong_count(e) == 1);
            let Some(oldest) = idle.min_by_key(|(_, e)| state(e).used).map(|(i, _)| i) else { break };
            cost -= R::cost(&open.remove(oldest).media);
        }
        open.push(e.clone());
        e
    }

    /// The timeline `doc` has only these clips now. The decoders of others are free for new ones.
    pub fn keep(&self, doc: u64, clips: &HashSet<ClipId>) {
        for e in lock(&self.open).iter() {
            let mut s = lock(&e.state);
            if s.claim.is_some_and(|(d, c)| d == doc && !clips.contains(&c)) {
                s.claim = None;
            }
        }
    }

    pub fn close_timeline(&self, doc: u64) {
        lock(&self.open).retain(|e| lock(&e.state).claim.is_none_or(|(d, _)| d != doc));
    }

    pub fn close_file(&self, media: &Arc<Media>) {
        lock(&self.open).retain(|e| !Arc::ptr_eq(&e.media, media));
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        lock(&self.open).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use abyss_hadal_port_video::{Rate, Seconds};
    use abyss_hadal_port_video_conformance::films::film_called;

    fn medias(count: usize) -> Vec<Arc<Media>> {
        let bytes = film_called("one").file(false).bytes;
        let open = |_| {
            let mut file = tempfile::tempfile().unwrap();
            std::io::Write::write_all(&mut file, &bytes).unwrap();
            Arc::new(Media::open(file).unwrap())
        };
        (0..count).map(open).collect()
    }

    #[test]
    fn only_so_many_decoders_are_open() {
        crate::media::quiet();
        let sounds = Readers::<Sound>::default();
        let files = medias(80);
        let here = AtomicBool::new(false);
        for (i, m) in files.iter().enumerate() {
            sounds.with(m, (1, ClipId(i as u64)), 0.0, true, &here, |_| Ok(())).unwrap();
        }
        assert_eq!(sounds.count(), SOUNDS as usize);
        // The oldest had to go.
        let open = |m: &Arc<Media>| lock(&sounds.open).iter().any(|e| Arc::ptr_eq(&e.media, m));
        assert!(!open(&files[0]) && open(&files[79]));
        // Two clips at different places of one file each have their own.
        sounds
            .with(&files[79], (1, ClipId(100)), 1.9, true, &here, |s| {
                s.add(Seconds::of(19, Rate::new(10, 1)), 48_000, &mut [[0.0; 2]; 9], |_| 1.0, &|| false)
            })
            .unwrap();
        assert_eq!(lock(&sounds.open).iter().filter(|e| Arc::ptr_eq(&e.media, &files[79])).count(), 2);
        sounds.close_timeline(1);
        assert_eq!(sounds.count(), 0);
    }

    #[test]
    fn nothing_stays_open_for_a_timeline_that_is_gone() {
        crate::media::quiet();
        let sounds = Readers::<Sound>::default();
        let files = medias(2);
        let gone = AtomicBool::new(false);
        let ask = |file: usize, clip: u64| sounds.with(&files[file], (1, ClipId(clip)), 0.0, true, &gone, |_| Ok(())).unwrap();
        ask(0, 1);
        sounds.keep(1, &HashSet::new());
        gone.store(true, Ordering::Release);
        // What is open may be used, and stays free. What is not is closed again.
        ask(0, 2);
        ask(1, 3);
        assert_eq!(sounds.count(), 1);
        assert!(lock(&lock(&sounds.open)[0].state).claim.is_none());
    }
}
