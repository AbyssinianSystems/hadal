// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tone curve and its editor.

use crate::input::{Change, Input, Key, Point, REACH, Rect, steps};
use crate::levels::Histogram;
use crate::shape::{GraphLook, Shape, dot, graph};

/// The most points a curve holds.
pub const MAX_POINTS: usize = 16;

/// The least distance between two points along the input axis: one 8-bit step.
const GAP: f32 = 1.0 / 255.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveError {
    /// Fewer than 2 points, or more than [`MAX_POINTS`].
    Count(usize),
    /// This point is outside 0 to 1, or not a number.
    Range(usize),
    /// This point does not sit at least one 8-bit step to the right of the one before it.
    Order(usize),
}

impl std::fmt::Display for CurveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CurveError::Count(n) => write!(f, "a curve has 2 to {MAX_POINTS} points, not {n}"),
            CurveError::Range(i) => write!(f, "curve point {} is outside 0 to 1", i + 1),
            CurveError::Order(i) => write!(f, "curve point {} is not to the right of the one before it", i + 1),
        }
    }
}

impl std::error::Error for CurveError {}

/// Input to output, both 0 to 1, through a few points.
///
/// It works on stored (encoded) values of whatever space the host's image is in. Between points
/// it is a monotone cubic (Fritsch and Carlson): smooth, and never beyond the two points it
/// joins, so a rising set of points cannot make a curve that dips or clips. [`Curve::straight`]
/// makes one of straight lines instead. Before the first point and after the last it is flat.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    points: Vec<[f32; 2]>,
    straight: bool,
}

impl Default for Curve {
    /// Output equals input.
    fn default() -> Curve {
        Curve { points: vec![[0.0, 0.0], [1.0, 1.0]], straight: false }
    }
}

impl Curve {
    pub fn new(points: Vec<[f32; 2]>) -> Result<Curve, CurveError> {
        if !(2..=MAX_POINTS).contains(&points.len()) {
            return Err(CurveError::Count(points.len()));
        }
        if let Some(i) = points.iter().position(|p| !p.iter().all(|v| (0.0..=1.0).contains(v))) {
            return Err(CurveError::Range(i));
        }
        // Half a step of slack: points saved with a few decimals still load.
        if let Some(i) = points.windows(2).position(|w| w[1][0] - w[0][0] < GAP * 0.5) {
            return Err(CurveError::Order(i + 1));
        }
        Ok(Curve { points, straight: false })
    }

    /// With straight lines between the points. It stays so while it is edited.
    pub fn straight(points: Vec<[f32; 2]>) -> Result<Curve, CurveError> {
        Ok(Curve { straight: true, ..Curve::new(points)? })
    }

    pub fn points(&self) -> &[[f32; 2]] {
        &self.points
    }

    pub fn eval(&self, x: f32) -> f32 {
        self.eval_with(&self.tangents(), x)
    }

    /// The curve at `n` even steps from 0 to 1, for a lookup table.
    pub fn table(&self, n: usize) -> Vec<f32> {
        let m = self.tangents();
        let last = n.saturating_sub(1).max(1) as f32;
        (0..n).map(|i| self.eval_with(&m, i as f32 / last)).collect()
    }

    /// Slope at each point.
    fn tangents(&self) -> Vec<f32> {
        let p = &self.points;
        let slope: Vec<f32> = p.windows(2).map(|w| (w[1][1] - w[0][1]) / (w[1][0] - w[0][0])).collect();
        let mut m: Vec<f32> = (0..p.len())
            .map(|i| match (i.checked_sub(1).map(|b| slope[b]), slope.get(i)) {
                (Some(a), Some(&b)) if a * b <= 0.0 => 0.0,
                (Some(a), Some(&b)) => (a + b) / 2.0,
                (Some(a), None) => a,
                (None, Some(&b)) => b,
                (None, None) => 0.0,
            })
            .collect();
        for (i, &d) in slope.iter().enumerate() {
            if d == 0.0 {
                (m[i], m[i + 1]) = (0.0, 0.0);
                continue;
            }
            let (a, b) = (m[i] / d, m[i + 1] / d);
            let len = a.hypot(b);
            if len > 3.0 {
                (m[i], m[i + 1]) = (3.0 * a / len * d, 3.0 * b / len * d);
            }
        }
        m
    }

