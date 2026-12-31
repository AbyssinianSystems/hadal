// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a timeline has to look and sound like, worked out from the films' descriptions and not from their
//! files. It reads each picture at single points, where nothing depends on how an engine scales.

use crate::films::Film;
use crate::h264::Yuv;
use abyss_hadal_port_video::{Clip, Picture, Playing, SourceId, Timeline};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// How far a colour may be off, of 255: rounding to 8 bits on the way in, at the conversion and in a
/// crossfade.
pub const COLOUR: f64 = 4.0;
/// The same for a picture that went through a lossy export and back.
pub const COLOUR_EXPORTED: f64 = 14.0;
/// How far sound may be off where samples of the file fall on samples of the timeline: 16-bit rounding.
pub const SOUND: f64 = 1e-4;
/// Where they do not, and the engine has to work out what is between.
pub const SOUND_BETWEEN: f64 = 0.02;

pub struct Reference<'a> {
    pub timeline: &'a Timeline,
    pub films: &'a HashMap<SourceId, &'static Film>,
    painted: RefCell<HashMap<(u8, usize), Rc<Yuv>>>,
}

impl<'a> Reference<'a> {
    pub fn new(timeline: &'a Timeline, films: &'a HashMap<SourceId, &'static Film>) -> Reference<'a> {
        Reference { timeline, films, painted: RefCell::default() }
    }

    fn film(&self, clip: &Clip) -> &'static Film {
        self.films[&clip.source]
    }

    /// The colour of a clip at a canvas pixel. `None` where it does not reach.
    fn clip_at(&self, clip: &Clip, frame: u64, (x, y): (u32, u32)) -> Option<[f64; 3]> {
        let film = self.film(clip);
        let n = film.at(self.timeline.file_time(clip, frame))?;
        let (w, h) = film.shown_size();
        let [x0, y0, x1, y1] = self.timeline.fit(w, h);
        if x < x0 || x >= x1 || y < y0 || y >= y1 {
            return None;
        }
        // The pixel of the film under the middle of the canvas pixel.
        let scale =
            |v: u32, from: u32, to: u32, size: u32| ((2 * u64::from(v - from) + 1) * u64::from(size) / (2 * u64::from(to - from))) as usize;
        let painted = self.painted.borrow_mut().entry((film.number, n)).or_insert_with(|| Rc::new(film.paint(n))).clone();
        Some(film.rgb(&painted, (scale(x, x0, x1, w), scale(y, y0, y1, h))))
    }

    /// Tracks bottom to top on black. Each shows its clip over what is below; in a crossfade the two
    /// results are mixed.
    pub fn colour(&self, frame: u64, at: (u32, u32)) -> [f64; 3] {
        self.timeline.video.iter().fold([0.0; 3], |below, track| {
            let on: Vec<_> = track.at(frame).collect();
            if on.is_empty() {
                return below;
            }
            on.iter().fold([0.0; 3], |sum, Playing { clip, weight }| {
                let c = self.clip_at(clip, frame, at).unwrap_or(below);
                std::array::from_fn(|i| sum[i] + weight * c[i])
            })
        })
    }

    /// Tracks added up.
    pub fn sound(&self, sample: u64) -> [f64; 2] {
        let mut sum = [0.0; 2];
        for playing in self.timeline.sound.iter().flat_map(|t| t.at_sample(self.timeline, sample)) {
            let s = self.film(playing.clip).sound_at(self.timeline.file_time_of_sample(playing.clip, sample));
            sum = [sum[0] + playing.weight * s[0], sum[1] + playing.weight * s[1]];
        }
        sum
    }

    /// Compares a picture at a grid of points, leaving out those close to an edge in it.
    pub fn check_picture(&self, got: &Picture, frame: u64, level: u8, tolerance: f64) -> Result<(), String> {
        let t = self.timeline;
        let want = abyss_hadal_port_video::level_size((t.width, t.height), level);
        if (got.width, got.height) != want || got.px.len() != want.0 as usize * want.1 as usize * 4 {
            return Err(format!("frame {frame}: the picture is {} x {}, expected {want:?}", got.width, got.height));
        }
        // Two pixels of the film, because colour is stored at half the size, and one of the preview.
        let grown = t.clips().map(|c| self.film(c).shown_size()).filter(|s| s.0 > 0).map(|(w, h)| {
            let [x0, _, x1, _] = t.fit(w, h);
            (x1 - x0).div_ceil(w)
        });
        let away = i64::from(grown.max().unwrap_or(1) * 2 + (1 << level));
        let (step_x, step_y) = ((want.0 / 128).max(1), (want.1 / 64).max(1));
        let mut checked = 0;
        for y in (0..want.1).step_by(step_y as usize).chain([want.1 - 1]) {
            for x in (0..want.0).step_by(step_x as usize).chain([want.0 - 1]) {
                // Its middle on the canvas.
                let middle = |v: u32| i64::from(v << level) + i64::from((1u32 << level) / 2);
                let (cx, cy) = (middle(x), middle(y));
                let on = |x: i64, y: i64| (x.clamp(0, i64::from(t.width) - 1) as u32, y.clamp(0, i64::from(t.height) - 1) as u32);
                let want_rgb = self.colour(frame, on(cx, cy));
                let around = [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)]
                    .map(|(dx, dy)| on(cx + dx * away, cy + dy * away));
                // Also in each picture by itself: an edge in a lower one can lie under the border of an upper
                // one of the same colour, and still show in how the lower one was scaled.
                let alone = |p: &Playing, at| self.clip_at(p.clip, frame, at);
                let flat = around.iter().all(|&at| self.colour(frame, at) == want_rgb)
                    && t.video.iter().flat_map(|t| t.at(frame)).all(|p| around.iter().all(|&at| alone(&p, at) == alone(&p, on(cx, cy))));
                if !flat {
                    continue;
                }
                checked += 1;
                let i = (y as usize * want.0 as usize + x as usize) * 4;
                let px = &got.px[i..i + 4];
                if (0..3).any(|c| (f64::from(px[c]) - want_rgb[c]).abs() > tolerance) || px[3] != 255 {
                    let want_rgb = want_rgb.map(f64::round);
                    return Err(format!("frame {frame}: pixel ({x}, {y}) is {px:?}, expected {want_rgb:?}"));
                }
            }
        }
        // Or nothing would be left to compare.
        if checked < 50 { Err(format!("frame {frame}: only {checked} points to compare")) } else { Ok(()) }
    }

    pub fn check_sound(&self, got: &[f32], first: u64, tolerance: f64) -> Result<(), String> {
        for (i, pair) in got.as_chunks::<2>().0.iter().enumerate() {
            let at = first + i as u64;
            let want = self.sound(at);
            if (0..2).any(|c| (f64::from(pair[c]) - want[c]).abs() > tolerance || !pair[c].is_finite()) {
                return Err(format!("sample {at} is {pair:?}, expected {want:?}"));
            }
        }
        Ok(())
    }

    /// For sound that went through a lossy export: the error over each hundredth of a second.
    pub fn check_sound_roughly(&self, got: &[f32], first: u64) -> Result<(), String> {
        for (i, part) in got.chunks(960).enumerate() {
            let first = first + i as u64 * 480;
            let error = |(k, v): (usize, &f32)| (f64::from(*v) - self.sound(first + k as u64 / 2)[k % 2]).powi(2);
            let off = (part.iter().enumerate().map(error).sum::<f64>() / part.len() as f64).sqrt();
            if off.is_nan() || off > 0.05 {
                return Err(format!("the sound from sample {first} is off by {off:.3}"));
            }
        }
        Ok(())
    }
}
