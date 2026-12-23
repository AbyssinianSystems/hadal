// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Running a program for one part of the canvas.
//!
//! Most steps need only the pixels they write. One that reads further takes what is below it from
//! the cache, in whole tiles, so tiles that share those pixels work them out once.

use crate::blend::{chroma, hue, in_band, lum, rise};
use crate::cache::{Key, Value};
use crate::maths::{min, unit};
use crate::model::{Combine, Input, MaskSource, MaskStep};
use crate::op::box_blur;
use crate::paint::{Row, Style};
use crate::program::{How, Program, Source, Step};
use crate::region::{Picture, Px, Rect, Region};
use crate::simd::{N, four, load_block, pixel, widest, zip};
use crate::store::{Reader, encode_pixels};
use crate::{Depth, Document, TILE};
use std::sync::Arc;

/// Rows worked on at a time when nothing reads past its own pixels: the pictures in use then stay
/// in the processor's cache.
const BAND: u32 = 32;

pub fn tile(doc: &Document, level: u8, at: (u32, u32), out: &mut [u8]) {
    let reader = Reader { planes: &doc.planes, cache: &doc.cache, depth: doc.depth, size: doc.size, level };
    let eval = Eval {
        reader,
        program: &doc.program,
        #[cfg(test)]
        tiled: true,
    };
    let whole = Rect::of_tile(at);
    let rect = whole.and(reader.canvas());
    assert!(!rect.is_empty(), "tile {at:?} is not on the canvas at level {level}");
    if rect != whole {
        out.fill(0);
    }
    let Some(root) = doc.program.root else {
        out.fill(0);
        return;
    };
    let steps = doc.program.scopes[root].steps.len();
    let rows = if doc.program.spreads(level) { TILE } else { BAND };
    let pixel = 4 * doc.depth.sample_bytes();
    for y0 in (rect.y0..rect.y1).step_by(rows as usize) {
        let band = Rect { y0, y1: (y0 + rows).min(rect.y1), ..rect };
        let done = eval.run(root, steps, band);
        for y in band.y0..band.y1 {
            let start = (y - whole.y0) as usize * TILE as usize * pixel;
            encode_pixels(doc.depth, done.row(band, y), &mut out[start..start + band.width() * pixel]);
        }
    }
}

/// The canvas at `level` in one pass: no cached tiles, no bands. Straight samples, row by row.
#[cfg(test)]
pub fn one_pass(doc: &Document, level: u8) -> Vec<u8> {
    let reader = Reader { planes: &doc.planes, cache: &doc.cache, depth: doc.depth, size: doc.size, level };
    let (rect, root) = (reader.canvas(), doc.program.root.expect("a document with layers"));
    let eval = Eval { reader, program: &doc.program, tiled: false };
    let done = eval.run(root, doc.program.scopes[root].steps.len(), rect);
    let mut out = vec![0; rect.area() * 4 * doc.depth.sample_bytes()];
    encode_pixels(doc.depth, done.channels.each_ref().map(|c| &c[..]), &mut out);
    out
}

#[derive(Clone, Copy)]
struct Eval<'a> {
    reader: Reader<'a>,
    program: &'a Program,
    /// Off: works out the whole canvas instead of cached tiles.
    #[cfg(test)]
    tiled: bool,
}

