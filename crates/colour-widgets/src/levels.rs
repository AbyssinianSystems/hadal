// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Levels (black, white and midtone, in and out) and the histogram behind them.

use crate::input::{Change, Input, Key, Point, REACH, Rect, steps};
use crate::shape::{Field, GraphLook, Rgba, Shape, dot, graph};

/// One 8-bit step.
const STEP: f32 = 1.0 / 255.0;
const GAMMA: std::ops::RangeInclusive<f32> = 0.1..=9.99;

/// Bar heights, 0 to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Histogram(Vec<f32>);

impl Histogram {
    /// Scaled to the tallest bin between the first and last. Those two collect every clipped
    /// pixel, and one tall spike there would flatten the rest; they are cut off at the top.
    pub fn from_counts(counts: &[u32]) -> Histogram {
        let inner = counts.get(1..counts.len().saturating_sub(1)).unwrap_or_default();
        let most = |c: &[u32]| c.iter().copied().max().filter(|m| *m > 0);
        let top = most(inner).or(most(counts)).unwrap_or(1) as f32;
        Histogram(counts.iter().map(|c| (*c as f32 / top).min(1.0)).collect())
    }

    pub fn heights(&self) -> &[f32] {
        &self.0
    }
}

/// Stretches `black..white` of the input over the output range, with `gamma` bending the
/// middle: above 1 is brighter. Works on stored (encoded) values, all but `gamma` 0 to 1.
///
/// `out_black` above `out_white` inverts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    pub black: f32,
    pub white: f32,
    pub gamma: f32,
    pub out_black: f32,
    pub out_white: f32,
}

impl Default for Levels {
    fn default() -> Levels {
        Levels { black: 0.0, white: 1.0, gamma: 1.0, out_black: 0.0, out_white: 1.0 }
    }
}

impl Levels {
    /// The nearest levels the editor can show: each value in range, white at least one 8-bit
    /// step above black, and the default for a value that is not a number.
    pub fn valid(self) -> Levels {
        let d = Levels::default();
        let within = |v: f32, or: f32, low: f32, high: f32| if v.is_nan() { or } else { v.clamp(low, high) };
        let black = within(self.black, d.black, 0.0, 1.0 - STEP);
        Levels {
            black,
            white: within(self.white, d.white, black + STEP, 1.0),
            gamma: within(self.gamma, d.gamma, *GAMMA.start(), *GAMMA.end()),
            out_black: within(self.out_black, d.out_black, 0.0, 1.0),
            out_white: within(self.out_white, d.out_white, 0.0, 1.0),
        }
    }

    pub fn eval(&self, x: f32) -> f32 {
        let l = self.valid();
        let t = ((x - l.black) / (l.white - l.black)).clamp(0.0, 1.0);
        l.out_black + t.powf(1.0 / l.gamma) * (l.out_white - l.out_black)
    }

    /// The levels at `n` even steps from 0 to 1, for a lookup table.
    pub fn table(&self, n: usize) -> Vec<f32> {
        let last = n.saturating_sub(1).max(1) as f32;
        (0..n).map(|i| self.eval(i as f32 / last)).collect()
    }

    /// The input that comes out halfway: where the midtone handle sits.
    fn middle(&self) -> f32 {
        self.black + (self.white - self.black) * 0.5f32.powf(self.gamma)
    }
}

/// The parts of a levels editor, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelsLayout {
    pub graph: Rect,
    /// The row with the black, midtone and white handles.
    pub input: Rect,
    /// The grey ramp, with the output handles on it.
    pub output: Rect,
}

impl LevelsLayout {
    /// The graph, then two rows `row` high, `gap` apart, with `margin` around it all: room for
    /// the handles, which stick out by their radius at either end.
    pub fn new((width, height): (f32, f32), row: f32, gap: f32, margin: f32) -> LevelsLayout {
        LevelsLayout {
            graph: Rect::new(margin, margin, width, height),
            input: Rect::new(margin, margin + height, width, row),
            output: Rect::new(margin, margin + height + row + gap, width, row),
        }
    }

    pub fn size(&self) -> (f32, f32) {
        (self.graph.width + self.graph.x * 2.0, self.output.y + self.output.height + self.graph.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Black,
    Middle,
    White,
    OutBlack,
    OutWhite,
}

/// Edits [`Levels`] by five handles.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LevelsEditor {
    levels: Levels,
    selected: Option<Handle>,
    /// The levels before the drag, and from the pointer to the handle.
    drag: Option<(Levels, f32)>,
}

impl LevelsEditor {
    pub fn new(levels: Levels) -> LevelsEditor {
        LevelsEditor { levels: levels.valid(), ..LevelsEditor::default() }
    }

    pub fn levels(&self) -> Levels {
        self.levels
    }

