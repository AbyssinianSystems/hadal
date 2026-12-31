// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The test films. Each picture carries the film's and its own number as black and white blocks, over
//! colours that show a wrong conversion. The sound rises in pitch, so no two moments of it are alike.
//! Everything about them follows from a [`Film`], so the suite knows what each has to look and sound like.

use crate::h264::{self, Yuv};
use crate::mov::{self, SCALE, SoundTrack, VideoTrack, Written};
use abyss_hadal_port_video::{Rate, Seconds};
use std::sync::LazyLock;

#[derive(Clone, Debug)]
pub struct Film {
    pub name: &'static str,
    /// 1 to 15.
    pub number: u8,
    /// As stored. No pictures: 0.
    pub size: (usize, usize),
    /// When each picture shows, in 1/[`SCALE`] seconds, then when the last one ends.
    pub times: Vec<u32>,
    /// Pictures from one key picture to the next.
    pub group: usize,
    /// `None`: the file does not say.
    pub colour: Option<[u8; 4]>,
    pub turned: bool,
    /// Samples a second, channels.
    pub sound: Option<(u32, u16)>,
}

const BT709: [u8; 4] = [1, 1, 1, 0];
pub const SIZE: (usize, usize) = (128, 64);

/// `count` pictures at one every `step`.
fn even(count: u32, step: u32) -> Vec<u32> {
    (0..=count).map(|n| n * step).collect()
}

fn film(name: &'static str, number: u8, times: Vec<u32>) -> Film {
    Film { name, number, size: SIZE, times, group: 12, colour: Some(BT709), turned: false, sound: Some((48_000, 2)) }
}

pub static FILMS: LazyLock<Vec<Film>> = LazyLock::new(|| {
    let bumpy = |n: u32| n * 3000 + [0, 1100, 400, 2500, 0, 1900][n as usize % 6];
    vec![
        film("one", 1, even(60, 3000)),
        film("two", 2, even(60, 3000)),
        // Key pictures far apart, as many programs write them.
        Film { group: 120, sound: None, ..film("long", 3, even(130, 3000)) },
        film("25", 4, even(50, 3600)),
        film("ntsc", 5, even(60, 3003)),
        Film { sound: None, ..film("uneven", 6, (0..=48).map(bumpy).collect()) },
        Film { turned: true, ..film("turned", 7, even(24, 3000)) },
        Film { colour: Some([6, 6, 6, 0]), sound: None, ..film("bt601", 8, even(12, 3000)) },
        Film { colour: Some([1, 1, 1, 1]), sound: None, ..film("full", 9, even(12, 3000)) },
        Film { colour: None, sound: None, ..film("untagged", 10, even(12, 3000)) },
        Film { size: (128, 32), ..film("wide", 11, even(60, 3000)) },
        Film { sound: Some((44_100, 1)), ..film("mono", 12, even(60, 3000)) },
        Film { size: (0, 0), ..film("sound", 13, even(60, 3000)) },
    ]
});

pub fn film_called(name: &str) -> &'static Film {
    FILMS.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no film is called {name}"))
}

/// Within what screens can show, so that no conversion clips them.
const COLOURS: [[u8; 3]; 6] = [[81, 100, 200], [145, 70, 60], [60, 200, 110], [120, 128, 128], [170, 90, 150], [100, 160, 100]];

impl Film {
    pub fn pictures(&self) -> usize {
        if self.size.0 == 0 { 0 } else { self.times.len() - 1 }
    }

    /// Size as shown.
    pub fn shown_size(&self) -> (u32, u32) {
        let (w, h) = (self.size.0 as u32, self.size.1 as u32);
        if self.turned { (h, w) } else { (w, h) }
    }

