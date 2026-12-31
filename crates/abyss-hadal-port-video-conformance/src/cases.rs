// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The port's functional cases. Each runs on a fresh adapter started through [`VideoClient`].

use crate::films::{FILMS, Film, damaged, film_called};
use crate::mov;
use crate::reference::{COLOUR, COLOUR_EXPORTED, Reference, SOUND, SOUND_BETWEEN};
use abyss_hadal_port_video::{
    Clip, ClipId, DebugOp, ExportSpec, MAX_LEVEL, MAX_SAMPLES, Rate, Reply, Request, SoundCodec, Source, SourceId, Time, Timeline, Track,
    VideoClient, VideoCodec, VideoDoc, VideoPort,
};
use port_harness::conformance::{Case, CaseKind, Env, Outcome, SHUTDOWN_GRACE};
use port_harness::pool::Lease;
use port_harness::supervisor::CallOptions;
use port_harness::{BoxFuture, PortError};
use std::collections::HashMap;
use std::fmt::Display;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The films in a folder of their own, removed with it.
pub(crate) struct Files(tempfile::TempDir);

impl Files {
    pub fn new() -> std::io::Result<Files> {
        let files = Files(tempfile::tempdir()?);
        for film in FILMS.iter() {
            std::fs::write(files.path(&format!("{}.mov", film.name)), film.file(false).bytes)?;
        }
        std::fs::write(files.path("half.mov"), damaged::half().0)?;
        std::fs::write(files.path("one-damaged.mov"), damaged::one_picture())?;
        for (name, bytes) in damaged::hopeless() {
            std::fs::write(files.path(name), bytes)?;
        }
        Ok(files)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }
}

type Done = Result<(), String>;
type Body = for<'a> fn(&'a Rig) -> BoxFuture<'a, Done>;

struct Functional {
    name: &'static str,
    requires: &'static [&'static str],
    /// How many times the case itself brings the adapter down.
    crashes: u32,
    files: Arc<Files>,
    body: Body,
}

impl Case<VideoPort> for Functional {
    fn name(&self) -> &str {
        self.name
    }
    fn kind(&self) -> CaseKind {
        CaseKind::Functional
    }
    fn requires(&self) -> &[&str] {
        self.requires
    }
    fn process_only(&self) -> bool {
        self.crashes > 0
    }
    fn timeout(&self) -> Duration {
        Duration::from_secs(120)
    }
    fn run<'a>(&'a self, env: &'a Env<VideoPort>) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let vc = match VideoClient::start((env.launch)()).await {
                Ok(vc) => vc,
                Err(e) => return Outcome::Fail(format!("start: {e}")),
            };
            let rig = Rig { vc, files: self.files.clone(), films: Mutex::default() };
            let mut done = (self.body)(&rig).await;
            let restarts = rig.vc.client.restarts();
            if done.is_ok() && restarts != self.crashes {
                done = Err(format!("the case cost {restarts} adapter restart(s), expected {}", self.crashes));
            }
            rig.vc.client.shutdown(SHUTDOWN_GRACE).await;
            Outcome::from_result(done)
        })
    }
}

macro_rules! cases {
    ($files:expr; $($name:literal, $requires:expr, $crashes:expr, $body:ident;)*) => {
        vec![$(Box::new(Functional {
            name: $name,
            requires: $requires,
            crashes: $crashes,
            files: $files.clone(),
            body: |rig| Box::pin($body(rig)),
        }) as Box<dyn Case<VideoPort>>),*]
    };
}

const H264: &str = VideoCodec::H264.capability();
const AAC: &str = SoundCodec::Aac.capability();

pub(crate) fn functional(files: Arc<Files>) -> Vec<Box<dyn Case<VideoPort>>> {
    cases! { files;
        "files say what is in them", &[], 0, describes;
        "a clip plays in order", &[], 0, plays;
        "jumps land on the exact picture", &[], 0, jumps;
        "cuts, trims and gaps", &[], 0, cuts;
        "crossfades", &[], 0, crossfades;
        "tracks", &[], 0, tracks;
        "one file in several places at once", &[], 0, one_file_twice;
        "files of other frame rates", &[], 0, frame_rates;
        "a timeline of 30000/1001 frames a second", &[], 0, ntsc;
        "turned pictures", &[], 0, turned;
        "colour matrices and ranges", &[], 0, colours;
        "sound of other kinds", &[], 0, other_sound;
        "loud sound is not clamped", &[], 0, loud;
        "previews", &[], 0, previews;
        "a large canvas", &[], 0, large;
        "scrubbing", &[], 0, scrubbing;
        "an edit shows in the next picture", &[], 0, edits;
        "refused requests change nothing", &[], 0, refused;
        "damaged files give an error, not another picture", &[], 0, damaged_files;
        "files that cannot be opened", &[], 0, hopeless;
        "files in use stay open", &[], 0, files_in_use;
        "two timelines at once", &[], 0, two_timelines;
        "after a crash everything comes back", &[], 1, crash;
        "exports", &[H264, AAC], 0, exports;
        "exports of pictures or sound alone", &[H264, AAC], 0, partial_exports;
        "a cancelled export leaves the old file", &[H264], 0, cancelled_export;
    }
}