    /// Replaces the levels and ends any drag. The same levels again change nothing.
    pub fn set_levels(&mut self, levels: Levels) {
        if self.levels != levels.valid() {
            *self = LevelsEditor::new(levels);
        }
    }

    fn at(&self, h: Handle) -> f32 {
        let l = &self.levels;
        match h {
            Handle::Black => l.black,
            Handle::Middle => l.middle(),
            Handle::White => l.white,
            Handle::OutBlack => l.out_black,
            Handle::OutWhite => l.out_white,
        }
    }

    fn set(&mut self, h: Handle, v: f32) {
        let l = &mut self.levels;
        match h {
            // The other end stays, so the moved one stops short of it.
            Handle::Black => l.black = v.clamp(0.0, (l.white - STEP).max(0.0)),
            Handle::White => l.white = v.clamp((l.black + STEP).min(1.0), 1.0),
            Handle::Middle => {
                let t = ((v - l.black) / (l.white - l.black)).clamp(0.001, 0.999);
                l.gamma = (t.ln() / 0.5f32.ln()).clamp(*GAMMA.start(), *GAMMA.end());
            }
            Handle::OutBlack => l.out_black = v.clamp(0.0, 1.0),
            Handle::OutWhite => l.out_white = v.clamp(0.0, 1.0),
        }
    }

    /// The handle nearest `p` in its row. Where handles sit on top of each other, the side the
    /// pointer is on decides, so a stack can always be pulled apart.
    fn handle_at(&self, p: Point, layout: &LevelsLayout) -> Option<(Handle, f32)> {
        let grown = |r: Rect| Rect::new(r.x - REACH, r.y, r.width + REACH * 2.0, r.height);
        let (row, handles): (Rect, &[Handle]) = if grown(layout.input).contains(p) {
            (layout.input, &[Handle::Black, Handle::Middle, Handle::White])
        } else if grown(layout.output).contains(p) {
            (layout.output, &[Handle::OutBlack, Handle::OutWhite])
        } else {
            return None;
        };
        let mut best: Option<(Handle, f32)> = None;
        for &h in handles {
            let offset = row.x + row.width * self.at(h) - p.x;
            let closer = best.is_none_or(|(_, b)| offset.abs() < b.abs() || (offset == b && offset <= 0.0));
            if offset.abs() <= REACH && closer {
                best = Some((h, offset));
            }
        }
        best
    }

    pub fn input(&mut self, input: Input, layout: &LevelsLayout) -> Option<Change> {
        match input {
            Input::Press(p) => {
                let (h, offset) = self.handle_at(p, layout)?;
                self.selected = Some(h);
                self.drag = Some((self.levels, offset));
                Some(Change::Live)
            }
            Input::Move(p) => {
                let ((_, offset), h) = (self.drag?, self.selected?);
                // Both rows run the same width as the graph.
                let row = if matches!(h, Handle::OutBlack | Handle::OutWhite) { layout.output } else { layout.input };
                self.set(h, row.fraction(Point::new(p.x + offset, p.y))[0]);
                Some(Change::Live)
            }
            Input::Release => self.drag.take().map(|_| Change::Done),
            Input::Cancel => {
                self.levels = self.drag.take()?.0;
                Some(Change::Cancelled)
            }
            Input::Key { key, coarse } if self.drag.is_none() => {
                let by = match key {
                    Key::Left | Key::Down => -steps(coarse),
                    Key::Right | Key::Up => steps(coarse),
                    Key::Delete => return None,
                };
                let (h, before) = (self.selected?, self.levels);
                if h == Handle::Middle {
                    // The number itself: right moves the handle right, which lowers gamma.
                    self.levels.gamma = (self.levels.gamma - by * 0.01).clamp(*GAMMA.start(), *GAMMA.end());
                } else {
                    self.set(h, self.at(h) + by * STEP);
                }
                (self.levels != before).then_some(Change::Done)
            }
            Input::Key { .. } => None,
        }
    }