    pub fn paint(&self, n: usize) -> Yuv {
        let mut p = Yuv::new(self.size.0, self.size.1);
        let (black, white) = if self.colour.is_some_and(|c| c[3] == 1) { (0, 255) } else { (16, 235) };
        let code = usize::from(self.number) << 12 | n;
        for bit in 0..16 {
            p.fill(bit, [if code >> bit & 1 == 1 { white } else { black }, 128, 128]);
        }
        for block in 16..self.size.0 * self.size.1 / 256 {
            let (row, column) = (block / 8, block % 8);
            let still = COLOURS[block % 6];
            p.fill(block, if row == 3 && column == n % 8 { [white, 128, 128] } else { still });
        }
        p
    }

    /// The matrix in use. Without one, small pictures are taken for television of old.
    fn is_bt601(&self) -> bool {
        self.colour.map_or(self.size.1 <= 576, |c| c[2] == 6)
    }

    /// The colour, 0 to 255, at a pixel of picture `n` as shown.
    pub fn rgb(&self, picture: &Yuv, (x, y): (usize, usize)) -> [f64; 3] {
        let (x, y) = if self.turned { (y, self.size.1 - 1 - x) } else { (x, y) };
        let full = self.colour.is_some_and(|c| c[3] == 1);
        to_rgb(picture.at(x, y), self.is_bt601(), full)
    }

    /// The picture on screen at a position in the file. `None` before the first and after the last.
    pub fn at(&self, t: Seconds) -> Option<usize> {
        let units = t.steps(SCALE).0;
        let next = self.times.iter().position(|&s| i64::from(s) > units)?;
        if self.pictures() == 0 { None } else { next.checked_sub(1) }
    }

    /// Sound samples in the file.
    pub fn sound_length(&self) -> usize {
        let end = self.times.last().copied().unwrap_or(0);
        self.sound.map_or(0, |(rate, _)| (u64::from(end) * u64::from(rate) / u64::from(SCALE)) as usize)
    }

    /// The sound at a position in the file, left and right.
    pub fn sound_at(&self, t: Seconds) -> [f64; 2] {
        let Some((rate, channels)) = self.sound else { return [0.0; 2] };
        if t < Seconds::of(0, Rate::new(1, 1)) || t >= Seconds::of(self.sound_length() as i64, Rate::new(rate, 1)) {
            return [0.0; 2];
        }
        let left = self.wave(t.as_f64(), 0);
        [left, if channels == 1 { left } else { self.wave(t.as_f64(), 1) }]
    }

    fn wave(&self, t: f64, channel: u16) -> f64 {
        let low = 250.0 + 40.0 * f64::from(self.number) + 90.0 * f64::from(channel);
        // It starts at its loudest, so a missing first sample shows.
        0.25 * (std::f64::consts::TAU * (low * t + 60.0 * t * t)).cos()
    }

    pub fn video_track(&self) -> Option<VideoTrack> {
        let pictures: Vec<_> = (0..self.pictures()).map(|n| self.paint(n)).collect();
        (!pictures.is_empty()).then(|| VideoTrack {
            width: self.size.0 as u32,
            height: self.size.1 as u32,
            avcc: h264::avcc(self.size.0, self.size.1, self.colour),
            colour: self.colour,
            turned: self.turned,
            times: self.times.clone(),
            samples: h264::encode(&pictures, self.group).into_iter().map(|c| (c.shown, c.key, c.data)).collect(),
        })
    }

    pub fn sound_track(&self) -> Option<SoundTrack> {
        let (rate, channels) = self.sound?;
        let sample = |i: usize, c| (self.wave(i as f64 / f64::from(rate), c) * 32768.0).round() as i16;
        let samples = (0..self.sound_length()).flat_map(|i| (0..channels).map(move |c| sample(i, c))).collect();
        Some(SoundTrack { codec: *b"sowt", rate, channels, samples })
    }

    pub fn file(&self, index_first: bool) -> Written {
        mov::write(self.video_track().as_ref(), self.sound_track().as_ref(), index_first)
    }
}

