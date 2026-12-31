// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whole strokes on the CPU: what a brush does, seen from outside.

use crate::{Device, Error, Image, Stroke, Target};
use brush_model::{Brush, Curve, Grain, Input, Join, Mode, Point, SecondTip, Setting, Setup, Symmetry};
use raster_engine::{Depth, TILE};
use std::collections::BTreeMap;

pub const SIZE: (u32, u32) = (600, 400);
const CPU: Device = Device::Cpu { threads: 3 };

/// A layer or a mask: its tiles.
#[derive(Clone, PartialEq)]
pub struct Sheet {
    pub target: Target,
    pub tiles: BTreeMap<(i32, i32), Vec<u8>>,
}

impl Sheet {
    pub fn empty(depth: Depth) -> Sheet {
        Sheet { target: Target { size: SIZE, offset: [0, 0], depth, outside: None }, tiles: BTreeMap::new() }
    }

    fn channels(&self) -> usize {
        if self.target.outside.is_some() { 1 } else { 4 }
    }

    /// Every pixel of the canvas from `f`, straight.
    pub fn filled(mut self, f: impl Fn(i32, i32) -> [f32; 4]) -> Sheet {
        let ([ox, oy], n) = (self.target.offset, self.channels());
        let edge = TILE as i32;
        for ty in (-oy).div_euclid(edge)..=(SIZE.1 as i32 - 1 - oy).div_euclid(edge) {
            for tx in (-ox).div_euclid(edge)..=(SIZE.0 as i32 - 1 - ox).div_euclid(edge) {
                let at = |i: i32| f(tx * edge + i % edge + ox, ty * edge + i / edge + oy);
                let values = (0..edge * edge).flat_map(|i| at(i).into_iter().take(n));
                let bytes = values.flat_map(|v| match self.target.depth {
                    Depth::U8 => vec![(v * 255.0).round() as u8],
                    Depth::U16 => ((v * 65535.0).round() as u16).to_ne_bytes().to_vec(),
                    Depth::F32 => v.to_ne_bytes().to_vec(),
                });
                self.tiles.insert((tx, ty), bytes.collect());
            }
        }
        self
    }

    /// The straight pixel at a place on the canvas. A mask's value comes first.
    pub fn at(&self, x: i32, y: i32) -> [f32; 4] {
        let edge = TILE as i32;
        let (x, y) = (x - self.target.offset[0], y - self.target.offset[1]);
        let n = self.channels();
        let Some(tile) = self.tiles.get(&(x.div_euclid(edge), y.div_euclid(edge))) else { return [self.target.outside.unwrap_or(0.0); 4] };
        let i = (y.rem_euclid(edge) * edge + x.rem_euclid(edge)) as usize * n;
        std::array::from_fn(|c| {
            let i = i + c.min(n - 1);
            match self.target.depth {
                Depth::U8 => f32::from(tile[i]) / 255.0,
                Depth::U16 => f32::from(u16::from_ne_bytes([tile[2 * i], tile[2 * i + 1]])) / 65535.0,
                Depth::F32 => f32::from_ne_bytes(std::array::from_fn(|b| tile[4 * i + b])),
            }
        })
    }

    fn open(&self, device: &Device, setup: &Setup, images: [Option<Image>; 3]) -> Result<Stroke, Error> {
        Stroke::new(device, self.target, setup, images)
    }

    /// Paints a stroke whose points come `many` at a time.
    pub fn paint(
        &mut self,
        device: &Device,
        setup: &Setup,
        images: [Option<Image>; 3],
        points: &[Point],
        many: usize,
    ) -> Result<Stroke, Error> {
        let mut stroke = self.open(device, setup, images)?;
        for some in points.chunks(many) {
            let done = stroke.add(some, |at| self.tiles.get(&at).map(|t| &t[..]))?;
            self.tiles.extend(done);
        }
        let done = stroke.finish(|at| self.tiles.get(&at).map(|t| &t[..]))?;
        self.tiles.extend(done);
        Ok(stroke)
    }

