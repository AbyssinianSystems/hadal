// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The timeline: which clips a frame or a sample needs, and how they go together.

use crate::draw::{Canvas, Scalers};
use crate::media::{Media, Stop, engine};
use crate::pictures::Pictures;
use crate::readers::Readers;
use crate::sound::{Sound, Stereo};
use abyss_hadal_port_video::{Clip, ClipId, Playing, Rate, Seconds, SourceId, Timeline, level_size};
use port_harness::PortError;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// What is about to play is made ready this long before, in seconds.
const AHEAD: u64 = 2;
/// Cuts that are made ready at once.
const CUTS: usize = 6;

/// Everything that is shared between requests and not part of a timeline.
#[derive(Default)]
pub struct Tools {
    pub pictures: Readers<Pictures>,
    pub sounds: Readers<Sound>,
    pub scalers: Scalers,
}

/// A timeline with the files it uses, as they were when a request came in.
pub struct Scene {
    pub id: u64,
    pub timeline: Timeline,
    pub media: HashMap<SourceId, Arc<Media>>,
    /// The timeline was closed or has changed since.
    pub gone: AtomicBool,
}

impl Scene {
    fn media(&self, clip: &Clip) -> Result<&Arc<Media>, PortError> {
        self.media.get(&clip.source).ok_or_else(|| engine("a file of the timeline is not open"))
    }

    fn picture(
        &self,
        tools: &Tools,
        clip: &Clip,
        frame: u64,
        share: bool,
        stop: Stop,
    ) -> Result<Option<Arc<crate::media::Frame>>, PortError> {
        let t = self.timeline.file_time(clip, frame);
        tools.pictures.with(self.media(clip)?, (self.id, clip.id), t.as_f64(), share, &self.gone, |r| r.at(t, stop))
    }

    /// Draws a frame at 1/2^level of the size, and says which clips it took.
    pub fn draw(&self, tools: &Tools, frame: u64, level: u8, stop: Stop) -> Result<(Canvas, Vec<ClipId>), PortError> {
        let t = &self.timeline;
        let size = level_size((t.width, t.height), level);
        let mut used = vec![];
        let mut layers = vec![];
        // From the top, because what is covered does not have to be decoded.
        for track in t.video.iter().rev() {
            let mut on = vec![];
            for Playing { clip, weight } in track.at(frame) {
                used.push(clip.id);
                let picture = self.picture(tools, clip, frame, true, stop)?;
                let Some(v) = &self.media(clip)?.video else { return Err(engine("there are no pictures")) };
                let place = place(t.fit(v.size.0, v.size.1), (t.width, t.height), size, level);
                on.push((picture.map(|p| (p, v.turns, place)), weight));
            }
            let covers = matches!(&on[..], [(Some((_, _, p)), _)] if *p == [0, 0, size.0 as usize, size.1 as usize]);
            if !on.is_empty() {
                layers.push(on);
            }
            if covers {
                break;
            }
        }
        let mut canvas = Canvas::black(size);
        for on in layers.into_iter().rev() {
            // In a crossfade each of the two goes over what is below, and then the results are mixed.
            let below = (on.len() == 2).then(|| canvas.clone());
            let mut on = on.into_iter();
            if let Some((Some((p, turns, place)), _)) = on.next() {
                tools.scalers.draw(&p, turns, place, &mut canvas)?;
            }
            if let (Some((picture, weight)), Some(mut new)) = (on.next(), below) {
                if let Some((p, turns, place)) = picture {
                    tools.scalers.draw(&p, turns, place, &mut new)?;
                }
                canvas.mix(&new, weight);
            }
        }
        Ok((canvas, used))
    }

    /// Mixes sound samples from `first` on, at `rate` a second.
    pub fn mix(&self, tools: &Tools, first: u64, count: usize, stop: Stop) -> Result<Vec<Stereo>, PortError> {
        let t = &self.timeline;
        let mut out = vec![[0.0; 2]; count];
        let end = first + count as u64;
        for track in &t.sound {
            let from = track.clips.partition_point(|c| t.first_sample(c.end()) <= first);
            for (i, clip) in track.clips.iter().enumerate().skip(from) {
                let (start, stops) = (t.first_sample(clip.start), t.first_sample(clip.end()));
                if start >= end {
                    break;
                }
                let (a, b) = (start.max(first), stops.min(end));
                if a >= b {
                    continue;
                }
                // Where the clip before still sounds, and where the next one starts to.
                let fade_in = i.checked_sub(1).map(|p| t.first_sample(track.clips[p].end())).filter(|e| *e > start);
                let fade_out = track.clips.get(i + 1).map(|n| t.first_sample(n.start)).filter(|s| *s < stops);
                let weight = |k: usize| {
                    let s = a + k as u64;
                    let into = |from: u64, to: u64| ((s - from) as f64 + 0.5) / (to - from) as f64;
                    match (fade_in, fade_out) {
                        (Some(e), _) if s < e => into(start, e) as f32,
                        (_, Some(n)) if s >= n => (1.0 - into(n, stops)) as f32,
                        _ => 1.0,
                    }
                };
                let at = t.file_time_of_sample(clip, a);
                let part = &mut out[(a - first) as usize..(b - first) as usize];
                let media = self.media(clip)?;
                tools
                    .sounds
                    .with(media, (self.id, clip.id), at.as_f64(), true, &self.gone, |r| r.add(at, t.sample_rate, part, weight, stop))?;
            }
        }
        Ok(out)
    }