    fn eval_with(&self, m: &[f32], x: f32) -> f32 {
        let p = &self.points;
        let after = p.partition_point(|q| q[0] <= x);
        if after == 0 {
            return p[0][1];
        }
        if after == p.len() {
            return p[after - 1][1];
        }
        let ([x0, y0], [x1, y1]) = (p[after - 1], p[after]);
        let width = x1 - x0;
        let t = (x - x0) / width;
        if self.straight {
            return y0 + (y1 - y0) * t;
        }
        let (t2, t3) = (t * t, t * t * t);
        let y = y0 * (2.0 * t3 - 3.0 * t2 + 1.0)
            + m[after - 1] * width * (t3 - 2.0 * t2 + t)
            + y1 * (3.0 * t2 - 2.0 * t3)
            + m[after] * width * (t3 - t2);
        // Rounding only; the maths stays between the two.
        y.clamp(y0.min(y1), y0.max(y1))
    }

    /// Moves point `i`, held between its neighbours.
    fn move_point(&mut self, i: usize, x: f32, y: f32) {
        let low = i.checked_sub(1).map_or(0.0, |b| self.points[b][0] + GAP);
        let high = self.points.get(i + 1).map_or(1.0, |n| n[0] - GAP);
        // Points loaded closer than two steps leave no room: stay put on that axis.
        let x = if low <= high { x.clamp(low, high) } else { self.points[i][0] };
        self.points[i] = [x, y.clamp(0.0, 1.0)];
    }

    /// Adds a point and returns its index, or `None` when the curve is full or another point is
    /// too close.
    fn add(&mut self, x: f32, y: f32) -> Option<usize> {
        let i = self.points.partition_point(|p| p[0] < x);
        let near = |p: Option<&[f32; 2]>| p.is_some_and(|p| (p[0] - x).abs() < GAP);
        if self.points.len() >= MAX_POINTS || near(self.points.get(i)) || near(i.checked_sub(1).and_then(|b| self.points.get(b))) {
            return None;
        }
        self.points.insert(i, [x, y]);
        Some(i)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Drag {
    before: Curve,
    selected_before: Option<usize>,
    /// From the pointer to the point, so taking hold of it does not move it.
    offset: Point,
}

/// Edits a [`Curve`] on a graph: press empty space to add a point, drag a point to move it,
/// Delete to remove the selected one. The first and last point stay.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CurveEditor {
    curve: Curve,
    selected: Option<usize>,
    drag: Option<Drag>,
}

impl CurveEditor {
    pub fn new(curve: Curve) -> CurveEditor {
        CurveEditor { curve, ..CurveEditor::default() }
    }

    pub fn curve(&self) -> &Curve {
        &self.curve
    }

    /// Replaces the curve and ends any drag. The same curve again changes nothing.
    pub fn set_curve(&mut self, curve: Curve) {
        if self.curve != curve {
            *self = CurveEditor::new(curve);
        }
    }

    /// The point the keys act on.
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn input(&mut self, input: Input, graph: Rect) -> Option<Change> {
        match input {
            Input::Press(p) => self.press(p, graph),
            Input::Move(p) => {
                let (d, i) = (self.drag.as_ref()?, self.selected?);
                let [x, y] = graph.fraction(Point::new(p.x + d.offset.x, p.y + d.offset.y));
                self.curve.move_point(i, x, 1.0 - y);
                Some(Change::Live)
            }
            Input::Release => self.drag.take().map(|_| Change::Done),
            Input::Cancel => {
                let d = self.drag.take()?;
                (self.curve, self.selected) = (d.before, d.selected_before);
                Some(Change::Cancelled)
            }
            Input::Key { key, coarse } if self.drag.is_none() => self.key(key, steps(coarse) * GAP),
            Input::Key { .. } => None,
        }
    }

