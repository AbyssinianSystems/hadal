// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! From a pen's points to dabs: smoothing, a curve through the points, spacing, and what the brush's
//! settings are at each dab. The same for every device.
//!
//! Dabs depend on the points alone, never on how many came at once.

use brush_model::{Brush, Drive, Input, Joined, Mode, Point, Setting, Setup, Symmetry};
use std::f64::consts::TAU;

/// The most dabs a stroke may have, counting symmetry's.
pub const MAX_DABS: usize = 1 << 20;

/// The averaging time of full smoothing.
const SMOOTHING_MS: f64 = 300.0;
/// The averaging time of the speed: events come unevenly.
const SPEED_MS: f64 = 30.0;
/// Curves become straight pieces about this long.
const PIECE_PX: f64 = 2.0;
const MAX_PIECES: f64 = 1024.0;

/// The stroke has more than [`MAX_DABS`].
#[derive(Debug, PartialEq, Eq)]
pub struct TooLong;

/// One print of the brush, with its settings worked out.
#[derive(Clone, Debug, PartialEq)]
pub struct Dab {
    /// Its middle, in canvas pixels.
    pub at: [f64; 2],
    /// What brings the tip's own coordinates, -1 to 1 each way, to canvas pixels from its middle:
    /// x = m[0] * u + m[1] * v, y = m[2] * u + m[3] * v.
    pub shape: [f64; 4],
    /// The same for the second tip, and its middle.
    pub second_at: [f64; 2],
    pub second_shape: [f64; 4],
    pub hardness: f64,
    pub flow: f64,
    pub opacity: f64,
    pub grain: f64,
    pub second: f64,
    pub color: [f32; 3],
    /// In the wet: how much of the dab is the brush's own paint, how much of the colour picked up before
    /// stays, and which of symmetry's copies this is. Each picks up for itself.
    pub own: f64,
    pub keep: f64,
    pub lane: u32,
}

/// A point after smoothing.
#[derive(Clone, Copy)]
struct Node {
    x: f64,
    y: f64,
    pressure: f64,
    tilt: f64,
    lean: f64,
    turn: f64,
    time: f64,
    speed: f64,
}

/// Between two directions in turns, the short way around.
fn between_turns(a: f64, b: f64, t: f64) -> f64 {
    let way = (b - a + 0.5).rem_euclid(1.0) - 0.5;
    (a + way * t).rem_euclid(1.0)
}

impl Node {
    fn to(&self, o: &Node, t: f64) -> Node {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        Node {
            x: mix(self.x, o.x),
            y: mix(self.y, o.y),
            pressure: mix(self.pressure, o.pressure),
            tilt: mix(self.tilt, o.tilt),
            lean: between_turns(self.lean, o.lean, t),
            turn: between_turns(self.turn, o.turn, t),
            time: mix(self.time, o.time),
            speed: mix(self.speed, o.speed),
        }
    }
}