    fn with(mut self, brush: Brush, points: &[Point]) -> Sheet {
        self.paint(&CPU, &Setup { brush, ..Setup::default() }, [None, None, None], points, 5).unwrap();
        self
    }

    /// How much of a channel there is.
    pub fn sum(&self, channel: usize) -> f64 {
        (0..SIZE.1 as i32).flat_map(|y| (0..SIZE.0 as i32).map(move |x| (x, y))).map(|(x, y)| f64::from(self.at(x, y)[channel])).sum()
    }
}

pub fn line(from: [f32; 2], to: [f32; 2], steps: u32) -> Vec<Point> {
    let at = |i: u32, k: usize| from[k] + (to[k] - from[k]) * i as f32 / steps.max(1) as f32;
    (0..=steps).map(|i| Point::new(at(i, 0), at(i, 1), i as f32 * 8.0)).collect()
}

const ACROSS: fn() -> Vec<Point> = || line([100.0, 200.0], [500.0, 200.0], 20);

fn hard(size: f32) -> Brush {
    Brush { color: [1.0, 0.5, 0.0], ..Brush::default().with(Setting::Size, size).with(Setting::Hardness, 1.0) }
}

fn near(a: [f32; 4], b: [f32; 4], most: f32) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= most)
}

/// Every setting in use, with pictures that show if any of them is read wrongly.
pub fn everything() -> Vec<(&'static str, Setup, [Option<Image>; 3])> {
    let bar =
        || Some(Image::new(64, 40, (0..64 * 40).map(|i| if (i / 64) / 10 % 2 == 0 { 255 } else { (i % 64 * 3) as u8 }).collect()).unwrap());
    let paper = || Some(Image::new(37, 53, (0..37 * 53u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect()).unwrap());
    let base = || {
        let mut b = hard(60.0).with(Setting::Flow, 0.4).with(Setting::Opacity, 0.7).with(Setting::Hardness, 0.5);
        b.drive(brush_model::Drive {
            setting: Setting::Size,
            input: Input::Pressure,
            span: 1.0,
            curve: Curve(vec![[0.0, 0.3], [1.0, 1.0]]),
        });
        b
    };
    let setup = |brush| Setup { brush, seed: 7, ..Setup::default() };
    let second = |image: Option<String>, join| Some(SecondTip { image, size: 0.7, angle: 0.1, scatter: 0.6, join });
    let grain = |join, moves| Some(Grain { image: "paper".into(), scale: 1.7, join, moves });
    let wet = |smudge| base().with(Setting::Smudge, smudge).with(Setting::Drag, 0.6).with(Setting::Opacity, 1.0);
    let none = || [None, None, None];
    let mut all = vec![
        ("round", setup(base()), none()),
        ("erase", setup(Brush { mode: Mode::Erase, ..base() }), none()),
        ("behind", setup(Brush { mode: Mode::Behind, ..base() }), none()),
        ("inside", setup(Brush { mode: Mode::Inside, ..base() }), none()),
        ("pigment inside", setup(Brush { pigment: true, mode: Mode::Inside, ..base() }), none()),
        ("wet inside", setup(Brush { mode: Mode::Inside, ..wet(0.5) }), none()),
        ("pigment", setup(Brush { pigment: true, ..base() }), none()),
        ("pigment behind", setup(Brush { pigment: true, mode: Mode::Behind, ..base() }), none()),
        (
            "image",
            setup(Brush { tip: Some("bar".into()), ..base().with(Setting::Angle, 25.0).with(Setting::Roundness, 0.6) }),
            [bar(), None, None],
        ),
        ("smudge", setup(wet(1.0)), none()),
        ("wet mix", setup(wet(0.5).with(Setting::Load, 4.0).with(Setting::Thinning, 0.3)), none()),
        ("wet pigment", setup(Brush { pigment: true, ..wet(0.6) }), none()),
        ("tapered", setup(Brush { taper_in: 80.0, taper_out: 90.0, taper_opacity: 0.5, smoothing: 0.2, ..base() }), none()),
        ("tapered in the wet", setup(Brush { taper_out: 90.0, string: 5.0, ..wet(0.7) }), none()),
    ];
    for join in Join::ALL {
        all.push(("second tip", setup(Brush { second_tip: second(None, join), ..base().with(Setting::Second, 0.8) }), none()));
    }
    all.push(("second image", setup(Brush { second_tip: second(Some("bar".into()), Join::Lighten), ..base() }), [None, bar(), None]));
    for (join, moves) in [(Join::Multiply, false), (Join::Subtract, true), (Join::Darken, false)] {
        all.push(("grain", setup(Brush { grain: grain(join, moves), ..base().with(Setting::Grain, 0.9) }), [None, None, paper()]));
    }
    let mut jitter = base().with(Setting::Scatter, 1.5).with(Setting::Count, 3.0).with(Setting::Size, 25.0).with(Setting::ColorMix, 1.0);
    for (setting, down) in
        [(Setting::Angle, -1.0), (Setting::Hue, -0.3), (Setting::Saturation, -0.2), (Setting::Brightness, -0.2), (Setting::ColorMix, 0.0)]
    {
        jitter = jitter.driven(setting, Input::Random, 1.0, Curve(vec![[0.0, down], [1.0, -down]]));
    }
    all.push(("jitter", setup(jitter.with(Setting::Roundness, 0.3)), none()));
    let symmetry = Symmetry { center: [300.0, 190.0], angle: 0.1, sectors: 3, mirrored: true };
    all.push(("symmetry", Setup { symmetry, ..setup(base()) }, none()));
    all.push(("symmetry in the wet", Setup { symmetry, ..setup(wet(0.8)) }, none()));
    all
}

/// Crosses tiles, itself and the canvas's edge, with pressure that comes and goes.
pub fn scribble() -> Vec<Point> {
    (0..60)
        .map(|i| {
            let t = i as f32 / 59.0;
            let (x, y) = (60.0 + 560.0 * t, 200.0 + 170.0 * (t * 9.0).sin());
            Point { pressure: (t * 3.0).sin().abs(), tilt: t, ..Point::new(x, y, i as f32 * 8.0) }
        })
        .collect()
}

/// Something in every tile: colours, and alpha from nothing to all.
pub fn scenery(x: i32, y: i32) -> [f32; 4] {
    let wave = |a: i32, b: i32| (((x * a + y * b).rem_euclid(256)) as f32 / 255.0 * 2.0 - 1.0).abs();
    [wave(1, 0), wave(0, 2), wave(3, 1), (wave(1, 1) * 1.4 - 0.2).clamp(0.0, 1.0)]
}

#[test]
fn a_hard_stroke_is_as_wide_as_its_brush() {
    let s = Sheet::empty(Depth::U8).with(hard(40.0), &ACROSS());
    let [r, g, b, a] = s.at(300, 200);
    assert_eq!([r, b, a], [1.0, 0.0, 1.0]);
    assert!((g - 0.5).abs() < 0.003);
    assert_eq!([s.at(300, 181)[3], s.at(300, 218)[3]], [1.0; 2]);
    assert_eq!([s.at(300, 178)[3], s.at(300, 221)[3], s.at(78, 200)[3], s.at(520, 200)[3]], [0.0; 4]);
    let area = (400.0 * 40.0) + std::f64::consts::PI * 400.0;
    assert!((s.sum(3) / area - 1.0).abs() < 0.02, "{} of {area}", s.sum(3));
}

#[test]
fn a_soft_dab_fades_from_its_hardness() {
    let s = Sheet::empty(Depth::F32).with(hard(100.0).with(Setting::Hardness, 0.4), &[Point::new(300.5, 200.5, 0.0)]);
    let along: Vec<f32> = (0..=50).map(|d| s.at(300 + d, 200)[3]).collect();
    assert!(along[..20].iter().all(|a| *a > 0.999), "{along:?}");
    assert!((along[35] - 0.5).abs() < 0.03, "halfway between 20 and 50: {}", along[35]);
    assert!(along.windows(2).all(|a| a[0] >= a[1]) && along[50] < 0.01);
    assert!((s.at(300, 235)[3] - along[35]).abs() < 1e-5, "round");
}

#[test]
fn opacity_is_a_ceiling_and_flow_builds_up_to_it() {
    let over = |flow, opacity| {
        let there_and_back = [line([100.0, 200.0], [500.0, 200.0], 10), line([500.0, 200.0], [100.0, 200.0], 10)].concat();
        let b = hard(40.0).with(Setting::Flow, flow).with(Setting::Opacity, opacity);
        (
            Sheet::empty(Depth::F32).with(b.clone(), &ACROSS()).at(300, 200)[3],
            Sheet::empty(Depth::F32).with(b, &there_and_back).at(300, 200)[3],
        )
    };
    let (once, twice) = over(1.0, 0.5);
    assert!((once - 0.5).abs() < 1e-5 && (twice - 0.5).abs() < 1e-5);
    let (once, twice) = over(0.05, 0.5);
    assert!(once > 0.1 && once < 0.3 && twice > once * 1.2 && twice < 0.5, "{once} {twice}");
}

#[test]
fn modes_paint_behind_and_erase() {
    // The left half is there, half see-through.
    let layer = || Sheet::empty(Depth::F32).filled(|x, _| if x < 300 { [0.0, 0.0, 1.0, 0.5] } else { [0.0; 4] });
    let painted = layer().with(hard(40.0), &ACROSS());
    assert_eq!(painted.at(200, 200), [1.0, 0.5, 0.0, 1.0]);
    let behind = layer().with(Brush { mode: Mode::Behind, ..hard(40.0) }, &ACROSS());
    assert_eq!([behind.at(200, 200), behind.at(400, 200)], [[0.5, 0.25, 0.5, 1.0], [1.0, 0.5, 0.0, 1.0]]);
    let erased = layer().with(Brush { mode: Mode::Erase, ..hard(40.0).with(Setting::Opacity, 0.5) }, &ACROSS());
    assert!(near(erased.at(200, 200), [0.0, 0.0, 1.0, 0.25], 1e-5), "{:?}", erased.at(200, 200));
    assert_eq!(erased.at(200, 100), [0.0, 0.0, 1.0, 0.5]);
}

#[test]
fn painting_inside_keeps_the_transparency() {
    let layer = || Sheet::empty(Depth::F32).filled(|x, _| if x < 300 { [0.0, 0.0, 1.0, 0.5] } else { [0.0; 4] });
    let inside = |b: Brush| layer().with(Brush { mode: Mode::Inside, ..b }, &ACROSS());
    let s = inside(hard(40.0));
    assert!(near(s.at(200, 200), [1.0, 0.5, 0.0, 0.5], 1e-5), "{:?}", s.at(200, 200));
    assert_eq!([s.at(400, 200), s.at(200, 100)], [[0.0; 4], [0.0, 0.0, 1.0, 0.5]]);
    // As on an opaque layer.
    let s = inside(hard(40.0).with(Setting::Opacity, 0.5));
    assert!(near(s.at(200, 200), [0.5, 0.25, 0.5, 0.5], 1e-5), "{:?}", s.at(200, 200));
    for b in [hard(40.0).with(Setting::Smudge, 0.5), Brush { pigment: true, ..hard(40.0).with(Setting::Opacity, 0.6) }] {
        let s = inside(b);
        let [r, .., a] = s.at(200, 200);
        assert!(r > 0.1 && a == 0.5 && s.at(400, 200) == [0.0; 4], "{:?}", s.at(200, 200));
    }
    let setup = Setup { brush: Brush { mode: Mode::Inside, ..Brush::default() }, ..Setup::default() };
    let mask = Sheet { target: Target { size: SIZE, offset: [0, 0], depth: Depth::U8, outside: Some(1.0) }, tiles: BTreeMap::new() };
    assert!(matches!(mask.open(&CPU, &setup, [None, None, None]), Err(Error::Invalid(_))));
}

#[test]
fn masks_take_a_brightness() {
    let mask = |depth| Sheet { target: Target { size: SIZE, offset: [30, -20], depth, outside: Some(0.6) }, tiles: BTreeMap::new() };
    for depth in [Depth::U8, Depth::U16, Depth::F32] {
        let s = mask(depth).with(Brush { color: [1.0; 3], ..hard(40.0).with(Setting::Opacity, 0.5) }, &ACROSS());
        assert!((s.at(300, 200)[0] - 0.8).abs() < 0.003 && (s.at(300, 100)[0] - 0.6).abs() < 0.003, "{:?}", s.at(300, 200));
        let s = mask(depth).with(Brush { mode: Mode::Erase, ..hard(40.0) }, &ACROSS());
        assert_eq!(s.at(300, 200)[0], 0.0);
        let s = mask(depth).with(hard(40.0).with(Setting::Smudge, 0.5), &ACROSS());
        let grey = 0.3 + 0.59 * 0.5;
        assert!((s.at(480, 200)[0] - grey).abs() < 0.01, "{:?}", s.at(480, 200));
    }
    let setup = Setup { brush: Brush { mode: Mode::Behind, ..Brush::default() }, ..Setup::default() };
    assert!(matches!(mask(Depth::U8).open(&CPU, &setup, [None, None, None]), Err(Error::Invalid(_))));
}

#[test]
fn a_finger_drags_colour_along() {
    let layer = || Sheet::empty(Depth::F32).filled(|x, _| if x < 250 { [1.0, 0.0, 0.0, 1.0] } else { [0.0, 0.0, 1.0, 1.0] });
    let far = |drag| {
        let s = layer().with(hard(40.0).with(Setting::Smudge, 1.0).with(Setting::Drag, drag).with(Setting::Flow, 0.5), &ACROSS());
        assert!(near(s.at(110, 200), [1.0, 0.0, 0.0, 1.0], 1e-3), "none of the brush's own paint");
        s.at(400, 200)[0]
    };
    let (short, long) = (far(0.1), far(0.9));
    assert!(short > 0.02 && long > 2.0 * short && long < 0.99, "{short} {long}");
    // Out of nothing it drags nothing: paint gets thinner where the brush comes in.
    let edge = Sheet::empty(Depth::F32).filled(|x, _| if x < 300 { [0.0; 4] } else { [0.0, 1.0, 0.0, 1.0] });
    let s = edge.with(hard(40.0).with(Setting::Smudge, 1.0).with(Setting::Drag, 0.8), &ACROSS());
    let [_, g, _, a] = s.at(306, 200);
    assert!(a < 0.7 && a > 0.0 && (g - 1.0).abs() < 1e-4, "green {g}, alpha {a}");
}

#[test]
fn paint_runs_out() {
    let s = Sheet::empty(Depth::F32).with(hard(20.0).with(Setting::Load, 3.0).with(Setting::Flow, 0.2), &ACROSS());
    let along = [110, 200, 300, 400].map(|x| s.at(x, 200)[3]);
    assert!(along.windows(2).all(|a| a[1] < a[0] * 0.6), "{along:?}");
}

#[test]
fn blue_over_yellow_makes_green_with_pigment() {
    let yellow = || Sheet::empty(Depth::U8).filled(|_, _| [0.98, 0.85, 0.1, 1.0]);
    let blue = |pigment, smudge| {
        let b = Brush { color: [0.05, 0.25, 0.75], pigment, ..hard(40.0).with(Setting::Smudge, smudge) };
        let b = if smudge > 0.0 { b } else { b.with(Setting::Opacity, 0.5) };
        yellow().with(b, &ACROSS()).at(200, 200)
    };
    for smudge in [0.0, 0.75] {
        let [r, g, b, _] = blue(true, smudge);
        assert!(g > 1.15 * r && g > 1.15 * b, "smudge {smudge}: {r} {g} {b}");
        let [r, g, b, _] = blue(false, smudge);
        assert!(g < 1.15 * r || g < 1.15 * b, "like light, smudge {smudge}: {r} {g} {b}");
    }
}

#[test]
fn image_tips_turn_and_grain_stays_or_moves() {
    // White on its left half.
    let half = || Some(Image::new(32, 32, (0..32 * 32).map(|i| if i % 32 < 16 { 255 } else { 0 }).collect()).unwrap());
    let tip = |angle| {
        let brush = Brush { tip: Some("half".into()), ..hard(80.0).with(Setting::Angle, angle) };
        let mut s = Sheet::empty(Depth::F32);
        s.paint(&CPU, &Setup { brush, ..Setup::default() }, [half(), None, None], &[Point::new(300.0, 200.0, 0.0)], 1).unwrap();
        [s.at(280, 200), s.at(320, 200), s.at(300, 180), s.at(300, 220)].map(|p| p[3] > 0.9)
    };
    assert_eq!(tip(0.0)[..2], [true, false]);
    assert_eq!(tip(90.0)[2..], [true, false], "clockwise: left goes up");

    let grain = |moves, x| {
        let grain = Some(Grain { image: "half".into(), scale: 1.0, join: Join::Multiply, moves });
        let mut s = Sheet::empty(Depth::F32);
        s.paint(
            &CPU,
            &Setup { brush: Brush { grain, ..hard(60.0) }, ..Setup::default() },
            [None, None, half()],
            &[Point::new(x, 200.0, 0.0)],
            1,
        )
        .unwrap();
        (290..=310).map(|x| s.at(x, 200)[3] > 0.5).collect::<Vec<_>>()
    };
    assert_eq!(grain(false, 300.0), grain(false, 305.0));
    assert_eq!(grain(true, 300.0)[..16], grain(true, 305.0)[5..]);
    // 288 is 9 times 32.
    assert_eq!(grain(false, 300.0), (290..=310).map(|x| (x - 288) % 32 < 16).collect::<Vec<_>>());
}

#[test]
fn second_tips_cut_and_add() {
    let with = |join, size| {
        let second_tip = Some(SecondTip { image: None, size, angle: 0.0, scatter: 0.0, join });
        Sheet::empty(Depth::F32).with(Brush { second_tip, ..hard(80.0) }, &[Point::new(300.0, 200.0, 0.0)]).sum(3)
    };
    let area = |d: f64| std::f64::consts::PI * d * d / 4.0;
    for join in [Join::Multiply, Join::Subtract, Join::Darken] {
        assert!((with(join, 0.5) / area(40.0) - 1.0).abs() < 0.02, "{join:?}");
    }
    assert!((with(Join::Lighten, 2.0) / area(160.0) - 1.0).abs() < 0.02);
}

/// The same pixels however the points came, however many threads there are, and a second time.
#[test]
fn a_stroke_replays_bit_for_bit() {
    for (name, setup, images) in everything() {
        let layer = Sheet::empty(Depth::U8).filled(scenery);
        let paint = |threads, many| {
            let mut s = layer.clone();
            s.paint(&Device::Cpu { threads }, &setup, images.clone(), &scribble(), many).unwrap();
            s
        };
        let whole = paint(1, usize::MAX);
        assert!(whole != layer, "{name} does something");
        assert!(whole == paint(4, 1), "{name}: point by point");
        assert!(whole == paint(4, 7), "{name}: seven at a time");
    }
}

/// Where a layer's tiles lie must not show, but for rounding: seams would be far larger.
#[test]
fn tiles_leave_no_seams() {
    for (name, setup, images) in everything() {
        let paint = |offset| {
            let empty = Sheet::empty(Depth::F32);
            let mut s = Sheet { target: Target { offset, ..empty.target }, ..empty }.filled(scenery);
            s.paint(&CPU, &setup, images.clone(), &scribble(), 9).unwrap();
            s
        };
        let (a, b) = (paint([0, 0]), paint([-77, 131]));
        for y in 0..SIZE.1 as i32 {
            for x in 0..SIZE.0 as i32 {
                let (p, q) = (a.at(x, y), b.at(x, y));
                let near = (0..4).all(|c| if c < 3 { (p[c] * p[3] - q[c] * q[3]).abs() < 2e-3 } else { (p[c] - q[c]).abs() < 2e-3 });
                assert!(near, "{name} at {x}, {y}: {p:?} {q:?}");
            }
        }
    }
}

#[test]
fn what_is_not_touched_keeps_its_bits_and_a_stroke_can_be_taken_back() {
    for depth in [Depth::U8, Depth::U16, Depth::F32] {
        let layer = Sheet::empty(depth).filled(scenery);
        for smudge in [0.0, 1.0] {
            let mut s = layer.clone();
            let setup = Setup { brush: hard(30.0).with(Setting::Smudge, smudge), ..Setup::default() };
            let stroke = s.paint(&CPU, &setup, [None, None, None], &ACROSS(), 4).unwrap();
            assert!(s != layer);
            for (x, y) in [(300, 150), (300, 240), (50, 200), (560, 200)] {
                assert_eq!(s.at(x, y).map(f32::to_bits), layer.at(x, y).map(f32::to_bits));
            }
            for (at, tile) in stroke.before() {
                s.tiles.insert(at, tile.unwrap().into());
            }
            assert!(s == layer);
        }
    }
}

#[test]
fn colours_past_1_are_kept_in_floats() {
    let s = Sheet::empty(Depth::F32).with(Brush { color: [4.0, -1.0, 0.0], ..hard(40.0) }, &ACROSS());
    assert!(near(s.at(300, 200), [4.0, -1.0, 0.0, 1.0], 1e-5));
}

/// On a plane so far off that the canvas has no tiles the port could carry.
#[test]
fn nothing_is_painted_too_far_from_the_origin() {
    let far = |x| {
        Sheet { target: Target { offset: [x, 0], ..Sheet::empty(Depth::U8).target }, tiles: BTreeMap::new() }.with(hard(40.0), &ACROSS())
    };
    assert!(far(-(1 << 23) - 256).tiles.is_empty() && far((1 << 23) + 600).tiles.is_empty());
    assert!(!far(-(1 << 23)).tiles.is_empty());
}

#[test]
fn what_cannot_be_is_refused() {
    let sheet = Sheet::empty(Depth::U8);
    let open = |brush, images| sheet.open(&CPU, &Setup { brush, ..Setup::default() }, images).err();
    let image = || Some(Image::new(1, 1, vec![255]).unwrap());
    assert!(matches!(open(Brush { tip: Some("a".into()), ..Brush::default() }, [None, None, None]), Some(Error::Invalid(_))));
    assert!(matches!(open(Brush::default(), [image(), None, None]), Some(Error::Invalid(_))));
    assert!(matches!(open(Brush { smoothing: 2.0, ..Brush::default() }, [None, None, None]), Some(Error::Invalid(_))));
    let mut stroke = sheet.open(&CPU, &Setup::default(), [None, None, None]).unwrap();
    assert!(matches!(stroke.add(&[Point::new(f32::NAN, 0.0, 0.0)], |_| None), Err(Error::Invalid(_))));
    // Far off the canvas is allowed, and paints nothing.
    let far = Sheet::empty(Depth::U8).with(hard(5000.0), &[Point::new(-8e6, 8e6, 0.0)]);
    assert!(far.tiles.is_empty());
}