/// ITU-R BT.601 and BT.709, 8 bits.
pub fn to_rgb([y, cb, cr]: [u8; 3], bt601: bool, full: bool) -> [f64; 3] {
    let (kr, kb) = if bt601 { (0.299, 0.114) } else { (0.2126, 0.0722) };
    let (low, luma, chroma) = if full { (0.0, 255.0, 255.0) } else { (16.0, 219.0, 224.0) };
    let y = (f64::from(y) - low) / luma;
    let (cb, cr) = ((f64::from(cb) - 128.0) / chroma, (f64::from(cr) - 128.0) / chroma);
    let r = y + 2.0 * (1.0 - kr) * cr;
    let b = y + 2.0 * (1.0 - kb) * cb;
    let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
    [r, g, b].map(|v| v.clamp(0.0, 1.0) * 255.0)
}

/// Film "one" with something wrong with it.
pub mod damaged {
    use super::*;

    /// The picture that is damaged in [`one_picture`], in the order shown: the key picture of the third group.
    pub const PICTURE: usize = 24;

    /// Without its second half. The index is in front, so it opens. Also says how many pictures, in the
    /// order of storage, are whole.
    pub fn half() -> (Vec<u8>, usize) {
        let mut w = film_called("one").file(true);
        let (at, len) = w.pictures[30];
        w.bytes.truncate(at + len / 2);
        (w.bytes, 30)
    }

    /// With junk in place of one key picture.
    pub fn one_picture() -> Vec<u8> {
        let mut w = film_called("one").file(true);
        // A key picture is stored where it is shown.
        let (at, len) = w.pictures[PICTURE];
        w.bytes[at..at + len].iter_mut().enumerate().for_each(|(i, b)| *b = (i * 31 % 251) as u8 | 0x80);
        w.bytes
    }

    /// Files that cannot be opened at all.
    pub fn hopeless() -> [(&'static str, Vec<u8>); 3] {
        let mut no_index = film_called("one").file(false).bytes;
        no_index.truncate(no_index.len() / 2);
        [("empty.mov", vec![]), ("text.mov", b"this is not a film\n".repeat(500)), ("no-index.mov", no_index)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::h264::Decoder;

    #[test]
    fn films_read_back_as_painted() {
        for film in FILMS.iter() {
            for index_first in [true, false] {
                let w = film.file(index_first);
                let tracks = mov::read(&w.bytes).unwrap();
                assert_eq!(tracks.len(), usize::from(film.pictures() > 0) + usize::from(film.sound.is_some()), "{}", film.name);
                for t in &tracks {
                    if t.kind == *b"soun" {
                        assert_eq!((t.samples.len(), t.channels), (film.sound_length(), film.sound.unwrap().1));
                        continue;
                    }
                    assert_eq!((t.colour, t.turned), (film.colour, film.turned));
                    let mut d = Decoder::new(film.size.0, film.size.1);
                    for s in &t.samples {
                        assert!(s.show + t.skip >= s.decode, "shown before it is decoded");
                        let n = film.times.iter().position(|&x| i64::from(x) == s.show).expect("a time of the film");
                        let data = &w.bytes[s.at as usize..][..s.len as usize];
                        assert_eq!(d.decode(data).unwrap(), film.paint(n), "{} {n}", film.name);
                    }
                }
            }
        }
    }

    /// The films as they were when FFmpeg read all of them right (`tests/ffmpeg.rs`). If this fails, run
    /// that test before changing the number.
    #[test]
    fn films_are_the_ones_checked_with_ffmpeg() {
        let all: Vec<u8> = FILMS.iter().flat_map(|f| f.file(false).bytes).collect();
        assert_eq!(port_harness::fnv1a64(&all), 16_699_010_495_450_114_413);
    }

    #[test]
    fn the_picture_on_screen_is_the_last_one_that_started() {
        let film = film_called("uneven");
        let at = |t: i64| film.at(Seconds::of(t, Rate::new(SCALE, 1)));
        assert_eq!([at(-1), at(0), at(4099), at(4100)], [None, Some(0), Some(0), Some(1)]);
        assert_eq!([at(144_000 - 1), at(144_000)], [Some(47), None]);
        assert_eq!(film_called("sound").at(Seconds::of(0, Rate::new(1, 1))), None);
    }
}