/// A number from 0 up to 1 for dab `index`, another for each `what`: SplitMix64's mixing steps (Steele,
/// Lea and Flood, 2014).
fn random(seed: u64, index: u64, what: u64) -> f64 {
    let mut h = seed;
    for v in [index, what] {
        h = (h ^ v).wrapping_add(0x9E37_79B9_7F4A_7C15);
        h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        h ^= h >> 31;
    }
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// What random numbers are for. A drive's is its place in the list.
const FOR_SCATTER: u64 = 1 << 32;
const FOR_SECOND: u64 = 2 << 32;
/// In place of a dab's index.
const WHOLE_STROKE: u64 = u64::MAX;

/// Turns points into dabs, one point at a time.
pub struct Placer {
    setup: Setup,
    copies: Vec<[f64; 4]>,
    /// The stroke's length, once known: a taper at the end needs it.
    length: Option<f64>,
    /// Only walks along the path.
    dry: bool,
    start: Option<f64>,
    /// The last point as it came, and after smoothing.
    raw: Option<Node>,
    last: Option<Node>,
    /// Halfway to `last`, where the curve so far ends.
    end: Option<Node>,
    travel: f64,
    until_next: f64,
    last_dab: f64,
    steps: u64,
    dabs: usize,
}

impl Placer {
    pub fn new(setup: &Setup, length: Option<f64>) -> Placer {
        Placer {
            copies: copies(&setup.symmetry),
            setup: setup.clone(),
            length,
            dry: false,
            start: None,
            raw: None,
            last: None,
            end: None,
            travel: 0.0,
            until_next: 0.0,
            last_dab: 0.0,
            steps: 0,
            dabs: 0,
        }
    }

    /// How long the stroke through `points` is.
    pub fn measure(setup: &Setup, points: &[Point]) -> f64 {
        let mut placer = Placer { dry: true, ..Placer::new(setup, None) };
        let mut none = vec![];
        for p in points {
            // Without dabs it cannot be too long.
            let _ = placer.push(p, &mut none);
        }
        let _ = placer.finish(&mut none);
        placer.travel
    }

    pub fn push(&mut self, p: &Point, out: &mut Vec<Dab>) -> Result<(), TooLong> {
        let start = *self.start.get_or_insert(p.time.into());
        // A point from before the last one counts as at the same time.
        let time = (f64::from(p.time) - start).max(self.raw.map_or(0.0, |r| r.time));
        let raw = Node {
            x: p.x.into(),
            y: p.y.into(),
            pressure: p.pressure.into(),
            tilt: p.tilt.into(),
            lean: p.tilt_direction.into(),
            turn: p.rotation.into(),
            time,
            speed: 0.0,
        };
        self.raw = Some(raw);
        let Some(last) = self.last else {
            self.last = Some(raw);
            return Ok(());
        };
        let elapsed = time - last.time;
        let string = f64::from(self.setup.brush.string);
        let away = (raw.x - last.x).hypot(raw.y - last.y);
        let pulled = if string == 0.0 { 1.0 } else { (1.0 - string / away.max(1e-9)).max(0.0) };
        let averaging = f64::from(self.setup.brush.smoothing) * SMOOTHING_MS;
        let follows = if averaging == 0.0 { 1.0 } else { 1.0 - (-elapsed / averaging).exp() };
        let (x, y) = (last.x + (raw.x - last.x) * pulled * follows, last.y + (raw.y - last.y) * pulled * follows);
        self.node(Node { x, y, ..raw }, out)
    }

    /// Goes on to `next`, whose speed is not known yet.
    fn node(&mut self, mut next: Node, out: &mut Vec<Dab>) -> Result<(), TooLong> {
        let last = self.last.expect("there was a point before");
        let elapsed = next.time - last.time;
        next.speed = last.speed;
        if elapsed > 0.0 {
            let now = (next.x - last.x).hypot(next.y - last.y) / elapsed * 1000.0;
            next.speed += (now - last.speed) * (1.0 - (-elapsed / SPEED_MS).exp());
        }
        let half = last.to(&next, 0.5);
        self.last = Some(next);
        match self.end.replace(half) {
            None => self.line(&last, &half, out),
            Some(from) => self.curve(&from, &last, &half, out),
        }
    }

    /// The rest of the stroke: where smoothing lagged behind, it now catches up.
    pub fn finish(&mut self, out: &mut Vec<Dab>) -> Result<(), TooLong> {
        let (Some(raw), Some(last)) = (self.raw, self.last) else { return Ok(()) };
        if (raw.x, raw.y) != (last.x, last.y) {
            self.node(raw, out)?;
        }
        let last = self.last.unwrap_or(last);
        if let Some(from) = self.end {
            self.line(&from, &last, out)?;
        }
        if self.steps == 0 && !self.dry {
            // It never moved.
            self.step(&last, 0.0, out)?;
        }
        Ok(())
    }

    /// Along the parabola that leaves `from` and reaches `to` in the direction of `by`.
    fn curve(&mut self, from: &Node, by: &Node, to: &Node, out: &mut Vec<Dab>) -> Result<(), TooLong> {
        let length = (by.x - from.x).hypot(by.y - from.y) + (to.x - by.x).hypot(to.y - by.y);
        let pieces = (length / PIECE_PX).ceil().clamp(1.0, MAX_PIECES);
        let mut before = *from;
        for i in 1..=pieces as u32 {
            let t = f64::from(i) / pieces;
            let bend = |a: f64, b: f64, c: f64| (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * b + t * t * c;
            let here = Node { x: bend(from.x, by.x, to.x), y: bend(from.y, by.y, to.y), ..from.to(to, t) };
            self.line(&before, &here, out)?;
            before = here;
        }
        Ok(())
    }

    fn line(&mut self, a: &Node, b: &Node, out: &mut Vec<Dab>) -> Result<(), TooLong> {
        let length = (b.x - a.x).hypot(b.y - a.y);
        if length == 0.0 {
            return Ok(());
        }
        let start = self.travel;
        if !self.dry {
            let direction = ((b.y - a.y).atan2(b.x - a.x) / TAU).rem_euclid(1.0);
            let mut along = self.until_next;
            while along < length {
                self.travel = start + along;
                along += self.step(&a.to(b, along / length), direction, out)?;
            }
            self.until_next = along - length;
        }
        self.travel = start + length;
        Ok(())
    }

    /// The dabs at one place. Returns how far it is to the next.
    fn step(&mut self, n: &Node, direction: f64, out: &mut Vec<Dab>) -> Result<f64, TooLong> {
        let b = &self.setup.brush;
        let (seed, step) = (self.setup.seed, self.steps * 16);
        let along = |span: f32, v: f64| (v / f64::from(span)).clamp(0.0, 1.0);
        let input = |index: u64, i: usize, d: &Drive| match d.input {
            Input::Pressure => n.pressure,
            Input::Tilt => n.tilt,
            Input::TiltDirection => n.lean,
            Input::Rotation => n.turn,
            Input::Speed => along(d.span, n.speed),
            Input::Direction => direction,
            Input::Distance => along(d.span, self.travel),
            Input::Time => along(d.span, n.time),
            Input::Random => random(seed, index, i as u64),
            Input::StrokeRandom => random(seed, WHOLE_STROKE, i as u64),
        };
        let value = |index: u64, setting: Setting| {
            let info = setting.info();
            let mut v = f64::from(b.get(setting));
            for (i, d) in b.drives.iter().enumerate().filter(|(_, d)| d.setting == setting) {
                let by = f64::from(d.curve.at(input(index, i, d) as f32));
                match info.joined {
                    Joined::Multiplied => v *= by,
                    Joined::Added => v += by * f64::from(info.max),
                }
            }
            match setting {
                Setting::Angle | Setting::Hue => v,
                _ => v.clamp(info.min.into(), info.max.into()),
            }
        };
        let taper = self.taper(b);
        let tapered = |by: f32| 1.0 - f64::from(by) * (1.0 - taper);
        let since = self.travel - self.last_dab;
        let mut spacing: f64 = 1.0;
        for copy in 0..value(step, Setting::Count).round() as u64 {
            let index = step + copy;
            let size = value(index, Setting::Size) * tapered(b.taper_size);
            if copy == 0 {
                // From the size without the taper: a tip of no size would never get anywhere.
                spacing = (value(index, Setting::Size) * value(index, Setting::Spacing)).max(0.5);
            }
            // Smaller than a pixel: thinner paint instead.
            let drawn = size.max(1.0);
            let thin = (size / drawn) * (size / drawn);
            let angle = value(index, Setting::Angle) / 360.0;
            let shape = ellipse(drawn / 2.0, value(index, Setting::Roundness), angle);
            let [sx, sy] = strays(random(seed, index, FOR_SCATTER), random(seed, index, FOR_SCATTER + 1));
            let far = value(index, Setting::Scatter) * size;
            let at = [n.x + sx * far, n.y + sy * far];
            let (second_at, second_shape) = match &b.second_tip {
                None => (at, shape),
                Some(s) => {
                    let [x, y] = strays(random(seed, index, FOR_SECOND), random(seed, index, FOR_SECOND + 1));
                    let far = f64::from(s.scatter) * size;
                    let radius = (drawn * f64::from(s.size) / 2.0).max(0.5);
                    ([at[0] + x * far, at[1] + y * far], ellipse(radius, value(index, Setting::Roundness), angle + f64::from(s.angle)))
                }
            };
            // The rest of the paint, halved each time `load` sizes have gone by.
            let load = value(index, Setting::Load);
            let rest = if b.get(Setting::Load) == 0.0 { 1.0 } else { 0.5f64.powf(self.travel / (load.max(0.01) * drawn)) };
            let smudge = if wet(b) { value(index, Setting::Smudge) } else { 0.0 };
            let own = (1.0 - smudge) * rest * (1.0 - value(index, Setting::Thinning));
            let all = own + smudge;
            let moved = if copy == 0 { since } else { 0.0 };
            let dab = Dab {
                at,
                shape,
                second_at,
                second_shape,
                hardness: value(index, Setting::Hardness),
                flow: value(index, Setting::Flow) * thin * all,
                opacity: value(index, Setting::Opacity) * tapered(b.taper_opacity),
                grain: value(index, Setting::Grain),
                second: value(index, Setting::Second),
                color: self.color(b, [Setting::ColorMix, Setting::Hue, Setting::Saturation, Setting::Brightness].map(|s| value(index, s))),
                own: if all > 0.0 { own / all } else { 1.0 },
                keep: value(index, Setting::Drag).powf(moved / drawn),
                lane: 0,
            };
            self.dabs += self.copies.len();
            if self.dabs > MAX_DABS {
                return Err(TooLong);
            }
            out.extend(self.copies.iter().enumerate().map(|(lane, m)| self.placed(&dab, lane as u32, m)));
        }
        self.last_dab = self.travel;
        self.steps += 1;
        Ok(spacing)
    }

    /// 0 at the tip of a taper, 1 where none is.
    fn taper(&self, b: &Brush) -> f64 {
        let share = |far: f64, over: f32| if over > 0.0 { (far / f64::from(over)).clamp(0.0, 1.0) } else { 1.0 };
        share(self.travel, b.taper_in).min(self.length.map_or(1.0, |l| share(l - self.travel, b.taper_out)))
    }

    fn color(&self, b: &Brush, [mix, hue, saturation, brightness]: [f64; 4]) -> [f32; 3] {
        let c: [f64; 3] = std::array::from_fn(|i| f64::from(b.color[i]) + f64::from(b.second_color[i] - b.color[i]) * mix);
        let c = if [hue, saturation, brightness] == [0.0; 3] { c } else { shifted(c, hue / 360.0, saturation, brightness) };
        c.map(|v| v as f32)
    }

    /// One of symmetry's copies of a dab.
    fn placed(&self, dab: &Dab, lane: u32, m: &[f64; 4]) -> Dab {
        let [cx, cy] = self.setup.symmetry.center.map(f64::from);
        let turn = |[x, y]: [f64; 2]| {
            if *m == ONE {
                return [x, y];
            }
            [cx + m[0] * (x - cx) + m[1] * (y - cy), cy + m[2] * (x - cx) + m[3] * (y - cy)]
        };
        Dab {
            at: turn(dab.at),
            shape: product(m, &dab.shape),
            second_at: turn(dab.second_at),
            second_shape: product(m, &dab.second_shape),
            lane,
            ..dab.clone()
        }
    }
}

/// Whether dabs mix with the layer as they land, instead of making a stroke that then goes on top.
pub fn wet(b: &Brush) -> bool {
    matches!(b.mode, Mode::Paint | Mode::Inside) && b.get(Setting::Smudge) > 0.0
}

const ONE: [f64; 4] = [1.0, 0.0, 0.0, 1.0];

fn product(a: &[f64; 4], b: &[f64; 4]) -> [f64; 4] {
    [a[0] * b[0] + a[1] * b[2], a[0] * b[1] + a[1] * b[3], a[2] * b[0] + a[3] * b[2], a[2] * b[1] + a[3] * b[3]]
}

fn ellipse(radius: f64, roundness: f64, turns: f64) -> [f64; 4] {
    // Never thinner than a pixel, which would leave gaps.
    let (sin, cos) = if turns == 0.0 { (0.0, 1.0) } else { (turns * TAU).sin_cos() };
    let across = (radius * roundness).max(0.5);
    [cos * radius, -sin * across, sin * radius, cos * across]
}

/// Evenly over a circle of radius 1.
fn strays(a: f64, b: f64) -> [f64; 2] {
    let (sin, cos) = (b * TAU).sin_cos();
    [a.sqrt() * cos, a.sqrt() * sin]
}

fn copies(s: &Symmetry) -> Vec<[f64; 4]> {
    let mut all = vec![];
    for i in 0..s.sectors {
        let (sin, cos) = (f64::from(i) / f64::from(s.sectors) * TAU).sin_cos();
        let turned = if i == 0 { ONE } else { [cos, -sin, sin, cos] };
        all.push(turned);
        if s.mirrored {
            // A mirror at angle t: [cos 2t, sin 2t; sin 2t, -cos 2t].
            let (sin, cos) = (2.0 * f64::from(s.angle) * TAU).sin_cos();
            all.push(product(&turned, &[cos, sin, sin, -cos]));
        }
    }
    all
}

/// Moves a colour by turns of hue, and by saturation and brightness as HSV has them.
fn shifted(c: [f64; 3], hue: f64, saturation: f64, brightness: f64) -> [f64; 3] {
    let c = c.map(|v| v.max(0.0));
    let high = c.into_iter().fold(0.0, f64::max);
    let range = high - c.into_iter().fold(f64::INFINITY, f64::min);
    let h = if range == 0.0 {
        0.0
    } else if high == c[0] {
        (c[1] - c[2]) / range
    } else if high == c[1] {
        2.0 + (c[2] - c[0]) / range
    } else {
        4.0 + (c[0] - c[1]) / range
    };
    let s = if high == 0.0 { 0.0 } else { range / high };
    let (h, s) = ((h / 6.0 + hue).rem_euclid(1.0) * 6.0, (s + saturation).clamp(0.0, 1.0));
    let v = (high + brightness).clamp(0.0, high.max(1.0));
    // Each channel is flat, then rises or falls over a sixth of the way around.
    [5.0, 3.0, 1.0].map(|n: f64| {
        let k = (n + h) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use brush_model::{Curve, SecondTip};

    fn setup(brush: Brush) -> Setup {
        Setup { brush, ..Setup::default() }
    }

    fn dabs(setup: &Setup, points: &[Point]) -> Vec<Dab> {
        let (mut placer, mut out) = (Placer::new(setup, None), vec![]);
        points.iter().for_each(|p| placer.push(p, &mut out).unwrap());
        placer.finish(&mut out).unwrap();
        out
    }

    fn line(length: f32, steps: u32) -> Vec<Point> {
        (0..=steps).map(|i| Point::new(100.0 + length * i as f32 / steps as f32, 50.0, i as f32 * 8.0)).collect()
    }

    fn size(d: &Dab) -> f64 {
        2.0 * d.shape[0].hypot(d.shape[2])
    }

    #[test]
    fn dabs_are_evenly_spaced_however_the_points_lie() {
        let s = setup(Brush::default().with(Setting::Size, 40.0).with(Setting::Spacing, 0.25));
        for steps in [1, 7, 100] {
            let all = dabs(&s, &line(200.0, steps));
            assert_eq!(all.len(), 20, "{steps} steps");
            for (i, d) in all.iter().enumerate() {
                assert!(
                    (d.at[0] - 100.0 - 10.0 * i as f64).abs() < 1e-3 && (d.at[1] - 50.0).abs() < 1e-9,
                    "{steps} steps, dab {i} at {:?}",
                    d.at
                );
            }
        }
    }

    #[test]
    fn a_click_is_one_dab_and_nothing_is_none() {
        let s = setup(Brush::default());
        assert_eq!(dabs(&s, &[Point::new(3.0, 4.0, 9.0)]).len(), 1);
        assert_eq!(dabs(&s, &[Point::new(3.0, 4.0, 9.0); 3]).len(), 1);
        assert_eq!(dabs(&s, &[]).len(), 0);
    }

    #[test]
    fn inputs_drive_settings() {
        let flat = |y: f32| Curve(vec![[0.0, y]]);
        let mut points = line(100.0, 10);
        for (i, p) in points.iter_mut().enumerate() {
            (p.pressure, p.tilt, p.rotation, p.tilt_direction) = (i as f32 / 10.0, 0.5, 0.25, 0.125);
        }
        let with = |setting, input, span, curve| dabs(&setup(Brush::default().driven(setting, input, span, curve)), &points);
        let all = with(Setting::Size, Input::Pressure, 1.0, Curve::rising());
        assert!(size(&all[0]) < 2.0 && size(&all[all.len() - 1]) > 17.0);
        assert!((size(&with(Setting::Size, Input::Tilt, 1.0, Curve::rising())[2]) - 10.0).abs() < 1e-9);
        // A quarter turn: what pointed right points down.
        let turned = |input| with(Setting::Angle, input, 1.0, Curve::rising())[3].shape;
        assert!(turned(Input::Rotation)[2] > 9.99 && turned(Input::Direction)[2].abs() < 1e-9);
        assert!((turned(Input::TiltDirection)[2] - 10.0 * 0.5f64.sqrt()).abs() < 1e-6);
        // 10 px each 8 ms are 1250 a second.
        let fast = with(Setting::Flow, Input::Speed, 2500.0, Curve::rising());
        assert!((fast[fast.len() - 1].flow - 0.5).abs() < 0.05, "{}", fast[fast.len() - 1].flow);
        let far = with(Setting::Flow, Input::Distance, 50.0, Curve::rising());
        assert!((far[10].flow - 0.4).abs() < 1e-6 && far[40].flow == 1.0, "{} {}", far[10].flow, far[40].flow);
        let late = with(Setting::Flow, Input::Time, 80.0, Curve::rising());
        assert!((late[25].flow - 0.5).abs() < 0.02, "{}", late[25].flow);
        let any = with(Setting::Flow, Input::Random, 1.0, Curve::rising());
        assert!(any.windows(2).all(|d| d[0].flow != d[1].flow));
        let one = with(Setting::Flow, Input::StrokeRandom, 1.0, Curve::rising());
        assert!(one.iter().all(|d| d.flow == one[0].flow) && one[0].flow < 1.0);
        assert_eq!(with(Setting::Hardness, Input::Tilt, 1.0, flat(0.5))[0].hardness, f64::from(0.8f32) * 0.5);
        assert_eq!(with(Setting::Size, Input::Tilt, 1.0, flat(-1.0))[0].flow, f64::from(0.1f32).powi(2), "never below the range");
    }

    #[test]
    fn dabs_scatter_and_come_in_numbers() {
        let brush = Brush::default().with(Setting::Scatter, 2.0).with(Setting::Count, 3.0);
        let all = dabs(&setup(brush.clone()), &line(400.0, 40));
        assert_eq!(all.len(), 3 * 200);
        let far: Vec<f64> = all.iter().enumerate().map(|(i, d)| (d.at[0] - 100.0 - (i / 3) as f64 * 2.0).hypot(d.at[1] - 50.0)).collect();
        assert!(far.iter().all(|f| *f < 40.01) && far.iter().any(|f| *f > 35.0));
        let mean = all.iter().map(|d| d.at[1]).sum::<f64>() / 600.0;
        assert!((mean - 50.0).abs() < 3.0, "to every side: {mean}");
        assert_eq!(all, dabs(&setup(brush.clone()), &line(400.0, 40)));
        assert_ne!(all, dabs(&Setup { seed: 1, ..setup(brush) }, &line(400.0, 40)));
    }

    #[test]
    fn colours_shift_and_mix() {
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-9);
        assert!(near(shifted([1.0, 0.0, 0.0], 1.0 / 3.0, 0.0, 0.0), [0.0, 1.0, 0.0]));
        assert!(near(shifted([0.0, 0.0, 0.5], -1.0 / 3.0, 0.0, 0.5), [0.0, 1.0, 0.0]));
        assert!(near(shifted([0.8, 0.4, 0.4], 0.0, -0.5, 0.0), [0.8; 3]));
        assert!(near(shifted([0.2, 0.7, 0.45], 0.0, 0.0, 0.0), [0.2, 0.7, 0.45]));
        let mut brush = Brush::default().with(Setting::ColorMix, 0.25);
        (brush.color, brush.second_color) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert_eq!(dabs(&setup(brush), &line(0.0, 0))[0].color, [0.75, 0.0, 0.25]);
    }

    #[test]
    fn smoothing_steadies_and_still_ends_at_the_pen() {
        let shaky: Vec<Point> = (0..100).map(|i| Point::new(i as f32 * 5.0, if i % 2 == 0 { 0.0 } else { 8.0 }, i as f32 * 8.0)).collect();
        let wobble = |s: &Setup| {
            let all = dabs(s, &shaky);
            all.windows(2).map(|d| (d[1].at[1] - d[0].at[1]).abs()).sum::<f64>()
        };
        let plain = wobble(&setup(Brush::default()));
        let averaged = setup(Brush { smoothing: 0.3, ..Brush::default() });
        let strung = setup(Brush { string: 20.0, ..Brush::default() });
        for s in [&averaged, &strung] {
            assert!(wobble(s) < plain / 3.0, "{} against {plain}", wobble(s));
            let all = dabs(s, &shaky);
            let end = all[all.len() - 1].at;
            assert!((end[0] - 495.0).hypot(end[1] - 8.0) < 2.1, "ends at {end:?}");
        }
        // Less than the string's length does not move the brush until the end.
        let (mut placer, mut out) = (Placer::new(&strung, None), vec![]);
        line(19.0, 5).iter().for_each(|p| placer.push(p, &mut out).unwrap());
        assert!(out.is_empty());
    }

    #[test]
    fn strokes_taper() {
        let brush = Brush { taper_in: 50.0, taper_out: 100.0, taper_opacity: 0.5, ..Brush::default() };
        let (s, points) = (setup(brush), line(300.0, 30));
        let length = Placer::measure(&s, &points);
        assert!((length - 300.0).abs() < 1e-6);
        let (mut placer, mut out) = (Placer::new(&s, Some(length)), vec![]);
        points.iter().for_each(|p| placer.push(p, &mut out).unwrap());
        placer.finish(&mut out).unwrap();
        let at = |x: f64| out.iter().min_by_key(|d| ((d.at[0] - 100.0 - x).abs() * 1e6) as u64).unwrap();
        assert!((size(at(24.0)) - 9.6).abs() < 0.1 && (size(at(150.0)) - 20.0).abs() < 1e-9 && (size(at(250.0)) - 10.0).abs() < 0.1);
        assert!((at(250.0).opacity - 0.75).abs() < 0.01 && at(0.0).flow == 0.0);
    }

    #[test]
    fn symmetry_repeats_and_mirrors() {
        let brush = Brush {
            second_tip: Some(SecondTip { image: None, size: 0.5, angle: 0.0, scatter: 1.0, join: brush_model::Join::Darken }),
            ..Brush::default()
        };
        let symmetry = Symmetry { center: [50.0, 50.0], angle: 0.25, sectors: 1, mirrored: true };
        let all = dabs(&Setup { symmetry, ..setup(brush.with(Setting::Angle, 30.0)) }, &[Point::new(80.0, 40.0, 0.0)]);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert_eq!(all.len(), 2);
        assert!(near(all[1].at[0], 20.0) && near(all[1].at[1], 40.0));
        assert!(near(all[1].second_at[0], 100.0 - all[0].second_at[0]) && near(all[1].second_at[1], all[0].second_at[1]));
        assert!(near(all[1].shape[0], -all[0].shape[0]) && near(all[1].shape[2], all[0].shape[2]), "the tip is mirrored too");
        let symmetry = Symmetry { sectors: 4, mirrored: false, ..symmetry };
        let all = dabs(&Setup { symmetry, ..Setup::default() }, &[Point::new(80.0, 50.0, 0.0)]);
        let at: Vec<[f64; 2]> = all.iter().map(|d| d.at.map(|v| (v * 1e6).round() / 1e6)).collect();
        assert_eq!(at, [[80.0, 50.0], [50.0, 80.0], [20.0, 50.0], [50.0, 20.0]]);
        assert_eq!(all.iter().map(|d| d.lane).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }

    #[test]
    fn wet_brushes_run_dry_and_forget() {
        let brush =
            Brush::default().with(Setting::Smudge, 0.5).with(Setting::Drag, 0.25).with(Setting::Load, 5.0).with(Setting::Spacing, 0.5);
        let all = dabs(&setup(brush.clone()), &line(300.0, 30));
        assert_eq!((all[0].keep, all[0].own), (1.0, 0.5));
        assert!((all[4].keep - 0.5).abs() < 1e-9, "half a size: the root of a quarter");
        // After 100 px half of the paint is gone, and all that was picked up is there.
        assert!((all[10].flow - 0.75).abs() < 1e-9 && (all[10].own - 0.25 / 0.75).abs() < 1e-9);
        let dry = dabs(&setup(brush.with(Setting::Smudge, 0.0).with(Setting::Thinning, 0.5)), &line(300.0, 30));
        assert!((dry[10].flow - 0.25).abs() < 1e-9);
    }

    #[test]
    fn endless_strokes_are_refused() {
        let s = setup(Brush::default().with(Setting::Size, 0.1));
        let (mut placer, mut out) = (Placer::new(&s, None), vec![]);
        placer.push(&Point::new(-8e6, 0.0, 0.0), &mut out).unwrap();
        assert_eq!(placer.push(&Point::new(8e6, 0.0, 1.0), &mut out), Err(TooLong));
    }
}