impl Eval<'_> {
    /// What the first `upto` steps of a scope make, in `rect`.
    fn run(&self, scope: usize, upto: usize, rect: Rect) -> Picture {
        let steps = &self.program.scopes[scope].steps[..upto];
        // Everything under the last step that reads further comes from the cache.
        let from = steps.iter().rposition(|s| s.reach(self.reader.level) > 0).unwrap_or(0);
        let mut open = vec![];
        for (i, step) in steps[..from].iter().enumerate() {
            match step {
                Step::Enter => open.push(i),
                Step::Leave { .. } => drop(open.pop()),
                _ => {}
            }
        }
        // What was below each group still open.
        let mut saved: Vec<_> = open.into_iter().map(|enter| self.cached(scope, enter, rect)).collect();
        let mut done = self.cached(scope, from, rect);
        for (i, step) in steps.iter().enumerate().skip(from) {
            self.step(scope, i, step, &mut done, &mut saved);
        }
        done
    }

    /// The same, from cached tiles.
    fn cached(&self, scope: usize, step: usize, rect: Rect) -> Picture {
        let mut out = Picture::filled(rect, [0.0; 4]);
        if step == 0 {
            return out;
        }
        #[cfg(test)]
        if !self.tiled {
            out.copy(&self.run(scope, step, self.reader.canvas()));
            return out;
        }
        for at in rect.tiles() {
            let make = || Value::Below(Arc::new(self.run(scope, step, Rect::of_tile(at).and(self.reader.canvas()))));
            match self.reader.cache.get(Key::Below { scope, step, level: self.reader.level, at }, make) {
                Value::Below(tile) => out.copy(&tile),
                Value::View(_) => unreachable!("a picture's key holds a picture"),
            }
        }
        out
    }

    fn step(&self, scope: usize, index: usize, step: &Step, done: &mut Picture, saved: &mut Vec<Picture>) {
        let (rect, level) = (done.rect, self.reader.level);
        // What is below before step `at`, with as much around it as this step reads.
        let wide = |at: usize| match step.reach(level) {
            0 => None,
            reach => Some(self.cached(scope, at, rect.grow(reach, self.reader.canvas()))),
        };
        match step {
            Step::Enter => saved.push(done.clone()),
            Step::Leave { enter, how } => {
                let mut below = saved.pop().expect("a group ends after it starts");
                let wide = wide(*enter);
                // Validated: the mask of such a group never looks at the group itself.
                let mask = self.mask(how, wide.as_ref().unwrap_or(&below), done, rect);
                self.style(how).leave(rows(&mut below, done, &mask));
                *done = below;
            }
            Step::Adjust { op, how, clip } => {
                let wide = wide(index);
                let below = wide.as_ref().unwrap_or(done);
                let own = op.run(below, level, self.float());
                let mask = self.mask(how, below, &own, rect);
                if *clip {
                    self.style(how).clip(true, rows(done, &own, &mask));
                } else {
                    self.style(how).adjust(rows(done, &own, &mask));
                }
            }
            Step::Paint { source, how, clip } => {
                let around = how.looks(Input::Own, level);
                let own = self.source(source, how.id, rect.grow(around, self.reader.canvas()), around > 0);
                let own = match own {
                    Some(own) => own,
                    // Nothing on nothing.
                    None if *clip || !how.composite.clears() => return,
                    None => Picture::filled(rect.grow(around, self.reader.canvas()), [0.0; 4]),
                };
                let wide = wide(index);
                let mask = self.mask(how, wide.as_ref().unwrap_or(done), &own, rect);
                if *clip {
                    self.style(how).clip(false, rows(done, &own, &mask));
                } else {
                    self.style(how).paint(rows(done, &own, &mask));
                }
            }
        }
    }

    /// A layer's own picture. `None` if it is empty. `shared`: other tiles will want the same pixels.
    fn source(&self, source: &Source, layer: u64, rect: Rect, shared: bool) -> Option<Picture> {
        match source {
            Source::Pixels => self.reader.pixels(layer, rect),
            Source::Fill(c) => Some(Picture::filled(rect, *c)),
            Source::Scope(scope) => {
                let steps = self.program.scopes[*scope].steps.len();
                Some(if shared { self.cached(*scope, steps, rect) } else { self.run(*scope, steps, rect) })
            }
        }
    }

    fn float(&self) -> bool {
        self.reader.depth == Depth::F32
    }

    fn style<'h>(&self, how: &'h How) -> Style<'h> {
        Style { how, float: self.float(), full_size: self.reader.level == 0 }
    }

    /// A layer's mask in `rect`. `below` and `own` reach as far around it as the mask reads them.
    fn mask(&self, how: &How, below: &Picture, own: &Picture, rect: Rect) -> Option<Region<f32>> {
        if how.mask.is_empty() {
            return None;
        }
        let level = self.reader.level;
        // Worked out with everything the steps read around it, all of them together.
        let wide = rect.grow(how.mask_reach(level), self.reader.canvas());
        let mut mask = Region::filled(wide, 1.0);
        for step in &how.mask {
            match step {
                MaskStep::Filter(op) => mask.px = op.run_on_mask(wide, &mask.px, level),
                MaskStep::Shape { source, invert, combine } => {
                    let shape = self.shape(how.id, source, below, own, wide);
                    let (sign, base) = if *invert { (-1.0, 1.0) } else { (1.0, 0.0) };
                    let (mask, shape) = (&mut mask.px, &shape.px);
                    match combine {
                        Combine::Intersect => zip(
                            mask,
                            shape,
                            #[inline(always)]
                            |m, s| m * (base + sign * s),
                        ),
                        Combine::Add => zip(
                            mask,
                            shape,
                            #[inline(always)]
                            |m, s| m + (base + sign * s) * (1.0 - m),
                        ),
                        Combine::Subtract => zip(
                            mask,
                            shape,
                            #[inline(always)]
                            |m, s| m * (1.0 - (base + sign * s)),
                        ),
                        Combine::Exclude => zip(
                            mask,
                            shape,
                            #[inline(always)]
                            |m, s| m + (base + sign * s) * (1.0 - 2.0 * m),
                        ),
                    }
                }
            }
        }
        Some(mask.crop(rect))
    }

    fn shape(&self, layer: u64, source: &MaskSource, below: &Picture, own: &Picture, rect: Rect) -> Region<f32> {
        let of = |input: Input| if input == Input::Below { below } else { own };
        match *source {
            MaskSource::Painted { id, .. } => self.reader.mask(layer, id, rect),
            MaskSource::Brightness { of: input, band } => from_picture(
                of(input),
                rect,
                #[inline(always)]
                |c, a| a * in_band(&band, lum(c)),
            ),
            MaskSource::Hue { of: input, center, width, softness } => from_picture(
                of(input),
                rect,
                #[inline(always)]
                |c, a| {
                    let c = four(c, unit);
                    let away = (hue(c) - center).abs();
                    let past = min(away, 1.0 - away) - width / 2.0;
                    a * (1.0 - rise(past, [0.0, softness], false)) * min(16.0 * chroma(c), 1.0)
                },
            ),
            MaskSource::Detail { of: input, radius, band } => {
                let mut grey = from_picture(
                    of(input),
                    rect,
                    #[inline(always)]
                    |c, a| a * lum(c),
                );
                let mean = box_blur(rect, &grey.px, radius, self.reader.level);
                zip(
                    &mut grey.px,
                    &mean,
                    #[inline(always)]
                    |v, m| in_band(&band, (v - m).abs()),
                );
                grey
            }
        }
    }
}

