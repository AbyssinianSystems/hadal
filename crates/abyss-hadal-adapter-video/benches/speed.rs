// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! How long a user waits, on a file of your own: `cargo bench -p abyss-hadal-adapter-video -- FILE`.
//! The numbers for `docs/design-video-port.md` come from here. The adapter runs as its own program.

#[cfg(not(ffmpeg))]
fn main() {
    eprintln!("built without FFmpeg");
}

#[cfg(ffmpeg)]
#[path = "../tests/common/mod.rs"]
mod common;

#[cfg(ffmpeg)]
fn main() {
    let file = std::env::args().skip(1).find(|a| !a.starts_with("--")).expect("name a video file");
    tokio::runtime::Runtime::new().unwrap().block_on(speed::measure(file.as_ref()));
}

#[cfg(ffmpeg)]
mod speed {
    use abyss_hadal_port_video::*;
    use port_harness::conformance::Transport;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn show(what: &str, mut took: Vec<Duration>) {
        took.sort();
        let at = |part: usize| took[(took.len() - 1) * part / 100].as_secs_f64() * 1000.0;
        println!("{what:<44} p50 {:7.1} ms  p99 {:7.1} ms  worst {:7.1} ms", at(50), at(99), at(100));
    }

    pub async fn measure(path: &Path) {
        let v = VideoClient::start(super::common::launch(Transport::Process, false)).await.unwrap();
        let source = v.open(path).await.unwrap();
        let info = source.info.video.clone().expect("the file has no pictures");
        let rate = info.rate.unwrap_or(Rate::new(30, 1));
        let length = info.duration.seconds().steps(rate.num).0 as u64 / u64::from(rate.den);
        let clip = |id, start, frames, from: u64| Clip {
            id: ClipId(id),
            source: source.id,
            start,
            frames,
            from: Time { value: (from * u64::from(rate.den)) as i64, rate: Rate::new(rate.num, 1) },
        };
        let timeline = |clips: Vec<Clip>| {
            let has = source.info.sound.is_some();
            let sound = clips.iter().filter(|_| has).map(|c| Clip { id: ClipId(c.id.0 + 1000), ..c.clone() }).collect();
            let (width, height) = (info.width & !1, info.height & !1);
            let video = vec![Track { clips }];
            Timeline { width, height, rate, sample_rate: 48_000, video, sound: vec![Track { clips: sound }] }
        };
        println!("{} x {}, {length} pictures", info.width, info.height);
        let jump = |i: u64| (i * i * 31 + i * 101 + 17) % length;

        let doc = v.create(timeline(vec![clip(1, 0, length, 0)])).await.unwrap();
        for level in [0, 1] {
            let mut took = vec![];
            for i in 0..60 {
                let start = Instant::now();
                v.picture(&doc, jump(i), level).await.unwrap();
                took.push(start.elapsed());
            }
            show(&format!("jumps, 1/{} of the size", 1 << level), took);
        }

        // Ten cuts a second apart, to places that are far from one another.
        let second = u64::from(rate.num.div_ceil(rate.den));
        let cuts = (0..10).map(|i| clip(i + 1, i * second, second, jump(i * 13 + 5).min(length - second))).collect();
        v.set_timeline(&doc, timeline(cuts)).await.unwrap();
        let start = Instant::now();
        v.picture(&doc, 0, 0).await.unwrap();
        println!("{:<44} {:.1} ms", "the picture after an edit", start.elapsed().as_secs_f64() * 1000.0);
        // Each picture is asked for some pictures before it is due, as a player does.
        const EARLY: u64 = 3;
        // No larger than a window that is 1920 wide.
        let level = (0..MAX_LEVEL).find(|l| info.width >> l <= 1920).unwrap_or(0);
        let time = |n: u64| Duration::from_secs_f64(n as f64 * f64::from(rate.den) / f64::from(rate.num));
        let doc = std::sync::Arc::new(doc);
        let begin = Instant::now();
        let mut asked = vec![];
        for n in 0..10 * second {
            tokio::time::sleep(time(n).saturating_sub(begin.elapsed())).await;
            let (v, doc, start) = (v.clone(), doc.clone(), Instant::now());
            asked.push(tokio::spawn(async move {
                v.picture(&doc, n, level).await.unwrap();
                (start.elapsed(), begin.elapsed())
            }));
        }
        let (mut all, mut at_cuts, mut late) = (vec![], vec![], 0);
        for (n, picture) in (0..).zip(asked) {
            let (took, done) = picture.await.unwrap();
            late += usize::from(done > time(n + EARLY));
            if n % second == 0 && n > 0 { &mut at_cuts } else { &mut all }.push(took);
        }
        println!(
            "playback: {late} of {} pictures late, 1/{} of the size, asked for {EARLY} pictures ahead",
            all.len() + at_cuts.len(),
            1 << level
        );
        show("playback, each picture", all);
        show("playback, the first picture after a cut", at_cuts);

        let out = std::env::temp_dir().join(format!("hadal-speed-{}.mp4", std::process::id()));
        let spec = ExportSpec {
            first: 0,
            frames: 5 * second,
            video: Some((VideoCodec::H264, 20_000_000)),
            sound: source.info.sound.as_ref().map(|_| (SoundCodec::Aac, 192_000)),
        };
        let start = Instant::now();
        v.export(&doc, &out, spec, None).await.unwrap();
        println!("{:<44} {:.0} frames a second", "export", (5 * second) as f64 / start.elapsed().as_secs_f64());
        std::fs::remove_file(out).unwrap();
    }
}