    fn press(&mut self, p: Point, graph: Rect) -> Option<Change> {
        let place = |q: &[f32; 2]| graph.at(q[0], 1.0 - q[1]);
        let nearest = self
            .curve
            .points
            .iter()
            .enumerate()
            .map(|(i, q)| (i, place(q).distance(p)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, d)| *d <= REACH);
        let (before, selected_before) = (self.curve.clone(), self.selected);
        let (i, offset) = match nearest {
            Some((i, _)) => {
                let at = place(&self.curve.points[i]);
                (i, Point::new(at.x - p.x, at.y - p.y))
            }
            None if graph.contains(p) => {
                let [x, y] = graph.fraction(p);
                (self.curve.add(x, 1.0 - y)?, Point::default())
            }
            None => return None,
        };
        self.selected = Some(i);
        self.drag = Some(Drag { before, selected_before, offset });
        Some(Change::Live)
    }

    fn key(&mut self, key: Key, n: f32) -> Option<Change> {
        let i = self.selected?;
        let before = self.curve.clone();
        let [x, y] = self.curve.points[i];
        match key {
            Key::Left => self.curve.move_point(i, x - n, y),
            Key::Right => self.curve.move_point(i, x + n, y),
            Key::Up => self.curve.move_point(i, x, y + n),
            Key::Down => self.curve.move_point(i, x, y - n),
            Key::Delete if i > 0 && i + 1 < self.curve.points.len() => {
                self.curve.points.remove(i);
                self.selected = None;
            }
            Key::Delete => {}
        }
        (self.curve != before).then_some(Change::Done)
    }

