// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Files as real encoders write them: H.264 with pictures out of order and AAC sound. The port's suite
//! has only films of its own plain making and PCM. The adapter's export makes these.
#![cfg(ffmpeg)]

mod common;

use abyss_hadal_port_video::*;
use abyss_hadal_port_video_conformance::films::{Film, film_called};
use abyss_hadal_port_video_conformance::mov;
use port_harness::PortError;
use port_harness::conformance::Transport;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FPS: u64 = 30;
const FRAMES: u64 = 240;
/// Sound samples to a frame of the timeline.
const SAMPLES: u64 = 48_000 / FPS;

struct Set {
    dir: tempfile::TempDir,
    video: VideoClient,
}

fn clip(id: u64, source: &Source, start: u64, frames: u64, from: i64) -> Clip {
    Clip { id: ClipId(id), source: source.id, start, frames, from: Time { value: from, rate: Rate::new(FPS as u32, 1) } }
}

fn timeline(clips: Vec<Clip>) -> Timeline {
    let sound = clips.iter().map(|c| Clip { id: ClipId(c.id.0 + 1_000_000), ..c.clone() }).collect();
    let (video, sound) = (vec![Track { clips }], vec![Track { clips: sound }]);
    Timeline { width: 128, height: 64, rate: Rate::new(FPS as u32, 1), sample_rate: 48_000, video, sound }
}