struct Rig {
    vc: VideoClient,
    files: Arc<Files>,
    films: Mutex<HashMap<SourceId, &'static Film>>,
}

fn err<E: Display>(what: &str) -> impl FnOnce(E) -> String {
    move |e| format!("{what}: {e}")
}

fn in_step(step: &str) -> impl FnOnce(String) -> String {
    move |e| format!("{step}: {e}")
}

const R30: Rate = Rate::new(30, 1);

/// A clip that starts at frame `from` of 30 a second.
fn clip(source: &Source, start: u64, frames: u64, from: i64) -> Clip {
    clip_at(source, start, frames, Time::new(from, R30))
}

fn clip_at(source: &Source, start: u64, frames: u64, from: Time) -> Clip {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    Clip { id: ClipId(NEXT.fetch_add(1, Ordering::Relaxed)), source: source.id, start, frames, from }
}

fn timeline(video: Vec<Vec<Clip>>, sound: Vec<Vec<Clip>>) -> Timeline {
    let tracks = |v: Vec<Vec<Clip>>| v.into_iter().map(|clips| Track { clips }).collect();
    Timeline { width: 128, height: 64, rate: R30, sample_rate: 48_000, video: tracks(video), sound: tracks(sound) }
}

/// Numbers that look random and are the same every time.
fn scattered(count: u64, below: u64) -> impl Iterator<Item = u64> {
    let mut x = 1u64;
    (0..count).map(move |_| {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (x >> 33) % below
    })
}

impl Rig {
    async fn open(&self, film: &str) -> Result<Source, String> {
        self.open_file(&format!("{film}.mov"), film_called(film)).await
    }

    /// Opens a file that is to look like `film`.
    async fn open_file(&self, name: &str, film: &'static Film) -> Result<Source, String> {
        let source = self.vc.open(&self.files.path(name)).await.map_err(|e| format!("open {name}: {e}"))?;
        self.know(&source, film);
        Ok(source)
    }

    fn know(&self, source: &Source, film: &'static Film) {
        self.films.lock().unwrap_or_else(|e| e.into_inner()).insert(source.id, film);
    }

    async fn create(&self, t: &Timeline) -> Result<VideoDoc, String> {
        self.vc.create(t.clone()).await.map_err(err("create the timeline"))
    }

    async fn set(&self, doc: &VideoDoc, t: &Timeline) -> Done {
        self.vc.set_timeline(doc, t.clone()).await.map_err(err("set the timeline"))
    }

    fn films(&self) -> HashMap<SourceId, &'static Film> {
        self.films.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    async fn pictures(&self, step: &str, doc: &VideoDoc, t: &Timeline, frames: impl IntoIterator<Item = u64>) -> Done {
        self.pictures_at(step, doc, t, frames, 0, COLOUR).await
    }

    async fn pictures_at(
        &self,
        step: &str,
        doc: &VideoDoc,
        t: &Timeline,
        frames: impl IntoIterator<Item = u64>,
        level: u8,
        tolerance: f64,
    ) -> Done {
        for frame in frames {
            let got = self.vc.picture(doc, frame, level).await.map_err(|e| format!("{step}: frame {frame}: {e}"))?;
            let films = self.films();
            Reference::new(t, &films).check_picture(&got, frame, level, tolerance).map_err(in_step(step))?;
        }
        Ok(())
    }

    /// The samples of some frames, in pieces that do not line up with anything.
    async fn sound(&self, step: &str, doc: &VideoDoc, t: &Timeline, frames: std::ops::Range<u64>, tolerance: f64) -> Done {
        let (mut at, end) = (t.first_sample(frames.start), t.first_sample(frames.end));
        while at < end {
            let count = (end - at).min(7001) as u32;
            let got = self.vc.sound(doc, at, count).await.map_err(|e| format!("{step}: sample {at}: {e}"))?;
            if got.len() != count as usize * 2 {
                return Err(format!("{step}: {} numbers for {count} samples", got.len()));
            }
            let films = self.films();
            Reference::new(t, &films).check_sound(&got, at, tolerance).map_err(in_step(step))?;
            at += u64::from(count);
        }
        Ok(())
    }

    /// Sends a request past the client's own checks.
    async fn raw(&self, req: Request) -> Result<Reply, PortError> {
        self.vc.client.call(req, CallOptions::default()).await
    }
}

fn same_rate(a: Rate, b: Rate) -> bool {
    u64::from(a.num) * u64::from(b.den) == u64::from(b.num) * u64::from(a.den)
}

/// Within a thousandth of a second: files store some lengths rounded.
fn close(a: Time, b: Time) -> bool {
    (a.seconds().as_f64() - b.seconds().as_f64()).abs() < 1e-3
}