    pub fn shapes(&self, rect: Rect, histogram: Option<&Histogram>, look: &GraphLook) -> Vec<Shape> {
        let mut out = vec![];
        graph(&mut out, rect, histogram, look);
        out.push(Shape::Border { rect, radius: look.radius, width: 1.0, color: look.border });
        // Every 2 px, and at each point, so a steep step is not cut short.
        let n = (rect.width / 2.0).ceil().clamp(1.0, 4096.0) as usize;
        let mut xs: Vec<f32> = (0..=n).map(|i| i as f32 / n as f32).chain(self.curve.points.iter().map(|p| p[0])).collect();
        xs.sort_by(f32::total_cmp);
        xs.dedup();
        let m = self.curve.tangents();
        let line: Vec<Point> = xs.iter().map(|&x| rect.at(x, 1.0 - self.curve.eval_with(&m, x))).collect();
        out.extend(line.windows(2).map(|w| Shape::Line { from: w[0], to: w[1], width: look.line_width, color: look.line }));
        for (i, p) in self.curve.points.iter().enumerate() {
            let fill = if self.selected == Some(i) { look.handle_active } else { look.handle };
            dot(&mut out, rect.at(p[0], 1.0 - p[1]), look.handle_radius, fill, look.handle_edge);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAPH: Rect = Rect::new(10.0, 20.0, 200.0, 100.0);

    #[test]
    fn the_default_changes_nothing() {
        for (i, v) in Curve::default().table(256).iter().enumerate() {
            assert!((v - i as f32 / 255.0).abs() < 1e-6, "{i}: {v}");
        }
    }

    #[test]
    fn it_passes_through_its_points_and_is_flat_outside_them() {
        let points = vec![[0.1, 0.2], [0.4, 0.3], [0.8, 0.9]];
        let c = Curve::new(points.clone()).unwrap();
        for [x, y] in points {
            assert!((c.eval(x) - y).abs() < 1e-6);
        }
        assert_eq!((c.eval(0.0), c.eval(1.0)), (0.2, 0.9));
    }

    /// A plain cubic spline dips below 0 and rises past 1 here.
    #[test]
    fn rising_points_never_dip_or_overshoot() {
        let c = Curve::new(vec![[0.0, 0.0], [0.45, 0.02], [0.5, 0.98], [1.0, 1.0]]).unwrap();
        let t = c.table(1000);
        assert!(t.windows(2).all(|w| w[1] >= w[0] - 1e-6));
        assert!(t.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn a_straight_curve_stays_straight_when_edited() {
        let mut e = CurveEditor::new(Curve::straight(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap());
        e.input(Input::Press(GRAPH.at(0.5, 0.0)), GRAPH);
        e.input(Input::Release, GRAPH);
        assert_eq!(e.curve().points().len(), 3);
        assert!((e.curve().eval(0.25) - 0.5).abs() < 1e-5 && (e.curve().eval(0.1) - 0.2).abs() < 1e-5);
    }

    #[test]
    fn bad_points_are_refused() {
        assert_eq!(Curve::new(vec![[0.0, 0.0]]), Err(CurveError::Count(1)));
        assert_eq!(Curve::new(vec![[0.0, 0.0], [1.0, f32::NAN]]), Err(CurveError::Range(1)));
        assert_eq!(Curve::new(vec![[0.5, 0.0], [0.5, 1.0]]), Err(CurveError::Order(1)));
        let many = (0..=MAX_POINTS).map(|i| [i as f32 / 20.0, 0.0]).collect();
        assert_eq!(Curve::new(many), Err(CurveError::Count(MAX_POINTS + 1)));
    }

    #[test]
    fn press_adds_a_point_drag_moves_it_and_release_ends_one_edit() {
        let mut e = CurveEditor::default();
        assert_eq!(e.input(Input::Press(GRAPH.at(0.5, 0.2)), GRAPH), Some(Change::Live));
        assert_eq!(e.input(Input::Move(GRAPH.at(0.25, 0.4)), GRAPH), Some(Change::Live));
        assert_eq!(e.input(Input::Release, GRAPH), Some(Change::Done));
        assert_eq!(e.input(Input::Release, GRAPH), None);
        let [x, y] = e.curve().points()[1];
        assert!((x - 0.25).abs() < 1e-5 && (y - 0.6).abs() < 1e-5, "{x} {y}");
    }

    #[test]
    fn taking_hold_of_a_point_off_centre_does_not_move_it() {
        let mut e = CurveEditor::new(Curve::new(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]).unwrap());
        let before = e.curve().clone();
        let at = GRAPH.at(0.5, 0.5);
        let off = Point::new(at.x + 4.0, at.y - 3.0);
        e.input(Input::Press(off), GRAPH);
        e.input(Input::Move(off), GRAPH);
        for (a, b) in e.curve().points().iter().zip(before.points()) {
            assert!((a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5);
        }
    }

    #[test]
    fn a_dragged_point_stops_at_its_neighbours_and_the_curve_stays_valid() {
        let mut e = CurveEditor::new(Curve::new(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]).unwrap());
        e.input(Input::Press(GRAPH.at(0.5, 0.5)), GRAPH);
        for x in [-500.0, 5000.0] {
            e.input(Input::Move(Point::new(x, 0.0)), GRAPH);
            assert!(Curve::new(e.curve().points().to_vec()).is_ok(), "{:?}", e.curve());
        }
    }

    #[test]
    fn cancel_takes_back_an_added_point() {
        let mut e = CurveEditor::default();
        e.input(Input::Press(GRAPH.at(0.5, 0.2)), GRAPH);
        assert_eq!(e.input(Input::Cancel, GRAPH), Some(Change::Cancelled));
        assert_eq!((e.curve(), e.selected()), (&Curve::default(), None));
    }

    #[test]
    fn delete_removes_inner_points_only() {
        let del = Input::Key { key: Key::Delete, coarse: false };
        let mut e = CurveEditor::default();
        assert_eq!(e.input(del, GRAPH), None, "nothing selected");
        e.input(Input::Press(GRAPH.at(0.0, 1.0)), GRAPH);
        e.input(Input::Release, GRAPH);
        assert_eq!(e.input(del, GRAPH), None, "the first point stays");
        e.input(Input::Press(GRAPH.at(0.5, 0.2)), GRAPH);
        e.input(Input::Release, GRAPH);
        assert_eq!(e.input(del, GRAPH), Some(Change::Done));
        assert_eq!(e.curve(), &Curve::default());
    }

    #[test]
    fn a_full_curve_takes_no_more_points() {
        let full: Vec<_> = (0..MAX_POINTS).map(|i| [i as f32 / 15.0, 0.0]).collect();
        let mut e = CurveEditor::new(Curve::new(full).unwrap());
        assert_eq!(e.input(Input::Press(GRAPH.at(0.5, 0.1)), GRAPH), None);
        assert!(!e.curve().points().is_empty() && e.drag.is_none());
    }
}
