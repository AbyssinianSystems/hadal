// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! One colour, edited on a square and strip or on a wheel and strip.

use crate::input::{Change, Input, Key, Point, REACH, Rect, steps};
use crate::shape::{Field, Rgba, Shape};
use crate::space::Space;

/// Hue in degrees (0 to 360), saturation and value 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

impl Hsv {
    pub fn to_rgb(self) -> [f32; 3] {
        // How far each channel is from full, by its distance around the hue circle.
        let channel = |n: f32| {
            let k = (n + self.h / 60.0).rem_euclid(6.0);
            self.v - self.v * self.s * k.min(4.0 - k).clamp(0.0, 1.0)
        };
        [channel(5.0), channel(3.0), channel(1.0)]
    }

    /// Grey has no hue and black no saturation; those come from `last`, so a colour dragged
    /// through grey or black keeps them.
    pub fn from_rgb([r, g, b]: [f32; 3], last: Hsv) -> Hsv {
        let v = r.max(g).max(b);
        let range = v - r.min(g).min(b);
        if v <= 0.0 {
            return Hsv { v: 0.0, ..last };
        }
        if range <= 0.0 {
            return Hsv { h: last.h, s: 0.0, v };
        }
        let sixth = if v == r {
            (g - b) / range
        } else if v == g {
            (b - r) / range + 2.0
        } else {
            (r - g) / range + 4.0
        };
        Hsv { h: (sixth * 60.0).rem_euclid(360.0), s: range / v, v }
    }
}

/// Where the picker's two parts are. The kind of layout is the kind of picker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickerLayout {
    /// Saturation and value on `square`, hue on the vertical `hue` strip.
    Square { square: Rect, hue: Rect },
    /// Hue and saturation on the disc inside `disc`, value on the vertical `value` strip.
    Wheel { disc: Rect, value: Rect },
}

impl PickerLayout {
    /// A square, then a hue strip as tall, `gap` apart, from the origin.
    pub fn square((width, height): (f32, f32), strip: f32, gap: f32) -> PickerLayout {
        PickerLayout::Square { square: Rect::new(0.0, 0.0, width, height), hue: Rect::new(width + gap, 0.0, strip, height) }
    }

    /// A disc, then a value strip as tall, `gap` apart, from the origin.
    pub fn wheel(size: f32, strip: f32, gap: f32) -> PickerLayout {
        PickerLayout::Wheel { disc: Rect::new(0.0, 0.0, size, size), value: Rect::new(size + gap, 0.0, strip, size) }
    }

    /// The far corner of both parts: how much room the widget needs from the origin.
    pub fn size(&self) -> (f32, f32) {
        let (a, b) = self.parts();
        ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height))
    }

    fn parts(&self) -> (Rect, Rect) {
        match *self {
            PickerLayout::Square { square, hue } => (square, hue),
            PickerLayout::Wheel { disc, value } => (disc, value),
        }
    }

    fn part_at(&self, p: Point) -> Option<Part> {
        let (main, strip) = self.parts();
        let in_main = match self {
            PickerLayout::Square { .. } => main.contains(p),
            // A little past the rim, so full saturation is easy to hit.
            PickerLayout::Wheel { .. } => p.distance(main.center()) <= disc_radius(main) + REACH / 2.0,
        };
        // The strip first: the wheel's reach past its rim may touch it.
        if strip.contains(p) { Some(Part::Strip) } else { in_main.then_some(Part::Main) }
    }
}

fn disc_radius(disc: Rect) -> f32 {
    disc.width.min(disc.height) / 2.0
}

/// The picker's chrome.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerLook {
    /// Corners of the square and strip.
    pub radius: f32,
    /// The markers. They sit on any colour, so they are drawn in two tones: `marker` inside
    /// `marker_edge`.
    pub marker: Rgba,
    pub marker_edge: Rgba,
    pub marker_radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// The square or disc.
    Main,
    Strip,
}

/// The state of a picker: a colour in one space.
///
/// It holds colours from 0 to 1 in that space. Brighter ones (HDR) are clipped on the way in.
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    space: Space,
    /// On the space's axes ([`Space::axes`]). Kept rather than derived from RGB, so hue and
    /// saturation survive a trip through grey or black.
    hsv: Hsv,
    drag: Option<(Part, Hsv)>,
    /// Where the keys go: the part last pressed.
    focus: Part,
}

