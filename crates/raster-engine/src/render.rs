// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Running a program for one part of the canvas.
//!
//! Most steps need only the pixels they write. One that reads further takes what is below it from
//! the cache, in whole tiles, so tiles that share those pixels work them out once.

use crate::cache::{Cache, Key, Value};
use crate::kernels::Kernels;
use crate::model::{Input, MaskSource, MaskStep};
use crate::paint::{Kind, Style};
use crate::program::{How, Program, Source, Step};
use crate::region::Rect;
use crate::store::{Reader, Seen, Space};
use crate::{Depth, Document, Lost, TILE};
use std::sync::Arc;

pub fn tile<K: Kernels>(doc: &Document, k: &K, cache: &Cache<K>, level: u8, at: (u32, u32), out: &mut [u8]) -> Result<(), Lost> {
    let seen = Seen::<K>::default();
    let reader = Reader { planes: &doc.planes, cache, depth: doc.depth, size: doc.size, level, space: Space::Canvas, seen: &seen };
    let whole = Rect::of_tile(at);
    let rect = whole.and(reader.canvas());
    assert!(!rect.is_empty(), "tile {at:?} is not on the canvas at level {level}");
    if rect != whole {
        out.fill(0);
    }
    let Some(root) = doc.program.root else {
        out.fill(0);
        return Ok(());
    };
    let eval = Eval {
        reader,
        program: &doc.program,
        #[cfg(test)]
        tiled: true,
    };
    let steps = doc.program.scopes[root].steps.len();
    let rows = if doc.program.spreads(level) { TILE } else { K::BAND };
    for y0 in (rect.y0..rect.y1).step_by(rows as usize) {
        let band = Rect { y0, y1: (y0 + rows).min(rect.y1), ..rect };
        k.finish(doc.depth, &eval.run(k, root, steps, band), whole, out)?;
    }
    Ok(())
}

/// The canvas at `level` in one pass: no cached tiles, no bands.
#[cfg(test)]
pub fn one_pass<K: Kernels>(doc: &Document, k: &K, cache: &Cache<K>, level: u8) -> K::Picture {
    let seen = Seen::<K>::default();
    let reader = Reader { planes: &doc.planes, cache, depth: doc.depth, size: doc.size, level, space: Space::Canvas, seen: &seen };
    let (rect, root) = (reader.canvas(), doc.program.root.expect("a document with layers"));
    let eval = Eval { reader, program: &doc.program, tiled: false };
    eval.run(k, root, doc.program.scopes[root].steps.len(), rect)
}

struct Eval<'a, K: Kernels> {
    reader: Reader<'a, K>,
    program: &'a Program,
    /// Off: works out the whole canvas instead of cached tiles.
    #[cfg(test)]
    tiled: bool,
}

