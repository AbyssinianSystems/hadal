// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a host tells a widget, and what the widget answers.

/// A position in the widget's own coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    pub fn distance(self, to: Point) -> f32 {
        (self.x - to.x).hypot(self.y - to.y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect { x, y, width, height }
    }

    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.x + self.width && p.y >= self.y && p.y <= self.y + self.height
    }

    pub fn center(self) -> Point {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// Where `p` is across the rectangle, 0 to 1 on both axes from the top left, held at the
    /// edges.
    pub(crate) fn fraction(self, p: Point) -> [f32; 2] {
        let at = |v: f32, start: f32, len: f32| if len > 0.0 { ((v - start) / len).clamp(0.0, 1.0) } else { 0.0 };
        [at(p.x, self.x, self.width), at(p.y, self.y, self.height)]
    }

    /// The reverse of [`Rect::fraction`].
    pub(crate) fn at(self, x: f32, y: f32) -> Point {
        Point::new(self.x + self.width * x, self.y + self.height * y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    /// Removes the selected curve point.
    Delete,
}

/// One input event. The host sends `Move` and `Release` for a drag that started here even when
/// the pointer has left the widget. A `Move` with no press before it does nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Press(Point),
    Move(Point),
    Release,
    /// Ends the drag and puts back the value from before it (Escape, lost pointer).
    Cancel,
    /// `coarse`: ten steps at once (Shift held).
    Key {
        key: Key,
        coarse: bool,
    },
}

/// What an [`Input`] did to the widget's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// The value moved and the drag goes on: preview it, record nothing.
    Live,
    /// The edit is finished: run one command with the value. Comes once per drag or key press.
    Done,
    /// The drag was cancelled and the old value is back.
    Cancelled,
}

/// How far from a handle's centre a press still takes hold of it.
pub(crate) const REACH: f32 = 10.0;

/// Steps for one key press.
pub(crate) fn steps(coarse: bool) -> f32 {
    if coarse { 10.0 } else { 1.0 }
}