impl Picker {
    /// `rgb`: stored values of `space`.
    pub fn new(space: Space, rgb: [f32; 3]) -> Picker {
        let mut p = Picker { space, hsv: Hsv::default(), drag: None, focus: Part::Main };
        p.set_rgb(rgb);
        p
    }

    pub fn space(&self) -> &Space {
        &self.space
    }

    pub fn hsv(&self) -> Hsv {
        self.hsv
    }

    /// The colour as stored values of [`Picker::space`].
    pub fn rgb(&self) -> [f32; 3] {
        let (axes, stored) = (self.space.axes(), self.space.transfer());
        let rgb = self.hsv.to_rgb();
        if axes == stored { rgb } else { rgb.map(|v| stored.encode(axes.decode(v))) }
    }

    /// [`Picker::rgb`] rounded to 8 bits, for a hex field.
    pub fn rgb8(&self) -> [u8; 3] {
        self.rgb().map(|v| (v * 255.0).round() as u8)
    }

    /// Replaces the colour. A value that is not a number counts as 0.
    pub fn set_rgb(&mut self, rgb: [f32; 3]) {
        let (axes, stored) = (self.space.axes(), self.space.transfer());
        let rgb = rgb.map(|v| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) });
        let on_axes = if axes == stored { rgb } else { rgb.map(|v| axes.encode(stored.decode(v))) };
        self.hsv = Hsv::from_rgb(on_axes, self.hsv);
    }

    /// Like [`Picker::set_rgb`], but leaves the picker alone when it already shows this colour.
    /// A host can echo back what it stored without 8-bit rounding moving the markers.
    pub fn set_rgb8(&mut self, rgb: [u8; 3]) {
        if self.rgb8() != rgb {
            self.set_rgb(rgb.map(|v| v as f32 / 255.0));
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn input(&mut self, input: Input, layout: &PickerLayout) -> Option<Change> {
        match input {
            Input::Press(p) => {
                let part = layout.part_at(p)?;
                self.focus = part;
                self.drag = Some((part, self.hsv));
                self.point(part, p, layout);
                Some(Change::Live)
            }
            Input::Move(p) => {
                let (part, _) = self.drag?;
                self.point(part, p, layout);
                Some(Change::Live)
            }
            Input::Release => self.drag.take().map(|_| Change::Done),
            Input::Cancel => {
                self.hsv = self.drag.take()?.1;
                Some(Change::Cancelled)
            }
            Input::Key { key, coarse } if self.drag.is_none() => {
                let before = self.hsv;
                self.key(key, steps(coarse), layout);
                (self.hsv != before).then_some(Change::Done)
            }
            Input::Key { .. } => None,
        }
    }

    fn point(&mut self, part: Part, p: Point, layout: &PickerLayout) {
        let (main, strip) = layout.parts();
        match (layout, part) {
            (PickerLayout::Square { .. }, Part::Main) => {
                let [x, y] = main.fraction(p);
                (self.hsv.s, self.hsv.v) = (x, 1.0 - y);
            }
            (PickerLayout::Square { .. }, Part::Strip) => self.hsv.h = strip.fraction(p)[1] * 360.0,
            (PickerLayout::Wheel { .. }, Part::Main) => {
                let c = main.center();
                let (dx, dy) = (p.x - c.x, c.y - p.y);
                // The centre is every hue at once: keep the one we had.
                if dx != 0.0 || dy != 0.0 {
                    self.hsv.h = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                }
                self.hsv.s = (dx.hypot(dy) / disc_radius(main)).min(1.0);
            }
            (PickerLayout::Wheel { .. }, Part::Strip) => self.hsv.v = 1.0 - strip.fraction(p)[1],
        }
    }

    /// One step is 1% or one degree.
    fn key(&mut self, key: Key, n: f32, layout: &PickerLayout) {
        let (right, up) = match key {
            Key::Left => (-n, 0.0),
            Key::Right => (n, 0.0),
            Key::Up => (0.0, n),
            Key::Down => (0.0, -n),
            Key::Delete => return,
        };
        let by = |v: f32, d: f32| (v + d / 100.0).clamp(0.0, 1.0);
        let c = &mut self.hsv;
        match (layout, self.focus) {
            (PickerLayout::Square { .. }, Part::Main) => (c.s, c.v) = (by(c.s, right), by(c.v, up)),
            // Hue runs down the strip.
            (PickerLayout::Square { .. }, Part::Strip) => c.h = (c.h - up).clamp(0.0, 360.0),
            (PickerLayout::Wheel { .. }, Part::Main) => {
                // Unwrapped when nothing turns, so 360 stays where a strip left it.
                if right != 0.0 {
                    c.h = (c.h + right).rem_euclid(360.0);
                }
                c.s = by(c.s, up);
            }
            (PickerLayout::Wheel { .. }, Part::Strip) => c.v = by(c.v, up),
        }
    }

    pub fn shapes(&self, layout: &PickerLayout, look: &PickerLook) -> Vec<Shape> {
        let (main, strip) = layout.parts();
        let Hsv { h, s, v } = self.hsv;
        let (main_field, strip_field, marker, level) = match layout {
            PickerLayout::Square { .. } => (Field::SatVal { hue: h }, Field::Hue, main.at(s, 1.0 - v), h / 360.0),
            PickerLayout::Wheel { .. } => {
                let (c, r, a) = (main.center(), disc_radius(main) * s, h.to_radians());
                (Field::Wheel { value: v }, Field::Value { hue: h, sat: s }, Point::new(c.x + r * a.cos(), c.y - r * a.sin()), 1.0 - v)
            }
        };
        let mut out = vec![
            Shape::Field { rect: main, radius: look.radius, field: main_field },
            Shape::Field { rect: strip, radius: look.radius, field: strip_field },
        ];
        let ring = |r: f32, color| {
            let rect = Rect::new(marker.x - r, marker.y - r, r * 2.0, r * 2.0);
            Shape::Border { rect, radius: r, width: 2.0, color }
        };
        out.push(ring(look.marker_radius + 1.0, look.marker_edge));
        out.push(ring(look.marker_radius, look.marker));
        // A bar across the strip, held inside its ends.
        let y = (strip.y + strip.height * level).clamp(strip.y + 2.0, strip.y + strip.height - 2.0);
        out.push(Shape::Fill { rect: Rect::new(strip.x, y - 2.0, strip.width, 4.0), radius: 0.0, color: look.marker_edge });
        out.push(Shape::Fill { rect: Rect::new(strip.x, y - 1.0, strip.width, 2.0), radius: 0.0, color: look.marker });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> PickerLayout {
        PickerLayout::square((150.0, 120.0), 14.0, 8.0)
    }

    fn wheel() -> PickerLayout {
        PickerLayout::wheel(120.0, 14.0, 8.0)
    }

    #[test]
    fn every_8_bit_colour_survives_the_trip_through_hsv() {
        // Every fifth value per channel, ends included: 52^3 colours, in each kind of space.
        for space in [Space::srgb(), Space::adobe_rgb()] {
            let mut p = Picker::new(space, [0.0; 3]);
            for i in 0..52u32.pow(3) {
                let c = [i % 52, i / 52 % 52, i / 2704].map(|v| (v * 5) as u8);
                p.set_rgb8(c);
                assert_eq!(p.rgb8(), c);
            }
        }
    }

    #[test]
    fn a_linear_space_stores_light_but_its_axes_are_encoded() {
        let l = square();
        let mut p = Picker::new(Space::srgb().linear(), [0.0; 3]);
        // Left edge, halfway up: a mid grey to the eye.
        p.input(Input::Press(Point::new(0.0, 60.0)), &l);
        let [r, ..] = p.rgb();
        assert!((r - 0.214).abs() < 1e-3, "{r}");
        p.set_rgb([0.5, 0.25, 0.125]);
        assert!(p.rgb().iter().zip([0.5, 0.25, 0.125]).all(|(a, b)| (a - b).abs() < 1e-5), "{:?}", p.rgb());
    }

    #[test]
    fn hue_and_saturation_survive_black_and_grey() {
        let l = square();
        let mut p = Picker::new(Space::srgb(), [0.0, 0.5, 1.0]);
        let hue = p.hsv().h;
        p.input(Input::Press(Point::new(150.0, 120.0)), &l);
        assert_eq!(p.rgb8(), [0; 3]);
        p.input(Input::Release, &l);
        // The host echoes what it stored.
        p.set_rgb8([0; 3]);
        p.set_rgb([0.5; 3]);
        assert_eq!(p.hsv().h, hue);
    }

    #[test]
    fn echoing_the_stored_colour_does_not_move_the_picker() {
        let l = square();
        let mut p = Picker::new(Space::srgb(), [0.02, 0.01, 0.015]);
        p.input(Input::Press(Point::new(37.3, 117.9)), &l);
        p.input(Input::Release, &l);
        let before = p.clone();
        p.set_rgb8(p.rgb8());
        assert_eq!(p, before);
    }

    #[test]
    fn a_drag_goes_on_outside_and_ends_once() {
        let l = square();
        let mut p = Picker::new(Space::srgb(), [0.5; 3]);
        assert_eq!(p.input(Input::Move(Point::new(10.0, 10.0)), &l), None, "no press yet");
        assert_eq!(p.input(Input::Press(Point::new(155.0, 5.0)), &l), None, "between the parts");
        assert_eq!(p.input(Input::Press(Point::new(10.0, 10.0)), &l), Some(Change::Live));
        // Over the hue strip and beyond: still the square's drag.
        assert_eq!(p.input(Input::Move(Point::new(900.0, -50.0)), &l), Some(Change::Live));
        assert_eq!((p.hsv().s, p.hsv().v), (1.0, 1.0));
        assert_eq!(p.input(Input::Release, &l), Some(Change::Done));
        assert_eq!(p.input(Input::Release, &l), None);
    }

    #[test]
    fn cancel_puts_the_colour_back() {
        let l = wheel();
        let mut p = Picker::new(Space::srgb(), [0.2, 0.4, 0.6]);
        let before = p.hsv();
        p.input(Input::Press(Point::new(100.0, 60.0)), &l);
        assert_ne!(p.hsv(), before);
        assert_eq!(p.input(Input::Cancel, &l), Some(Change::Cancelled));
        assert_eq!(p.hsv(), before);
    }

    #[test]
    fn the_wheel_reads_angle_and_distance_and_its_marker_sits_there() {
        let l = wheel();
        let mut p = Picker::new(Space::srgb(), [1.0; 3]);
        // Straight up, half way out.
        p.input(Input::Press(Point::new(60.0, 30.0)), &l);
        assert!((p.hsv().h - 90.0).abs() < 1e-3 && (p.hsv().s - 0.5).abs() < 1e-5, "{:?}", p.hsv());
        let look = PickerLook { radius: 4.0, marker: [1.0; 4], marker_edge: [0.0; 4], marker_radius: 5.0 };
        let marker = p.shapes(&l, &look).into_iter().find_map(|s| match s {
            Shape::Border { rect, .. } => Some(rect.center()),
            _ => None,
        });
        assert!(marker.unwrap().distance(Point::new(60.0, 30.0)) < 1e-3);
        // The exact centre has no angle: the hue stays.
        p.input(Input::Move(Point::new(60.0, 60.0)), &l);
        assert_eq!((p.hsv().h, p.hsv().s), (90.0, 0.0));
        assert_eq!(p.rgb8(), [255; 3]);
    }

    #[test]
    fn keys_move_the_part_last_pressed() {
        let l = square();
        let key = |key, coarse| Input::Key { key, coarse };
        let mut p = Picker::new(Space::srgb(), [0.5, 0.25, 0.25]);
        let s = p.hsv().s;
        assert_eq!(p.input(key(Key::Right, true), &l), Some(Change::Done));
        assert!((p.hsv().s - s - 0.1).abs() < 1e-6);
        p.input(Input::Press(Point::new(160.0, 60.0)), &l);
        p.input(Input::Release, &l);
        p.input(key(Key::Up, false), &l);
        assert!((p.hsv().h - 179.0).abs() < 1e-3);
        assert_eq!(p.input(key(Key::Delete, false), &l), None);
    }
}