async fn describes(rig: &Rig) -> Done {
    for film in FILMS.iter() {
        let info = rig.open(film.name).await?.info;
        let wrong = |what: &str| Err(format!("{}: the {what} is wrong: {info:?}", film.name));
        let end = Time::new(film.times.last().copied().unwrap_or(0).into(), Rate::new(mov::SCALE, 1));
        if info.video.is_some() != (film.pictures() > 0) || info.sound.is_some() != film.sound.is_some() {
            return wrong("list of tracks");
        }
        if let Some(v) = &info.video {
            if (v.width, v.height) != film.shown_size() {
                return wrong("size");
            }
            let step = film.times[1] - film.times[0];
            let even = film.times.windows(2).all(|w| w[1] - w[0] == step);
            let rate = v.rate.map(|r| same_rate(r, Rate::new(mov::SCALE, step)));
            if rate != even.then_some(true) {
                return wrong("frame rate");
            }
            if !close(v.duration, end) {
                return wrong("length");
            }
            if v.colour != film.colour.unwrap_or([2, 2, 2, 0]) {
                return wrong("colour");
            }
        }
        if let Some(s) = &info.sound
            && (Some((s.sample_rate, s.channels)) != film.sound || !close(s.duration, end))
        {
            return wrong("sound");
        }
    }
    Ok(())
}

async fn plays(rig: &Rig) -> Done {
    let one = rig.open("one").await?;
    // Longer than the file: what is past its end is not there.
    let t = timeline(vec![vec![clip(&one, 0, 70, 0)]], vec![vec![clip(&one, 0, 70, 0)]]);
    let doc = rig.create(&t).await?;
    rig.pictures("the clip", &doc, &t, 0..60).await?;
    rig.pictures("past the file and past the timeline", &doc, &t, [60, 69, 70, 1000, 1 << 31]).await?;
    rig.sound("the clip", &doc, &t, 0..75, SOUND).await
}

async fn jumps(rig: &Rig) -> Done {
    let (one, long) = (rig.open("one").await?, rig.open("long").await?);
    let t = timeline(vec![vec![clip(&long, 0, 130, 0), clip(&one, 130, 60, 0)]], vec![vec![clip(&one, 130, 60, 0)]]);
    let doc = rig.create(&t).await?;
    rig.pictures("back and forth", &doc, &t, scattered(40, 190)).await?;
    rig.pictures("backwards", &doc, &t, (100..120).rev()).await?;
    for frame in scattered(20, 58) {
        rig.sound("sound from anywhere", &doc, &t, 130 + frame..132 + frame, SOUND).await?;
    }
    Ok(())
}

async fn cuts(rig: &Rig) -> Done {
    let (one, two) = (rig.open("one").await?, rig.open("two").await?);
    // Trimmed heads and tails, on and off key pictures, a gap in front and one between.
    let clips = || vec![clip(&one, 3, 10, 17), clip(&two, 13, 5, 0), clip(&one, 18, 1, 59), clip(&two, 25, 12, 24)];
    let t = timeline(vec![clips()], vec![clips()]);
    let doc = rig.create(&t).await?;
    rig.pictures("pictures", &doc, &t, 0..40).await?;
    rig.sound("sound", &doc, &t, 0..40, SOUND).await?;
    rig.pictures("in any order", &doc, &t, scattered(20, 40)).await
}

async fn crossfades(rig: &Rig) -> Done {
    let (one, two) = (rig.open("one").await?, rig.open("two").await?);
    let clips = || vec![clip(&one, 0, 20, 5), clip(&two, 13, 20, 8), clip(&one, 32, 10, 30)];
    let t = timeline(vec![clips()], vec![clips()]);
    let doc = rig.create(&t).await?;
    // The second crossfade is a single frame.
    rig.pictures("pictures", &doc, &t, 10..36).await?;
    rig.sound("sound", &doc, &t, 10..36, SOUND).await
}

async fn tracks(rig: &Rig) -> Done {
    let (one, two, wide) = (rig.open("one").await?, rig.open("two").await?, rig.open("wide").await?);
    let t = timeline(
        vec![vec![clip(&one, 0, 40, 0)], vec![clip(&two, 5, 10, 0)], vec![clip(&wide, 10, 20, 0), clip(&two, 26, 10, 0)]],
        vec![vec![clip(&one, 0, 40, 0)], vec![clip(&two, 5, 10, 0), clip(&wide, 15, 10, 3)]],
    );
    let doc = rig.create(&t).await?;
    rig.pictures("the upper track covers the lower", &doc, &t, 3..10).await?;
    rig.pictures("the lower one shows beside a wide picture", &doc, &t, 10..26).await?;
    rig.pictures("a crossfade over another track", &doc, &t, 26..32).await?;
    rig.sound("sound adds up", &doc, &t, 0..40, SOUND).await
}

async fn one_file_twice(rig: &Rig) -> Done {
    let one = rig.open("one").await?;
    let clips = || vec![clip(&one, 0, 20, 40), clip(&one, 10, 20, 3)];
    let t = timeline(vec![clips()], vec![clips(), vec![clip(&one, 0, 30, 20)]]);
    let doc = rig.create(&t).await?;
    rig.pictures("a crossfade with itself", &doc, &t, 5..25).await?;
    rig.sound("three places in the sound", &doc, &t, 0..30, SOUND).await
}