    pub fn shapes(&self, layout: &LevelsLayout, histogram: Option<&Histogram>, look: &GraphLook) -> Vec<Shape> {
        let mut out = vec![];
        graph(&mut out, layout.graph, histogram, look);
        out.push(Shape::Border { rect: layout.graph, radius: look.radius, width: 1.0, color: look.border });
        out.push(Shape::Field { rect: layout.output, radius: look.radius, field: Field::Grey });
        let grey = |v: f32| -> Rgba { [v, v, v, 1.0] };
        // Each handle is filled with the tone it stands for; its edge shows which is selected.
        let handles = [
            (Handle::Black, layout.input, grey(0.0)),
            (Handle::Middle, layout.input, grey(0.5)),
            (Handle::White, layout.input, grey(1.0)),
            (Handle::OutBlack, layout.output, grey(self.levels.out_black)),
            (Handle::OutWhite, layout.output, grey(self.levels.out_white)),
        ];
        for (h, row, tone) in handles {
            let at = row.at(self.at(h), 0.5);
            let ring = if self.selected == Some(h) { look.handle_active } else { look.handle };
            dot(&mut out, at, look.handle_radius, ring, look.handle_edge);
            let r = (look.handle_radius - 1.5).max(0.5);
            out.push(Shape::Fill { rect: Rect::new(at.x - r, at.y - r, r * 2.0, r * 2.0), radius: r, color: tone });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> LevelsLayout {
        LevelsLayout::new((255.0, 100.0), 14.0, 4.0, 0.0)
    }

    #[test]
    fn the_default_changes_nothing_and_ends_map_to_ends() {
        assert!(Levels::default().table(256).iter().enumerate().all(|(i, v)| (v - i as f32 / 255.0).abs() < 1e-6));
        let l = Levels { black: 0.2, white: 0.6, gamma: 2.0, out_black: 0.1, out_white: 0.9 };
        assert!((l.eval(0.1) - 0.1).abs() < 1e-6 && (l.eval(0.7) - 0.9).abs() < 1e-6);
        assert!((l.eval(l.middle()) - 0.5).abs() < 1e-5);
        assert!(l.eval(0.4) > Levels { gamma: 1.0, ..l }.eval(0.4), "gamma above 1 is brighter");
    }

    #[test]
    fn nonsense_levels_still_give_numbers() {
        let l = Levels { black: 1.0, white: 0.0, gamma: 0.0, out_black: f32::NAN, out_white: 7.0 };
        assert!(l.table(64).iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn dragging_the_midtone_sets_gamma() {
        let mut e = LevelsEditor::default();
        let l = layout();
        e.input(Input::Press(Point::new(127.5, 107.0)), &l);
        e.input(Input::Move(Point::new(255.0 * 0.25, 107.0)), &l);
        assert_eq!(e.input(Input::Release, &l), Some(Change::Done));
        assert!((e.levels().gamma - 2.0).abs() < 1e-4, "{}", e.levels().gamma);
    }

    #[test]
    fn black_stops_short_of_white() {
        let mut e = LevelsEditor::new(Levels { white: 0.5, ..Levels::default() });
        let l = layout();
        e.input(Input::Press(Point::new(0.0, 107.0)), &l);
        e.input(Input::Move(Point::new(900.0, 107.0)), &l);
        assert_eq!(e.levels(), e.levels().valid());
        assert!((e.levels().black - (0.5 - STEP)).abs() < 1e-6);
    }

    /// Black dragged up against white: all three handles within a pixel of each other.
    #[test]
    fn stacked_handles_come_apart_from_either_side() {
        let l = layout();
        for (v, press, moved) in [(1.0, 250.0, 100.0), (STEP, 4.0, 200.0)] {
            let mut e = LevelsEditor::new(Levels { black: v - STEP, white: v, ..Levels::default() });
            let before = e.levels();
            e.input(Input::Press(Point::new(press, 107.0)), &l);
            e.input(Input::Move(Point::new(moved, 107.0)), &l);
            assert!((e.levels().white - e.levels().black) > (before.white - before.black) + 0.1, "{v}: {:?}", e.levels());
        }
        let mut e = LevelsEditor::new(Levels { out_black: 0.5, out_white: 0.5, ..Levels::default() });
        e.input(Input::Press(Point::new(130.0, 122.0)), &l);
        e.input(Input::Move(Point::new(200.0, 122.0)), &l);
        assert!(e.levels().out_white > 0.7 && e.levels().out_black == 0.5);
    }

    #[test]
    fn cancel_and_keys() {
        let l = layout();
        let mut e = LevelsEditor::default();
        e.input(Input::Press(Point::new(255.0, 107.0)), &l);
        e.input(Input::Move(Point::new(100.0, 107.0)), &l);
        assert_eq!(e.input(Input::Cancel, &l), Some(Change::Cancelled));
        assert_eq!(e.levels(), Levels::default());
        assert_eq!(e.input(Input::Key { key: Key::Left, coarse: true }, &l), Some(Change::Done));
        assert!((e.levels().white - (1.0 - 10.0 * STEP)).abs() < 1e-6);
    }

    #[test]
    fn clipped_pixels_do_not_flatten_the_histogram() {
        assert_eq!(Histogram::from_counts(&[1000, 5, 10, 0, 900]).heights(), [1.0, 0.5, 1.0, 0.0, 1.0]);
        assert_eq!(Histogram::from_counts(&[0, 0]).heights(), [0.0, 0.0]);
        assert_eq!(Histogram::from_counts(&[]).heights(), [0.0; 0]);
        assert_eq!(Histogram::from_counts(&[4, 0, 0]).heights(), [1.0, 0.0, 0.0]);
    }
}