impl<K: Kernels> Eval<'_, K> {
    /// What the first `upto` steps of a scope make, in `rect`.
    fn run(&self, k: &K, scope: usize, upto: usize, rect: Rect) -> K::Picture {
        let steps = &self.program.scopes[scope].steps[..upto];
        // Everything under the last step that reads further comes from the cache, and so does what is
        // below a layer that is being changed.
        let spreads = steps.iter().rposition(|s| s.reach(self.reader.level) > 0).unwrap_or(0);
        let kept = self.program.kept_step(scope).filter(|step| *step < upto).unwrap_or(0);
        let from = spreads.max(kept);
        let mut open = vec![];
        for (i, step) in steps[..from].iter().enumerate() {
            match step {
                Step::Enter => open.push(i),
                Step::Leave { .. } => drop(open.pop()),
                _ => {}
            }
        }
        // What was below each group still open.
        let mut saved: Vec<_> = open.into_iter().map(|enter| self.cached(k, scope, enter, rect)).collect();
        let mut done = self.cached(k, scope, from, rect);
        for (i, step) in steps.iter().enumerate().skip(from) {
            self.step(k, scope, i, step, &mut done, &mut saved);
        }
        done
    }

    /// The same, from cached tiles.
    fn cached(&self, k: &K, scope: usize, step: usize, rect: Rect) -> K::Picture {
        if step == 0 {
            return k.filled(rect, [0.0; 4]);
        }
        // The tiles cover all of it.
        let mut out = k.unwritten(rect);
        #[cfg(test)]
        if !self.tiled {
            k.copy(&mut out, &self.run(k, scope, step, self.reader.canvas()), (0, 0));
            return out;
        }
        for at in rect.tiles() {
            let make = || Value::Below(Arc::new(k.apart(|k| self.run(k, scope, step, Rect::of_tile(at).and(self.reader.canvas())))));
            match self.reader.kept(Key::Below { scope, step, level: self.reader.level, at }, make) {
                Value::Below(tile) => k.copy(&mut out, &tile, (0, 0)),
                _ => unreachable!("a picture's key holds a picture"),
            }
        }
        out
    }

    fn step(&self, k: &K, scope: usize, index: usize, step: &Step, done: &mut K::Picture, saved: &mut Vec<K::Picture>) {
        let (rect, level) = (K::rect(done), self.reader.level);
        // What is below before step `at`, with as much around it as this step reads.
        let wide = |at: usize| match step.reach(level) {
            0 => None,
            reach => Some(self.cached(k, scope, at, rect.grow(reach, self.reader.canvas()))),
        };
        match step {
            Step::Enter => saved.push(k.duplicate(done)),
            Step::Leave { enter, how } => {
                let mut below = saved.pop().expect("a group ends after it starts");
                let wide = wide(*enter);
                // Validated: the mask of such a group never looks at the group itself.
                let mask = self.mask(k, how, wide.as_ref().unwrap_or(&below), done, rect);
                k.join(&self.style(Kind::Leave, how), &mut below, done, mask.as_ref());
                *done = below;
            }
            Step::Adjust { op, how, clip } => {
                let wide = wide(index);
                let below = wide.as_ref().unwrap_or(done);
                let own = k.run(op, below, level, self.float());
                let mask = self.mask(k, how, below, &own, rect);
                let kind = if *clip { Kind::ClippedAdjustment } else { Kind::Adjustment };
                k.join(&self.style(kind, how), done, &own, mask.as_ref());
            }
            Step::Paint { source, how, clip } => {
                let around = how.looks(Input::Own, level);
                let own = self.source(k, source, how.id, rect.grow(around, self.reader.canvas()), around > 0);
                let own = match own {
                    Some(own) => own,
                    // Nothing on nothing.
                    None if *clip || !how.composite.clears() => return,
                    None => k.filled(rect.grow(around, self.reader.canvas()), [0.0; 4]),
                };
                let wide = wide(index);
                let mask = self.mask(k, how, wide.as_ref().unwrap_or(done), &own, rect);
                let kind = if *clip { Kind::ClippedLayer } else { Kind::Layer };
                k.join(&self.style(kind, how), done, &own, mask.as_ref());
            }
        }
    }

    /// A layer's own picture. `None` if it is empty. `shared`: other tiles will want the same pixels.
    fn source(&self, k: &K, source: &Source, layer: u64, rect: Rect, shared: bool) -> Option<K::Picture> {
        match source {
            Source::Pixels(_) => self.reader.pixels(k, layer, rect),
            Source::Fill(c) => Some(k.filled(rect, *c)),
            Source::Scope(scope) => {
                let steps = self.program.scopes[*scope].steps.len();
                Some(if shared { self.cached(k, *scope, steps, rect) } else { self.run(k, *scope, steps, rect) })
            }
        }
    }

    fn float(&self) -> bool {
        self.reader.depth == Depth::F32
    }

    fn style<'h>(&self, kind: Kind, how: &'h How) -> Style<'h> {
        Style { kind, how, float: self.float(), full_size: self.reader.level == 0 }
    }

    /// A layer's mask in `rect` and as far around it as its steps read. `below` and `own` reach as far
    /// around `rect` as the mask reads them.
    fn mask(&self, k: &K, how: &How, below: &K::Picture, own: &K::Picture, rect: Rect) -> Option<K::Mask> {
        if how.mask.is_empty() {
            return None;
        }
        let level = self.reader.level;
        // Worked out with everything the steps read around it, all of them together.
        let wide = rect.grow(how.mask_reach(level), self.reader.canvas());
        let mut mask = k.filled_mask(wide, 1.0);
        for step in &how.mask {
            match step {
                MaskStep::Filter(op) => mask = k.run_on_mask(op, &mask, level),
                MaskStep::Shape { source, invert, combine } => {
                    let shape = self.shape(k, how.id, source, below, own, wide);
                    k.combine(&mut mask, &shape, *combine, *invert);
                }
            }
        }
        Some(mask)
    }

    fn shape(&self, k: &K, layer: u64, source: &MaskSource, below: &K::Picture, own: &K::Picture, rect: Rect) -> K::Mask {
        let from = |input: Input| if input == Input::Below { below } else { own };
        match *source {
            MaskSource::Painted { id, .. } => self.reader.mask(k, layer, id, rect),
            MaskSource::Brightness { of, band } => k.brightness(from(of), rect, band),
            MaskSource::Hue { of, center, width, softness } => k.hue(from(of), rect, center, width, softness),
            MaskSource::Detail { of, radius, band } => k.detail(from(of), rect, radius, self.reader.level, band),
        }
    }
}