async fn frame_rates(rig: &Rig) -> Done {
    let (slow, ntsc, uneven, one) = (rig.open("25").await?, rig.open("ntsc").await?, rig.open("uneven").await?, rig.open("one").await?);
    for (step, source) in [("25 a second", &slow), ("30000/1001 a second", &ntsc), ("unevenly spaced", &uneven)] {
        let t = timeline(vec![vec![clip(source, 0, 60, 0)]], vec![]);
        let doc = rig.create(&t).await?;
        rig.pictures(step, &doc, &t, 0..60).await?;
        rig.vc.close(doc).await.map_err(err("close"))?;
    }
    let t = Timeline { rate: Rate::new(24, 1), ..timeline(vec![vec![clip(&one, 0, 48, 0)]], vec![vec![clip(&slow, 0, 48, 0)]]) };
    let doc = rig.create(&t).await?;
    rig.pictures("30 on a timeline of 24", &doc, &t, 0..48).await?;
    rig.sound("sound on a timeline of 24", &doc, &t, 0..48, SOUND).await?;
    // Cut at a time that no frame of the timeline has.
    let from = Time::new(1, Rate::new(25, 1));
    let t = timeline(vec![vec![clip_at(&slow, 0, 20, from)]], vec![vec![clip_at(&slow, 0, 20, from)]]);
    rig.set(&doc, &t).await?;
    rig.pictures("trimmed by a frame of the file", &doc, &t, 0..20).await?;
    rig.sound("trimmed by a frame of the file", &doc, &t, 0..20, SOUND).await
}

/// Where a rate that is a little off has added up to something.
const FAR: u64 = 100_000;

async fn ntsc(rig: &Rig) -> Done {
    let (ntsc, one) = (rig.open("ntsc").await?, rig.open("one").await?);
    let rate = Rate::new(30_000, 1001);
    let clips = || vec![clip(&ntsc, 0, 20, 0), clip(&ntsc, FAR, 50, 0), clip(&one, FAR + 50, 30, 0)];
    let t = Timeline { rate, ..timeline(vec![clips()], vec![clips()]) };
    let doc = rig.create(&t).await?;
    rig.pictures("at the start", &doc, &t, 0..22).await?;
    rig.pictures("an hour in", &doc, &t, FAR - 1..FAR + 80).await?;
    rig.sound("an hour in", &doc, &t, FAR - 1..FAR + 81, SOUND_BETWEEN).await
}

async fn turned(rig: &Rig) -> Done {
    let (turned, one) = (rig.open("turned").await?, rig.open("one").await?);
    let t = timeline(vec![vec![clip(&one, 0, 24, 0)], vec![clip(&turned, 0, 24, 0)]], vec![]);
    let t = Timeline { width: 128, height: 128, ..t };
    let doc = rig.create(&t).await?;
    rig.pictures("upright in the middle", &doc, &t, 0..24).await
}

async fn colours(rig: &Rig) -> Done {
    for film in ["bt601", "full", "untagged"] {
        let source = rig.open(film).await?;
        let t = timeline(vec![vec![clip(&source, 0, 12, 0)]], vec![]);
        let doc = rig.create(&t).await?;
        rig.pictures(film, &doc, &t, [0, 5]).await?;
    }
    Ok(())
}

async fn other_sound(rig: &Rig) -> Done {
    let (mono, alone, one) = (rig.open("mono").await?, rig.open("sound").await?, rig.open("one").await?);
    let t = timeline(vec![], vec![vec![clip(&mono, 0, 30, 10)]]);
    let doc = rig.create(&t).await?;
    rig.sound("one channel at 44,100", &doc, &t, 0..35, SOUND_BETWEEN).await?;
    let t = timeline(vec![], vec![vec![clip(&alone, 0, 30, 0)]]);
    rig.set(&doc, &t).await?;
    rig.sound("a file without pictures", &doc, &t, 0..30, SOUND).await?;
    let t = timeline(vec![], vec![vec![clip_at(&one, 2, 20, Time::new(12_345, Rate::new(1_000_000, 1)))]]);
    rig.set(&doc, &t).await?;
    rig.sound("a start between two samples", &doc, &t, 0..24, SOUND_BETWEEN).await?;
    let t = Timeline { sample_rate: 44_100, ..timeline(vec![], vec![vec![clip(&mono, 0, 30, 0)]]) };
    rig.set(&doc, &t).await?;
    rig.sound("a timeline at 44,100", &doc, &t, 0..30, SOUND).await
}

async fn loud(rig: &Rig) -> Done {
    let one = rig.open("one").await?;
    // Six times a quarter.
    let t = timeline(vec![], (0..6).map(|_| vec![clip(&one, 0, 10, 0)]).collect());
    let doc = rig.create(&t).await?;
    rig.sound("six tracks", &doc, &t, 0..10, SOUND * 6.0).await
}

async fn previews(rig: &Rig) -> Done {
    let one = rig.open("one").await?;
    let t = timeline(vec![vec![clip(&one, 0, 60, 0)]], vec![]);
    let doc = rig.create(&t).await?;
    for level in [1, 2] {
        rig.pictures_at(&format!("level {level}"), &doc, &t, [0, 13, 59], level, COLOUR).await?;
    }
    // A size that does not divide.
    let t = Timeline { width: 1001, height: 603, ..t };
    rig.set(&doc, &t).await?;
    rig.pictures_at("an odd size", &doc, &t, [7], MAX_LEVEL, COLOUR).await
}