    /// The frames in the next seconds at which clips start or end, on some tracks.
    fn cuts(&self, tracks: &[abyss_hadal_port_video::Track], frame: u64) -> Vec<u64> {
        let r = self.timeline.rate;
        let last = frame.saturating_add((AHEAD * u64::from(r.num) / u64::from(r.den)).max(1));
        let edges = tracks.iter().flat_map(|t| &t.clips).flat_map(|c| [c.start, c.end()]);
        let cuts: BTreeSet<u64> = edges.filter(|e| *e > frame && *e <= last).collect();
        cuts.into_iter().take(CUTS).collect()
    }

    /// Gets the pictures ready that come with the next cuts, also of a clip that is covered until then.
    /// `showing` are the clips that `frame` took: those just go on.
    pub fn prepare_pictures(&self, tools: &Tools, frame: u64, showing: &[ClipId]) {
        let stop = &|| self.gone.load(Ordering::Acquire);
        for cut in self.cuts(&self.timeline.video, frame) {
            for Playing { clip, .. } in self.timeline.video.iter().flat_map(|t| t.at(cut)) {
                if !showing.contains(&clip.id) && !stop() {
                    // What is wrong with a file shows when its turn comes.
                    let _ = self.picture(tools, clip, cut, false, stop);
                }
            }
        }
    }

    /// The same for the sound after `sample`.
    pub fn prepare_sound(&self, tools: &Tools, sample: u64) {
        let stop = &|| self.gone.load(Ordering::Acquire);
        let t = &self.timeline;
        let frame = Seconds::of(sample as i64, Rate::new(t.sample_rate, 1)).steps(t.rate.num).0 as u64 / u64::from(t.rate.den);
        for cut in self.cuts(&t.sound, frame) {
            for Playing { clip, .. } in t.sound.iter().flat_map(|t| t.at(cut)) {
                let Ok(media) = self.media(clip) else { continue };
                if clip.start <= frame || stop() {
                    continue;
                }
                let at = t.file_time(clip, cut);
                let mut some = [[0.0; 2]; 64];
                let _ = tools.sounds.with(media, (self.id, clip.id), at.as_f64(), false, &self.gone, |r| {
                    r.add(at, t.sample_rate, &mut some, |_| 1.0, stop)
                });
            }
        }
    }
}

/// A place on the canvas in the pixels of a smaller picture of it.
fn place([x0, y0, x1, y1]: [u32; 4], canvas: (u32, u32), size: (u32, u32), level: u8) -> [usize; 4] {
    let half = (1u32 << level) / 2;
    let side = |a: u32, b: u32, canvas: u32, size: u32| {
        let near = |v: u32| if v == canvas { size } else { ((v + half) >> level).min(size) };
        let (a, b) = (near(a).min(size - 1), near(b));
        (a as usize, b.max(a + 1) as usize)
    };
    let ((x0, x1), (y0, y1)) = (side(x0, x1, canvas.0, size.0), side(y0, y1, canvas.1, size.1));
    [x0, y0, x1, y1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_shrink_with_the_picture() {
        assert_eq!(place([0, 0, 1920, 1080], (1920, 1080), (1920, 1080), 0), [0, 0, 1920, 1080]);
        assert_eq!(place([0, 0, 1920, 1080], (1920, 1080), (120, 68), 4), [0, 0, 120, 68]);
        assert_eq!(place([656, 0, 1264, 1080], (1920, 1080), (480, 270), 2), [164, 0, 316, 270]);
        // Never nothing.
        assert_eq!(place([959, 0, 960, 1080], (1920, 1080), (120, 68), 4), [60, 0, 61, 68]);
        assert_eq!(place([1919, 0, 1920, 1], (1920, 1), (120, 1), 4), [119, 0, 120, 1]);
    }
}