/// `f` of the straight colour and the alpha of every pixel in `rect`.
fn from_picture(picture: &Picture, rect: Rect, f: impl Fn(Px, f32) -> f32) -> Region<f32> {
    let mut px = Vec::with_capacity(rect.area());
    widest(
        #[inline(always)]
        || {
            for y in rect.y0..rect.y1 {
                let row = picture.row(rect, y);
                for start in (0..rect.width()).step_by(N) {
                    let end = (start + N).min(rect.width());
                    let block = load_block(row, start..end);
                    let mut lane = [0.0; N];
                    for (i, value) in lane.iter_mut().enumerate() {
                        let p = pixel(&block, i);
                        let by = if p[3] > 0.0 { 1.0 / p[3] } else { 0.0 };
                        *value = f([p[0] * by, p[1] * by, p[2] * by, p[3] * by], p[3]);
                    }
                    px.extend_from_slice(&lane[..end - start]);
                }
            }
        },
    );
    Region { rect, px }
}

/// The rows of `onto`, each with what goes on it.
fn rows<'a>(onto: &'a mut Picture, own: &'a Picture, mask: &'a Option<Region<f32>>) -> impl Iterator<Item = Row<'a>> {
    let rect = onto.rect;
    let [r, g, b, a] = onto.channels.each_mut().map(|c| c.chunks_exact_mut(rect.width()));
    r.zip(g).zip(b.zip(a)).zip(rect.y0..).map(move |(((r, g), (b, a)), y)| Row {
        onto: [r, g, b, a],
        own: own.row(rect, y),
        mask: mask.as_ref().map(|m| m.row(rect, y)),
        at: (rect.x0, y),
    })
}