async fn large(rig: &Rig) -> Done {
    let (one, turned) = (rig.open("one").await?, rig.open("turned").await?);
    let t = timeline(vec![vec![clip(&one, 0, 10, 0)], vec![clip(&turned, 5, 5, 0)]], vec![]);
    let t = Timeline { width: 1920, height: 1080, ..t };
    let doc = rig.create(&t).await?;
    rig.pictures("1920 x 1080", &doc, &t, [2, 7]).await?;
    let t = Timeline { width: 1080, height: 1920, ..t };
    rig.set(&doc, &t).await?;
    rig.pictures("1080 x 1920", &doc, &t, [2, 7]).await?;
    rig.pictures_at("a preview of it", &doc, &t, [2, 7], 2, COLOUR).await
}

async fn scrubbing(rig: &Rig) -> Done {
    let long = rig.open("long").await?;
    let t = timeline(vec![vec![clip(&long, 0, 130, 0)]], vec![]);
    let doc = rig.create(&t).await?;
    let frames: Vec<_> = scattered(30, 130).collect();
    let calls = frames.iter().map(|&f| {
        let (vc, doc) = (&rig.vc, &doc);
        async move { (f, vc.scrub(doc, f, 0).await) }
    });
    let answers = together(calls).await;
    let films = rig.films();
    let reference = Reference::new(&t, &films);
    let last = answers.len() - 1;
    for (i, (frame, answer)) in answers.into_iter().enumerate() {
        match answer {
            Ok(p) => reference.check_picture(&p, frame, 0, COLOUR).map_err(in_step("an answer"))?,
            Err(PortError::Cancelled) if i < last => {}
            Err(e) => return Err(format!("call {i} of {last}: {e}")),
        }
    }
    Ok(())
}

/// Runs futures side by side. They are polled in order, so they also start in order.
async fn together<F: Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut all: Vec<_> = futures.map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        let mut waiting = false;
        for (f, out) in all.iter_mut().filter(|(_, out)| out.is_none()) {
            match f.as_mut().poll(cx) {
                std::task::Poll::Ready(v) => *out = Some(v),
                std::task::Poll::Pending => waiting = true,
            }
        }
        if waiting { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
    })
    .await;
    all.into_iter().filter_map(|(_, out)| out).collect()
}

async fn edits(rig: &Rig) -> Done {
    let (one, two) = (rig.open("one").await?, rig.open("two").await?);
    let mut t = timeline(vec![vec![clip(&one, 0, 30, 0), clip(&two, 30, 20, 0)]], vec![vec![clip(&one, 0, 30, 0)]]);
    let doc = rig.create(&t).await?;
    let look = [0, 7, 25, 29, 30, 33, 49];
    rig.pictures("before", &doc, &t, look).await?;
    rig.sound("before", &doc, &t, 0..10, SOUND).await?;
    // The clips keep their ids, so an engine may keep what it has of them.
    let Clip { from, frames, .. } = &mut t.video[0].clips[0];
    (*from, *frames) = (Time::new(20, R30), 25);
    t.sound[0].clips[0].from = Time::new(20, R30);
    rig.set(&doc, &t).await?;
    rig.pictures("trimmed", &doc, &t, look).await?;
    rig.sound("trimmed", &doc, &t, 0..10, SOUND).await?;
    t.video[0].clips[1].start = 20;
    rig.set(&doc, &t).await?;
    rig.pictures("moved into a crossfade", &doc, &t, look).await?;
    t.video[0].clips.remove(0);
    rig.set(&doc, &t).await?;
    rig.pictures("removed", &doc, &t, look).await?;
    for (i, frame) in scattered(20, 40).enumerate() {
        t.video[0].clips[0].start = i as u64;
        t.video[0].clips[0].from = Time::new(i as i64 * 2, R30);
        rig.set(&doc, &t).await?;
        rig.pictures("one edit after the other", &doc, &t, [frame]).await?;
    }
    Ok(())
}