impl Set {
    async fn new() -> Set {
        let video = VideoClient::start(common::launch(Transport::InProcess, false)).await.unwrap();
        Set { dir: tempfile::tempdir().unwrap(), video }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// A film of eight seconds, encoded.
    async fn encoded(&self) -> PathBuf {
        let film = Film { name: "encoded", times: (0..=FRAMES as u32).map(|n| n * 3000).collect(), ..film_called("one").clone() };
        let (raw, to) = (self.path("raw.mov"), self.path("encoded.mp4"));
        std::fs::write(&raw, film.file(false).bytes).unwrap();
        let source = self.video.open(&raw).await.unwrap();
        let doc = self.video.create(timeline(vec![clip(1, &source, 0, FRAMES, 0)])).await.unwrap();
        let spec =
            ExportSpec { first: 0, frames: FRAMES, video: Some((VideoCodec::H264, 600_000)), sound: Some((SoundCodec::Aac, 192_000)) };
        self.video.export(&doc, &to, spec, None).await.unwrap();
        self.video.close(doc).await.unwrap();
        to
    }

    /// The file alone on a timeline.
    async fn open(&self, path: &Path) -> Result<(Source, VideoDoc), PortError> {
        let source = self.video.open(path).await?;
        let doc = self.video.create(timeline(vec![clip(1, &source, 0, FRAMES, 0)])).await?;
        Ok((source, doc))
    }

    async fn in_order(&self, doc: &VideoDoc, frames: u64) -> Vec<Result<Picture, PortError>> {
        let mut out = vec![];
        for n in 0..frames {
            out.push(self.video.picture(doc, n, 0).await);
        }
        out
    }
}

fn track(file: &[u8], kind: &[u8; 4]) -> mov::TrackIndex {
    mov::read(file).unwrap().into_iter().find(|t| t.kind == *kind).unwrap()
}

/// Numbers that look random and are the same each time.
struct Dice(u64);
impl Dice {
    fn next(&mut self, below: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % below
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn jumps_show_the_picture_that_playback_shows() {
    let set = Set::new().await;
    let path = set.encoded().await;
    // The encoder stored pictures out of order, or this tests nothing.
    let index = track(&std::fs::read(&path).unwrap(), b"vide");
    assert!(index.samples.windows(2).any(|s| s[1].show < s[0].show));
    let (_, doc) = set.open(&path).await.unwrap();
    let played: Vec<_> = set.in_order(&doc, FRAMES).await.into_iter().map(Result::unwrap).collect();
    assert!(played.windows(2).all(|p| p[0] != p[1]), "every picture has its own number");
    let mut dice = Dice(1);
    for i in 0..150 {
        let n = dice.next(FRAMES);
        // A decoder that was never anywhere else, now and then.
        let fresh = if i % 10 == 0 { Some(set.open(&path).await.unwrap().1) } else { None };
        let got = set.video.picture(fresh.as_ref().unwrap_or(&doc), n, 0).await.unwrap();
        let is = played.iter().position(|p| *p == got);
        assert_eq!(is, Some(n as usize), "jump {i}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn aac_is_right_from_the_first_sample_after_a_jump() {
    let set = Set::new().await;
    let path = set.encoded().await;
    let (_, doc) = set.open(&path).await.unwrap();
    let mut played = vec![];
    for n in 0..FRAMES {
        played.extend(set.video.sound(&doc, n * SAMPLES, SAMPLES as u32).await.unwrap());
    }
    // It is the sound of the film, and where it belongs.
    let film = film_called("one");
    let off = |i: usize| (f64::from(played[i * 2]) - film.sound_at(Seconds::of(i as i64, Rate::new(48_000, 1)))[0]).abs();
    let worst = (0..48_000).map(off).fold(0.0, f64::max);
    println!("off by {worst} in the first second");
    assert!(worst < 0.05, "off by {worst}");
    let mut dice = Dice(2);
    let mut worst = 0f32;
    for i in 0..150 {
        let first = dice.next(FRAMES * SAMPLES - 700);
        let fresh = if i % 5 == 0 { Some(set.open(&path).await.unwrap().1) } else { None };
        let got = set.video.sound(fresh.as_ref().unwrap_or(&doc), first, 700).await.unwrap();
        let want = &played[first as usize * 2..][..1400];
        worst = got.iter().zip(want).map(|(a, b)| (a - b).abs()).fold(worst, f32::max);
    }
    println!("after jumps off by {worst}");
    assert!(worst < 1e-5, "after a jump off by {worst}");
}

/// `bytes` with something else at some places, as a file of its own on a timeline.
async fn altered(set: &Set, name: &str, whole: &[u8], change: impl FnOnce(&mut [u8])) -> (Source, VideoDoc) {
    let mut bytes = whole.to_vec();
    change(&mut bytes);
    let path = set.path(name);
    std::fs::write(&path, bytes).unwrap();
    set.open(&path).await.unwrap()
}

/// Which pictures fail, and which come out different without an error.
fn judge(got: &[Result<Picture, PortError>], clean: &[Picture]) -> (Vec<usize>, Vec<usize>) {
    let failed = (0..got.len()).filter(|&n| got[n].is_err()).collect();
    (failed, (0..got.len()).filter(|&n| got[n].as_ref().is_ok_and(|g| *g != clean[n])).collect())
}

#[tokio::test(flavor = "multi_thread")]
async fn pictures_that_are_not_there_are_errors() {
    let set = Set::new().await;
    let whole = std::fs::read(set.encoded().await).unwrap();
    let (_, doc) = set.open(&set.path("encoded.mp4")).await.unwrap();
    let clean: Vec<_> = set.in_order(&doc, FRAMES).await.into_iter().map(Result::unwrap).collect();
    let index = track(&whole, b"vide");
    let mut dice = Dice(4);
    for i in 0..12 {
        // As a bad block on a disk leaves it: nothing where the picture was.
        let n = dice.next(index.samples.len() as u64) as usize;
        let lost = index.samples[n];
        let (_, doc) = altered(&set, &format!("lost{i}.mp4"), &whole, |b| b[lost.at as usize..][..lost.len as usize].fill(0)).await;
        let (failed, wrong) = judge(&set.in_order(&doc, FRAMES).await, &clean);
        assert!(wrong.is_empty(), "picture {n} of {lost:?} is lost, and {wrong:?} are wrong without an error");
        let shown = (lost.show / i64::from(lost.lasts)) as usize;
        assert!(failed.contains(&shown), "{failed:?} lack {shown}");
        // It ends with the next key picture.
        let next = index.samples[n + 1..].iter().find(|s| s.key).map_or(FRAMES as usize, |s| (s.show / i64::from(s.lasts)) as usize);
        assert!(failed.iter().all(|&f| f < next), "{failed:?} go on after {next}");
        // Jumps give the same answers.
        let (_, doc) = set.open(&set.path(&format!("lost{i}.mp4"))).await.unwrap();
        for _ in 0..20 {
            let n = dice.next(FRAMES) as usize;
            let got = set.video.picture(&doc, n as u64, 0).await;
            assert_eq!(got.is_err(), failed.contains(&n), "a jump to {n}: {:?}", got.err());
        }
    }
}

/// H.264 in MP4 has no checksums, so nobody can tell every changed byte. Most can be told.
#[tokio::test(flavor = "multi_thread")]
async fn most_changed_bytes_are_errors() {
    let set = Set::new().await;
    let whole = std::fs::read(set.encoded().await).unwrap();
    let (_, doc) = set.open(&set.path("encoded.mp4")).await.unwrap();
    let clean: Vec<_> = set.in_order(&doc, FRAMES).await.into_iter().map(Result::unwrap).collect();
    let index = track(&whole, b"vide");
    let mut dice = Dice(3);
    let mut missed = 0;
    const FILES: usize = 40;
    for i in 0..FILES {
        let sample = index.samples[dice.next(index.samples.len() as u64) as usize];
        let len = 1 + dice.next(16);
        let at = sample.at + dice.next(u64::from(sample.len).saturating_sub(len).max(1));
        let noise = |b: &mut [u8]| b[at as usize..(at + len) as usize].iter_mut().for_each(|b| *b ^= 1 + dice.next(255) as u8);
        let (_, doc) = altered(&set, &format!("changed{i}.mp4"), &whole, noise).await;
        let (_, wrong) = judge(&set.in_order(&doc, FRAMES).await, &clean);
        missed += usize::from(!wrong.is_empty());
    }
    println!("{missed} of {FILES} files show a wrong picture without an error");
    assert!(missed <= FILES / 2, "{missed} of {FILES}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sound_that_is_not_there_is_an_error() {
    let set = Set::new().await;
    let whole = std::fs::read(set.encoded().await).unwrap();
    let index = track(&whole, b"soun");
    for (i, n) in [40, 171, 300].into_iter().enumerate() {
        let lost = index.samples[n];
        let (_, doc) = altered(&set, &format!("mute{i}.mp4"), &whole, |b| b[lost.at as usize..][..lost.len as usize].fill(0)).await;
        let first = lost.show as u64;
        println!("{n}: {:?}", set.video.sound(&doc, first, 512).await.map(|s| s[..6].to_vec()));
        assert!(set.video.sound(&doc, first, 512).await.is_err(), "piece {n}");
        // Long after it all is well.
        set.video.sound(&doc, first + 48_000, 512).await.unwrap();
    }
}

/// Files that say less than an MP4 file does, made by `tests/files/make`: pictures that need the group
/// before and no index, time stamps in whole milliseconds, and pictures without a time to show.
#[tokio::test(flavor = "multi_thread")]
async fn jumps_are_exact_in_other_kinds_of_file() {
    let set = Set::new().await;
    for name in ["open-groups.ts", "coarse.mkv", "no-times.avi", "no-times-h264.avi"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files").join(name);
        let frames = 85;
        let (_, doc) = set.open(&path).await.unwrap();
        let played: Vec<_> = set.in_order(&doc, frames).await.into_iter().map(|p| p.unwrap_or_else(|e| panic!("{name}: {e}"))).collect();
        // The pictures of some start a little after their sound.
        assert!(played[3..].windows(2).all(|p| p[0] != p[1]), "{name}: every picture is another");
        let mut sound = vec![];
        for n in 0..frames {
            sound.extend(set.video.sound(&doc, n * SAMPLES, SAMPLES as u32).await.unwrap());
        }
        assert!(sound[9600..].chunks(4800).all(|s| s.iter().any(|v| v.abs() > 0.1)), "{name} is silent");
        let mut dice = Dice(6);
        for i in 0..60 {
            let n = dice.next(frames);
            let fresh = if i % 4 == 0 { Some(set.open(&path).await.unwrap().1) } else { None };
            let on = fresh.as_ref().unwrap_or(&doc);
            let got = set.video.picture(on, n, 0).await.unwrap_or_else(|e| panic!("{name}, a jump to {n}: {e}"));
            assert!(got == played[n as usize], "{name}, a jump to {n}: it shows {:?}", played.iter().position(|p| *p == got));
            let first = dice.next((frames - 1) * SAMPLES);
            let got = set.video.sound(on, first, 500).await.unwrap();
            let off = got.iter().zip(&sound[first as usize * 2..]).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(off < 1e-4, "{name}: the sound at {first} is off by {off}");
        }
    }
}

/// Exports the first frames of a timeline.
async fn export(set: &Set, doc: &VideoDoc, frames: u64) -> Result<(), PortError> {
    let spec = ExportSpec { first: 0, frames, video: Some((VideoCodec::H264, 600_000)), sound: Some((SoundCodec::Aac, 192_000)) };
    set.video.export(doc, &set.path("out.mp4"), spec, None).await.map(|_| ())
}

/// Matroska and MPEG-TS do not say where each track ends. That a file ends too early must show anyway.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_stops_in_the_middle_is_an_error() {
    let set = Set::new().await;
    let frames = 85;
    let last = (frames - 1) * SAMPLES;
    for name in ["open-groups.ts", "coarse.mkv", "no-times.avi"] {
        let whole = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files").join(name)).unwrap();
        let half = &whole[..whole.len() / 2];
        let path = set.path(name);
        std::fs::write(&path, &whole).unwrap();
        let (_, doc) = set.open(&path).await.unwrap();
        let clean: Vec<_> = set.in_order(&doc, frames).await.into_iter().map(Result::unwrap).collect();
        let sound = set.video.sound(&doc, last, 500).await.unwrap();
        export(&set, &doc, frames).await.unwrap();

        // It stops while it is open, as on a drive that is pulled out. Some of it is read by then.
        let (_, doc) = set.open(&path).await.unwrap();
        set.video.picture(&doc, 0, 0).await.unwrap();
        set.video.sound(&doc, 0, 500).await.unwrap();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(half.len() as u64).unwrap();
        let (failed, wrong) = judge(&set.in_order(&doc, frames).await, &clean);
        assert!(wrong.is_empty(), "{name}: {wrong:?} are wrong without an error");
        assert!(failed.contains(&84) && !failed.contains(&10), "{name}: {failed:?}");
        assert!(set.video.sound(&doc, last, 500).await.is_err(), "{name}: silence");
        assert!(export(&set, &doc, frames).await.is_err(), "{name}: an export of half a file");
        // When it is back, so are the pictures.
        std::fs::write(&path, &whole).unwrap();
        assert!(set.video.picture(&doc, 84, 0).await.unwrap() == clean[84], "{name}");
        assert!(set.video.sound(&doc, last, 500).await.unwrap() == sound, "{name}");

        // Half a copy. The other two do not know their length, so there it is a file of half the length.
        if name != "coarse.mkv" {
            continue;
        }
        let path = set.path(&format!("half-{name}"));
        std::fs::write(&path, half).unwrap();
        let (_, doc) = set.open(&path).await.unwrap();
        let (failed, wrong) = judge(&set.in_order(&doc, frames).await, &clean);
        assert!(wrong.is_empty(), "half of {name}: {wrong:?} are wrong without an error");
        assert!(failed.contains(&84) && !failed.contains(&10), "half of {name}: {failed:?}");
        assert!(set.video.sound(&doc, last, 500).await.is_err(), "half of {name}: silence");
        assert!(export(&set, &doc, frames).await.is_err(), "an export of half of {name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timeline_of_hundreds_of_clips_and_files() {
    let set = Set::new().await;
    let path = set.encoded().await;
    let (_, alone) = set.open(&path).await.unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let mut files = vec![];
    for i in 0..100 {
        let path = set.path(&format!("file{i}.mp4"));
        std::fs::write(&path, &bytes).unwrap();
        files.push(set.video.open(&path).await.unwrap());
    }
    let from = |i: u64| i * 37 % (FRAMES - 4);
    let clips = (0..600).map(|i| clip(i, &files[i as usize % 100], i * 4, 4, from(i) as i64)).collect();
    let doc = set.video.create(timeline(clips)).await.unwrap();
    let mut dice = Dice(5);
    for _ in 0..300 {
        let n = dice.next(2400);
        let want = from(n / 4) + n % 4;
        let got = set.video.picture(&doc, n, 0).await.unwrap();
        assert!(got == set.video.picture(&alone, want, 0).await.unwrap(), "frame {n}");
        let got = set.video.sound(&doc, n * SAMPLES, SAMPLES as u32).await.unwrap();
        assert!(got == set.video.sound(&alone, want * SAMPLES, SAMPLES as u32).await.unwrap(), "the sound of frame {n}");
    }
}

/// Closing everything while clips are made ready must not leave their files open.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn closed_files_do_not_stay_open() {
    let set = Set::new().await;
    // One key picture, so each clip takes long to get ready.
    let times = (0..=300).map(|n| n * 3000).collect();
    let film = Film { size: (640, 352), group: 1000, times, sound: None, ..film_called("one").clone() };
    let bytes = film.file(false).bytes;
    let mut sources = vec![];
    for i in 0..5 {
        let path = set.path(&format!("slow{i}.mov"));
        std::fs::write(&path, &bytes).unwrap();
        sources.push(set.video.open(&path).await.unwrap());
    }
    let mut t = timeline((0..5).map(|i| clip(i, &sources[i as usize], i * 10, 10, i64::from(i > 0) * 290)).collect());
    t.sound.clear();
    let doc = set.video.create(t).await.unwrap();
    set.video.picture(&doc, 0, 0).await.unwrap();
    set.video.close(doc).await.unwrap();
    for s in sources {
        set.video.close_source(s.id).await.unwrap();
    }
    let open = || {
        let files = std::fs::read_dir("/proc/self/fd").unwrap().filter_map(|f| std::fs::read_link(f.ok()?.path()).ok());
        files.filter(|f| f.starts_with(set.dir.path())).count()
    };
    let start = Instant::now();
    while open() > 0 {
        assert!(start.elapsed() < Duration::from_secs(5), "{} files are still open", open());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    println!("all closed after {:?}", start.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_clip_is_ready_before_its_cut() {
    let set = Set::new().await;
    // One key picture, so the end of the file takes long to get to.
    let times = (0..=300).map(|n| n * 3000).collect();
    let film = Film { size: (640, 352), group: 1000, times, sound: None, ..film_called("one").clone() };
    let path = set.path("slow.mov");
    std::fs::write(&path, film.file(false).bytes).unwrap();
    let mut took = vec![];
    for wait in [0, 1500] {
        // A new source has no open decoder.
        let source = set.video.open(&path).await.unwrap();
        let mut t = timeline(vec![clip(1, &source, 0, 30, 0), clip(2, &source, 30, 10, 290)]);
        t.sound.clear();
        let doc = set.video.create(t).await.unwrap();
        if wait > 0 {
            set.video.picture(&doc, 0, 0).await.unwrap();
            tokio::time::sleep(Duration::from_millis(wait)).await;
        }
        let start = Instant::now();
        set.video.picture(&doc, 30, 0).await.unwrap();
        took.push(start.elapsed());
    }
    println!("the first picture after the cut: {:?} when jumped to, {:?} in playback", took[0], took[1]);
    assert!(took[1] < took[0] / 3, "{took:?}");
}
