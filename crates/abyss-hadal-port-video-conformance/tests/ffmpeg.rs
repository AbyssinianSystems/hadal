// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks the test films against a real decoder: FFmpeg has to see in them what their descriptions say.
//! Needs `ffmpeg` and `ffprobe`, which CI does not have, so it runs by hand after a change to the films:
//! `cargo test -p abyss-hadal-port-video-conformance --test ffmpeg -- --ignored`

use abyss_hadal_port_video::{Rate, Seconds};
use abyss_hadal_port_video_conformance::films::{FILMS, Film, damaged};
use abyss_hadal_port_video_conformance::mov::SCALE;
use std::path::Path;
use std::process::{Command, Output};

fn run(program: &str, args: &[&str], file: &Path, rest: &[&str]) -> Output {
    let out = Command::new(program).args(["-v", "error"]).args(args).arg(file).args(rest).output();
    out.unwrap_or_else(|e| panic!("{program}: {e}"))
}

fn clean(out: Output, what: &str) -> Vec<u8> {
    assert!(out.status.success() && out.stderr.is_empty(), "{what}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn pictures(film: &Film, file: &Path) {
    let (w, h) = film.shown_size();
    let (w, h) = (w as usize, h as usize);
    let full = film.colour.is_some_and(|c| c[3] == 1);
    // FFmpeg's own name for the format as it is, or it would convert the range.
    let format = if full { "yuvj420p" } else { "yuv420p" };
    let as_is = ["-fps_mode", "passthrough", "-enc_time_base", "1/90000", "-pix_fmt", format, "-f", "rawvideo", "-"];
    let raw = clean(run("ffmpeg", &["-i"], file, &as_is), film.name);
    let frames: Vec<_> = raw.chunks(w * h * 3 / 2).collect();
    assert_eq!(frames.len(), film.pictures(), "{}", film.name);
    for (n, frame) in frames.iter().enumerate() {
        let want = film.paint(n);
        for (x, y) in (0..h).step_by(4).flat_map(|y| (0..w).step_by(4).map(move |x| (x, y))) {
            let stored = if film.turned { want.at(y, film.size.1 - 1 - x) } else { want.at(x, y) };
            let c = w * h + y / 2 * (w / 2) + x / 2;
            let got = [frame[y * w + x], frame[c], frame[c + w * h / 4]];
            // Turning moves colour samples by half a pixel, so only look inside blocks then.
            let inside = !film.turned || (4..=11).contains(&(x % 16)) && (4..=11).contains(&(y % 16));
            assert!(!inside || got == stored, "{} {n} ({x}, {y}): {got:?}, expected {stored:?}", film.name);
        }
    }
    let show = ["-select_streams", "v", "-show_entries", "frame=pts_time", "-of", "csv=p=0"];
    let times = String::from_utf8(clean(run("ffprobe", &show, file, &[]), film.name)).unwrap();
    let times: Vec<f64> = times.split_whitespace().map(|t| t.trim_end_matches(',').parse().unwrap()).collect();
    let want: Vec<_> = film.times[..film.pictures()].iter().map(|t| f64::from(*t) / f64::from(SCALE)).collect();
    assert_eq!(times.len(), want.len());
    assert!(times.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-5), "{}: {times:?}, expected {want:?}", film.name);
    let show = ["-select_streams", "v", "-show_entries", "stream=color_range,color_space", "-of", "csv=p=0"];
    let colour = String::from_utf8(clean(run("ffprobe", &show, file, &[]), film.name)).unwrap();
    let want = match film.colour {
        None => "unknown,unknown",
        Some([.., 6, _]) => "tv,smpte170m",
        Some([.., 1]) => "pc,bt709",
        Some(_) => "tv,bt709",
    };
    assert_eq!(colour.trim().trim_end_matches(','), want, "{}", film.name);
}

fn sound(film: &Film, file: &Path) {
    let (rate, channels) = film.sound.unwrap();
    let raw = clean(run("ffmpeg", &["-i"], file, &["-vn", "-f", "s16le", "-"]), film.name);
    let samples: Vec<_> = raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    assert_eq!(samples.len(), film.sound_length() * channels as usize, "{}", film.name);
    for (i, s) in samples.chunks(channels.into()).enumerate() {
        let want = film.sound_at(Seconds::of(i as i64, Rate::new(rate, 1)));
        assert!(s.iter().zip(want).all(|(s, w)| (f64::from(*s) / 32768.0 - w).abs() < 1e-4), "{} sample {i}", film.name);
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn ffmpeg_sees_the_films_as_described() {
    let dir = tempfile::tempdir().unwrap();
    for film in FILMS.iter() {
        for index_first in [false, true] {
            let file = dir.path().join("film.mov");
            std::fs::write(&file, film.file(index_first).bytes).unwrap();
            if film.pictures() > 0 {
                pictures(film, &file);
            }
            if film.sound.is_some() {
                sound(film, &file);
            }
        }
    }
}

/// The damaged films are damaged for a real decoder too.
#[test]
#[ignore = "needs ffmpeg"]
fn ffmpeg_reports_the_damage() {
    let dir = tempfile::tempdir().unwrap();
    let decode = |bytes: Vec<u8>| {
        let file = dir.path().join("film.mov");
        std::fs::write(&file, bytes).unwrap();
        run("ffmpeg", &["-i"], &file, &["-an", "-fps_mode", "passthrough", "-f", "null", "-"])
    };
    for (what, bytes) in [("half", damaged::half().0), ("one picture", damaged::one_picture())] {
        let out = decode(bytes);
        assert!(!out.stderr.is_empty(), "{what}: FFmpeg saw nothing wrong");
    }
    for (name, bytes) in damaged::hopeless() {
        assert!(!decode(bytes).status.success(), "{name} opened");
    }
}