async fn refused(rig: &Rig) -> Done {
    let (one, long, alone) = (rig.open("one").await?, rig.open("long").await?, rig.open("sound").await?);
    let good = timeline(vec![vec![clip(&one, 0, 30, 0)]], vec![vec![clip(&one, 0, 30, 0)]]);
    let doc = rig.create(&good).await?;
    let missing = Clip { source: SourceId(u64::MAX - 1), ..clip(&one, 0, 5, 0) };
    let set = |timeline| Request::SetTimeline { doc: doc.id(), timeline };
    let frame = |doc, frame, level, out| Request::RenderFrame { doc, frame, level, scrub: false, out };
    let slot = rig.vc.pool.alloc_write().map_err(err("a slot"))?;
    let spec = ExportSpec { first: 0, frames: 0, video: Some((VideoCodec::H264, 1_000_000)), sound: None };
    let requests = [
        ("a file that is not open", set(timeline(vec![vec![missing]], vec![]))),
        ("pictures of a file without any", set(timeline(vec![vec![clip(&alone, 0, 5, 0)]], vec![]))),
        ("sound of a file without any", set(timeline(vec![], vec![vec![clip(&long, 0, 5, 0)]]))),
        ("clips out of order", set(timeline(vec![vec![clip(&one, 9, 5, 0), clip(&one, 0, 5, 0)]], vec![]))),
        ("an empty clip", set(timeline(vec![vec![clip(&one, 9, 0, 0)]], vec![]))),
        ("no canvas", set(Timeline { width: 0, ..good.clone() })),
        ("an unknown timeline", frame(u64::MAX, 0, 0, vec![slot])),
        ("a level that does not exist", frame(doc.id(), 0, MAX_LEVEL + 1, vec![slot])),
        ("no slots", frame(doc.id(), 0, 0, vec![])),
        ("too many slots", frame(doc.id(), 0, 0, vec![slot, slot])),
        ("sound of an unknown timeline", Request::RenderSound { doc: u64::MAX, first: 0, samples: 1, out: slot }),
        ("too much sound", Request::RenderSound { doc: doc.id(), first: 0, samples: MAX_SAMPLES + 1, out: slot }),
        ("sound past all time", Request::RenderSound { doc: doc.id(), first: u64::MAX, samples: 2, out: slot }),
        ("an empty export", Request::Export { timeline: good.clone(), spec, file: port_harness::grant::FileRef(0) }),
    ];
    for (what, req) in requests {
        match rig.raw(req).await {
            Err(PortError::InvalidRequest(_)) => {}
            other => return Err(format!("{what} returned {other:?}, expected InvalidRequest")),
        }
        rig.pictures(&format!("after {what}"), &doc, &good, [3, 29]).await?;
        rig.sound(&format!("after {what}"), &doc, &good, 28..32, SOUND).await?;
    }
    rig.vc.pool.release(slot).map_err(err("free the slot"))
}

async fn damaged_files(rig: &Rig) -> Done {
    let one = film_called("one");
    let half = rig.open_file("half.mov", one).await?;
    let t = timeline(vec![vec![clip(&half, 0, 60, 0)]], vec![vec![clip(&half, 0, 60, 0)]]);
    let doc = rig.create(&t).await?;
    let films = rig.films();
    let whole = damaged::half().1 as u64;
    // Whole groups up to here.
    let group = whole / one.group as u64 * one.group as u64;
    rig.pictures("the first half", &doc, &t, 0..group).await?;
    for frame in group..60 {
        match rig.vc.picture(&doc, frame, 0).await {
            Err(PortError::EngineError(_)) => {}
            // It may still be there; what is not must not look as if it were.
            Ok(p) if frame <= whole => Reference::new(&t, &films).check_picture(&p, frame, 0, COLOUR).map_err(in_step("near the end"))?,
            other => return Err(format!("frame {frame} is missing from the file, but it returned {}", outcome(&other))),
        }
    }
    rig.pictures("the first half again", &doc, &t, [0, 23]).await?;
    rig.sound("sound of the first half", &doc, &t, 0..group - 4, SOUND).await?;
    match rig.vc.sound(&doc, t.first_sample(50), 1000).await {
        Err(PortError::EngineError(_)) => {}
        other => return Err(format!("missing sound returned {}", outcome(&other))),
    }

    let source = rig.open_file("one-damaged.mov", one).await?;
    let films = rig.films();
    let t = timeline(vec![vec![clip(&source, 0, 60, 0)]], vec![]);
    let doc = rig.create(&t).await?;
    let group = one.group as u64;
    let bad = damaged::PICTURE as u64;
    rig.pictures("before the damage", &doc, &t, 0..bad).await?;
    for frame in bad..bad + group {
        match rig.vc.picture(&doc, frame, 0).await {
            Err(PortError::EngineError(_)) => {}
            // Some do not depend on it.
            Ok(p) if frame > bad => Reference::new(&t, &films).check_picture(&p, frame, 0, COLOUR).map_err(in_step("after the damage"))?,
            other => return Err(format!("frame {frame} is damaged, but it returned {}", outcome(&other))),
        }
    }
    rig.pictures("from the next key picture", &doc, &t, bad + group..60).await
}

fn outcome<T>(r: &Result<T, PortError>) -> String {
    r.as_ref().map_or_else(|e| format!("{e:?}"), |_| "Ok".into())
}

async fn hopeless(rig: &Rig) -> Done {
    for (name, _) in damaged::hopeless() {
        match rig.vc.open(&rig.files.path(name)).await {
            Err(PortError::EngineError(_)) => {}
            other => return Err(format!("{name} returned {}, expected EngineError", outcome(&other))),
        }
    }
    let one = rig.open("one").await?;
    let t = timeline(vec![vec![clip(&one, 0, 10, 0)]], vec![]);
    rig.pictures("a good file afterwards", &rig.create(&t).await?, &t, [4]).await
}

async fn files_in_use(rig: &Rig) -> Done {
    let one = rig.open("one").await?;
    let t = timeline(vec![vec![clip(&one, 0, 10, 0)]], vec![]);
    let doc = rig.create(&t).await?;
    match rig.raw(Request::CloseSource { source: one.id }).await {
        Err(PortError::InvalidRequest(_)) => {}
        other => return Err(format!("closing a file in use returned {other:?}")),
    }
    rig.pictures("it is still there", &doc, &t, [4]).await?;
    let empty = timeline(vec![], vec![]);
    rig.set(&doc, &empty).await?;
    rig.vc.close_source(one.id).await.map_err(err("close a file no longer in use"))?;
    rig.raw(Request::CloseSource { source: one.id }).await.map_err(err("close it again"))?;
    match rig.raw(Request::SetTimeline { doc: doc.id(), timeline: t }).await {
        Err(PortError::InvalidRequest(_)) => {}
        other => return Err(format!("a closed file on a timeline returned {other:?}")),
    }
    rig.vc.close(doc).await.map_err(err("close the timeline"))
}

async fn two_timelines(rig: &Rig) -> Done {
    let (one, two) = (rig.open("one").await?, rig.open("two").await?);
    let a = timeline(vec![vec![clip(&one, 0, 30, 0)]], vec![vec![clip(&two, 0, 30, 0)]]);
    let b = Timeline { width: 64, ..timeline(vec![vec![clip(&one, 0, 30, 30)]], vec![vec![clip(&one, 0, 30, 0)]]) };
    let (doc_a, doc_b) = (rig.create(&a).await?, rig.create(&b).await?);
    for frame in scattered(10, 30) {
        rig.pictures("the first", &doc_a, &a, [frame]).await?;
        rig.pictures("the second", &doc_b, &b, [frame]).await?;
        rig.sound("the first", &doc_a, &a, frame..frame + 1, SOUND).await?;
        rig.sound("the second", &doc_b, &b, frame..frame + 1, SOUND).await?;
    }
    rig.vc.close(doc_a).await.map_err(err("close the first"))?;
    rig.pictures("the second alone", &doc_b, &b, [9]).await
}

async fn crash(rig: &Rig) -> Done {
    let (one, two) = (rig.open("one").await?, rig.open("two").await?);
    let mut t = timeline(vec![vec![clip(&one, 0, 30, 0)]], vec![vec![clip(&two, 0, 30, 0)]]);
    let doc = rig.create(&t).await?;
    t.video[0].clips.push(clip(&two, 20, 30, 0));
    rig.set(&doc, &t).await?;
    match rig.raw(Request::Debug(DebugOp::CrashNow)).await {
        Err(PortError::AdapterLost(_)) => {}
        other => return Err(format!("the crash returned {other:?}")),
    }
    rig.pictures("afterwards", &doc, &t, [0, 19, 25, 40]).await?;
    rig.sound("afterwards", &doc, &t, 0..10, SOUND).await?;
    t.video[0].clips.remove(0);
    rig.set(&doc, &t).await?;
    rig.pictures("edited afterwards", &doc, &t, [0, 19, 25, 40]).await
}

/// Reads an export back: its index with the suite's own reader, its pictures and sound through the adapter.
/// `t` is a timeline that has the same as the file from frame 0.
async fn check_export(rig: &Rig, path: &std::path::Path, bytes: u64, t: &Timeline, spec: &ExportSpec) -> Done {
    let file = std::fs::read(path).map_err(err("read the export"))?;
    if file.len() as u64 != bytes {
        return Err(format!("the file has {} bytes, the adapter said {bytes}", file.len()));
    }
    let tracks = mov::read(&file).map_err(err("the index of the export"))?;
    let codecs = |kind: &[u8; 4]| tracks.iter().filter(|t| t.kind == *kind).map(|t| (t.codec, t.samples.len())).collect::<Vec<_>>();
    let pictures = codecs(b"vide");
    if pictures != spec.video.iter().map(|_| (*b"avc1", spec.frames as usize)).collect::<Vec<_>>() {
        return Err(format!("the file has the pictures {pictures:?}, expected {} in one avc1 track", spec.frames));
    }
    let sound = codecs(b"soun");
    if sound.iter().map(|s| s.0).collect::<Vec<_>>() != spec.sound.iter().map(|_| *b"mp4a").collect::<Vec<_>>() {
        return Err(format!("the file has the sound {sound:?}"));
    }

    let source = rig.vc.open(path).await.map_err(err("open the export"))?;
    if let Some(v) = &source.info.video {
        if (v.width, v.height) != (t.width, t.height) || v.rate.is_none_or(|r| !same_rate(r, t.rate)) {
            return Err(format!("the export has the wrong size or rate: {v:?}"));
        }
        if v.colour != [1, 1, 1, 0] {
            return Err(format!("the export does not say that it is BT.709: {:?}", v.colour));
        }
        let shown =
            Timeline { sound: vec![], video: vec![Track { clips: vec![clip_at(&source, 0, spec.frames, Time::ZERO)] }], ..t.clone() };
        let doc = rig.create(&shown).await?;
        rig.pictures_at("the export", &doc, t, 0..spec.frames, 0, COLOUR_EXPORTED).await?;
        rig.vc.close(doc).await.map_err(err("close the timeline"))?;
    }
    if source.info.sound.is_some() {
        let heard =
            Timeline { video: vec![], sound: vec![Track { clips: vec![clip_at(&source, 0, spec.frames, Time::ZERO)] }], ..t.clone() };
        let doc = rig.create(&heard).await?;
        let count = t.first_sample(spec.frames) as u32;
        let got = rig.vc.sound(&doc, 0, count).await.map_err(err("the sound of the export"))?;
        let films = rig.films();
        Reference::new(t, &films).check_sound_roughly(&got, 0).map_err(in_step("the export"))?;
        rig.vc.close(doc).await.map_err(err("close the timeline"))?;
    }
    // Windows does not replace a file that is open, so this lets the next export have the name.
    rig.vc.close_source(source.id).await.map_err(err("close the export"))
}

const PICTURES: Option<(VideoCodec, u32)> = Some((VideoCodec::H264, 8_000_000));
const SOUNDS: Option<(SoundCodec, u32)> = Some((SoundCodec::Aac, 256_000));

/// Two clips with a crossfade, moved so that frame `skip` comes first.
fn for_export(one: &Source, two: &Source, skip: u64) -> Timeline {
    let clips = || {
        let mut clips = vec![clip(one, 0, 20, 0), clip(two, 15, 25, 10)];
        clips[0].frames -= skip;
        clips[0].from.value += skip as i64;
        clips[1].start -= skip;
        clips
    };
    timeline(vec![clips()], vec![clips()])
}

async fn exports(rig: &Rig) -> Done {
    let workers = rig.vc.client.hello().map_or(0, |h| h.max_concurrency);
    if workers < 2 {
        return Err("an adapter that exports needs two workers, or the user cannot go on while it does".into());
    }
    let (one, two) = (rig.open("one").await?, rig.open("two").await?);
    let t = for_export(&one, &two, 0);
    let doc = rig.create(&t).await?;
    let path = rig.files.path("export.mp4");
    for (step, first, frames) in [("all of it", 0, 40), ("a part", 7, 25)] {
        let spec = ExportSpec { first, frames, video: PICTURES, sound: SOUNDS };
        let (events, mut progress) = tokio::sync::mpsc::unbounded_channel();
        let (written, drawn) =
            tokio::join!(rig.vc.export(&doc, &path, spec.clone(), Some(events)), rig.pictures("while it exports", &doc, &t, 10..20));
        drawn?;
        let bytes = written.map_err(err(step))?;
        if progress.try_recv().is_err() {
            return Err(format!("{step}: it reported no progress"));
        }
        check_export(rig, &path, bytes, &for_export(&one, &two, first), &spec).await.map_err(in_step(step))?;
    }
    Ok(())
}

async fn partial_exports(rig: &Rig) -> Done {
    let (one, two) = (rig.open("one").await?, rig.open("two").await?);
    let t = for_export(&one, &two, 0);
    let doc = rig.create(&t).await?;
    let both = ExportSpec { first: 0, frames: 12, video: PICTURES, sound: SOUNDS };
    for (step, spec) in [("pictures", ExportSpec { sound: None, ..both.clone() }), ("sound", ExportSpec { video: None, ..both.clone() })] {
        let path = rig.files.path(&format!("only-{step}.mp4"));
        let bytes = rig.vc.export(&doc, &path, spec.clone(), None).await.map_err(err(step))?;
        check_export(rig, &path, bytes, &t, &spec).await.map_err(in_step(step))?;
    }
    Ok(())
}

async fn cancelled_export(rig: &Rig) -> Done {
    let one = rig.open("one").await?;
    // An hour of black, which nothing exports before it can be cancelled.
    let t = timeline(vec![vec![clip(&one, 0, 60, 0), clip(&one, 108_000, 1, 0)]], vec![]);
    let doc = rig.create(&t).await?;
    let folder = rig.files.path("cancelled");
    std::fs::create_dir_all(&folder).map_err(err("a folder"))?;
    let path = folder.join("export.mp4");
    std::fs::write(&path, "the old file").map_err(err("the old file"))?;
    let (events, mut progress) = tokio::sync::mpsc::unbounded_channel();
    let spec = ExportSpec { first: 0, frames: t.end(), video: PICTURES, sound: None };
    tokio::select! {
        done = rig.vc.export(&doc, &path, spec, Some(events)) => return Err(format!("the export ended by itself: {}", outcome(&done))),
        _ = progress.recv() => {}
    }
    rig.pictures("after the cancel", &doc, &t, [5]).await?;
    for _ in 0..100 {
        let files: Vec<_> = std::fs::read_dir(&folder).map_err(err("list the folder"))?.flatten().map(|f| f.file_name()).collect();
        if files == ["export.mp4"] {
            let now = std::fs::read(&path).map_err(err("read the old file"))?;
            return if now == b"the old file" { Ok(()) } else { Err("the old file was replaced".into()) };
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("the unfinished file is still there after 5 s".into())
}

/// A picture in the pool as committed read leases.
pub(crate) async fn commit_picture(files: &Files, vc: &VideoClient) -> Result<Vec<Lease>, PortError> {
    let source = vc.open(&files.path("one.mov")).await?;
    let doc = vc.create(timeline(vec![vec![clip(&source, 0, 10, 0)]], vec![])).await?;
    let out = vc.pool.alloc_write()?;
    let req = Request::RenderFrame { doc: doc.id(), frame: 3, level: 0, scrub: false, out: vec![out] };
    match vc.client.call(req, CallOptions::default()).await? {
        Reply::Rendered => Ok(vec![vc.pool.seal(out)?]),
        other => Err(PortError::EngineError(format!("RenderFrame returned {other:?}"))),
    }
}
