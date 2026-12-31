// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What each setting and choice of a brush does by itself, against numbers worked out by hand, and then
//! every two of them together.
//!
//! All combinations would be more than 2^40 strokes. [`pairs`] makes a few dozen in which every two
//! choices meet at least once: a fault that takes two choices to show has nowhere to hide, one that takes
//! three may.

use crate::path::{Dab, Placer};
use crate::tests::{SIZE, Sheet, line, scenery, scribble};
use crate::{Device, Image, Target};
use brush_model::{Brush, Curve, Drive, Grain, Input, Join, Joined, Mode, Point, SETTINGS, SecondTip, Setting, Setup, Symmetry};
use raster_engine::Depth;
use std::collections::BTreeSet;

type Images = [Option<Image>; 3];

const NONE: Images = [None, None, None];

fn grey(v: u8) -> Option<Image> {
    Some(Image::new(8, 8, vec![v; 64]).unwrap())
}

/// White on its left half.
fn half() -> Option<Image> {
    Some(Image::new(32, 32, (0..32 * 32).map(|i| if i % 32 < 16 { 255 } else { 0 }).collect()).unwrap())
}

fn paint(layer: Sheet, brush: &Brush, images: Images, points: &[Point]) -> Sheet {
    let mut s = layer;
    s.paint(&Device::Cpu { threads: 2 }, &Setup { brush: brush.clone(), ..Setup::default() }, images, points, 5).unwrap();
    s
}

/// One dab in the middle of an empty layer.
fn click(brush: &Brush, images: Images) -> Sheet {
    paint(Sheet::empty(Depth::F32), brush, images, &[Point::new(300.0, 200.0, 0.0)])
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

/// A hard round tip of 40 pixels.
fn round() -> Brush {
    Brush { color: [1.0, 0.0, 0.0], ..Brush::default().with(Setting::Size, 40.0).with(Setting::Hardness, 1.0) }
}

/// A new setting does not compile until it says here what it does.
#[test]
fn every_setting_does_what_it_says() {
    use Setting as S;
    let covers = |s: &Sheet| s.sum(3) as f32;
    let area = std::f32::consts::PI * 400.0;
    let about = |a: f32, b: f32| (a / b - 1.0).abs() < 0.02;
    let middle = |b: &Brush| click(b, NONE).at(300, 200);
    let color = |b: Brush, want: [f32; 3]| {
        let c = middle(&b);
        assert!((0..3).all(|i| near(c[i], want[i])), "{c:?}, not {want:?}");
    };
    let across = line([100.0, 200.0], [500.0, 200.0], 20);
    for info in &SETTINGS {
        let with = |v: f32| round().with(info.setting, v);
        match info.setting {
            S::Size => assert!(about(covers(&click(&with(80.0), NONE)), 4.0 * area)),
            S::Opacity | S::Flow => [0.25, 0.75].into_iter().for_each(|v| assert!(near(middle(&with(v))[3], v), "{}", info.name)),
            S::Hardness => {
                // Halfway between where it starts to fade and its edge, half is left.
                for v in [0.0f32, 0.5] {
                    let at = 300 + (20.0 * (1.0 + v) / 2.0) as i32;
                    let a = click(&with(v), NONE).at(at, 200)[3];
                    assert!((a - 0.5).abs() < 0.05, "hardness {v}: {a}");
                }
            }
            S::Spacing => {
                let s = paint(Sheet::empty(Depth::F32), &with(2.5), NONE, &across);
                assert_eq!([100, 150, 200, 250, 300].map(|x| s.at(x, 200)[3]), [1.0, 0.0, 1.0, 0.0, 1.0], "a dab every 100 pixels");
            }
            S::Roundness => assert!(about(covers(&click(&with(0.5), NONE)), area / 2.0)),
            S::Angle => {
                let s = click(&with(90.0).with(S::Roundness, 0.25), NONE);
                assert_eq!([s.at(300, 215)[3], s.at(315, 200)[3]], [1.0, 0.0], "it stands on end");
            }
            S::Scatter => {
                let s = paint(Sheet::empty(Depth::F32), &with(2.0), NONE, &across);
                let outside = |s: &Sheet| (100..500).filter(|x| s.at(*x, 160)[3] > 0.0 || s.at(*x, 240)[3] > 0.0).count();
                assert!(outside(&s) > 100 && outside(&paint(Sheet::empty(Depth::F32), &round(), NONE, &across)) == 0);
            }
            S::Count => {
                let a = middle(&with(8.0).with(S::Flow, 0.1))[3];
                assert!(near(a, 1.0 - 0.9f32.powi(8)), "eight dabs in one place: {a}");
            }
            S::Grain => {
                let grain = Some(Grain { image: "g".into(), scale: 1.0, join: Join::Multiply, moves: false });
                for v in [0.0, 0.3, 1.0] {
                    let a = click(&Brush { grain: grain.clone(), ..with(v) }, [None, None, grey(0)]).at(300, 200)[3];
                    assert!(near(a, 1.0 - v), "grain {v} deep: {a}");
                }
            }
            S::Second => {
                let second_tip = Some(SecondTip { scatter: 0.0, ..SecondTip::default() });
                for v in [0.0, 0.3, 1.0] {
                    let s = click(&Brush { second_tip: second_tip.clone(), ..with(v) }, NONE);
                    let a = [s.at(300, 200)[3], s.at(315, 200)[3]];
                    assert!(near(a[0], 1.0) && near(a[1], 1.0 - v), "second tip {v} deep: {a:?}");
                }
            }
            S::Hue => color(with(120.0), [0.0, 1.0, 0.0]),
            S::Saturation => color(with(-0.25), [1.0, 0.25, 0.25]),
            S::Brightness => color(with(-0.25), [0.75, 0.0, 0.0]),
            S::ColorMix => color(Brush { second_color: [0.0, 0.0, 1.0], ..with(0.25) }, [0.75, 0.0, 0.25]),
            S::Smudge => {
                let blue = Sheet::empty(Depth::F32).filled(|_, _| [0.0, 0.0, 1.0, 1.0]);
                let c = paint(blue, &with(0.25), NONE, &[Point::new(300.0, 200.0, 0.0)]).at(300, 200);
                assert!(near(c[0], 0.75) && near(c[2], 0.25) && near(c[3], 1.0), "{c:?}");
            }
            S::Drag => {
                // Dabs a size apart: what is carried from the red half onto the blue one falls by `v` each.
                let half = || Sheet::empty(Depth::F32).filled(|x, _| if x < 280 { [1.0, 0.0, 0.0, 1.0] } else { [0.0, 0.0, 1.0, 1.0] });
                for v in [0.0, 0.25, 0.5] {
                    let b = with(v).with(S::Smudge, 1.0).with(S::Spacing, 1.0);
                    let s = paint(half(), &b, NONE, &across);
                    let red = [300, 340, 380].map(|x| s.at(x, 200)[0]);
                    let want = [v, v * v, v * v * v];
                    assert!(red.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01), "drag {v}: {red:?}, not {want:?}");
                }
            }
            S::Load => {
                // Half is left after 2.5 sizes, which is 100 pixels.
                let s = paint(Sheet::empty(Depth::F32), &with(2.5).with(S::Spacing, 2.5), NONE, &across);
                let a = [100, 200, 300].map(|x| s.at(x, 200)[3]);
                assert!(near(a[0], 1.0) && near(a[1], 0.5) && near(a[2], 0.25), "{a:?}");
            }
            S::Thinning => assert!(near(middle(&with(0.25))[3], 0.75)),
        }
    }
}

#[test]
fn tips_and_grain_join_as_they_say() {
    let (a, b) = (0.6, 0.8);
    for join in Join::ALL {
        let want = match join {
            Join::Multiply => a * b,
            Join::Subtract => a + b - 1.0,
            Join::Darken => a,
            Join::Lighten => b,
        };
        let tip = Some("tip".to_string());
        let second_tip = Some(SecondTip { image: Some("second".into()), size: 1.0, angle: 0.0, scatter: 0.0, join });
        let got = click(&Brush { tip: tip.clone(), second_tip, ..round() }, [grey(153), grey(204), None]).at(300, 200)[3];
        assert!(near(got, want), "second tip, {join:?}: {got}, not {want}");
        if join != Join::Lighten {
            let grain = Some(Grain { image: "grain".into(), scale: 1.0, join, moves: false });
            let got = click(&Brush { tip, grain, ..round() }, [grey(153), None, grey(204)]).at(300, 200)[3];
            assert!(near(got, want), "grain, {join:?}: {got}, not {want}");
        }
    }
}

#[test]
fn a_second_tip_turns_strays_and_grows() {
    let with = |tip: SecondTip, image| click(&Brush { second_tip: Some(tip), ..round() }, [None, image, None]);
    let still = SecondTip { size: 1.0, scatter: 0.0, ..SecondTip::default() };
    let sides = |s: &Sheet| [s.at(290, 200), s.at(310, 200), s.at(300, 190), s.at(300, 210)].map(|p| p[3] > 0.9);
    let pictured = |angle| sides(&with(SecondTip { image: Some("half".into()), angle, ..still.clone() }, half()));
    assert_eq!(pictured(0.0)[..2], [true, false]);
    assert_eq!(pictured(0.5)[..2], [false, true]);
    assert_eq!(pictured(0.25)[2..], [true, false], "clockwise: left goes up");
    let area = |size: f32, scatter| with(SecondTip { size, scatter, join: Join::Lighten, ..still.clone() }, None).sum(3);
    assert!((area(2.0, 0.0) / area(1.0, 0.0) - 4.0).abs() < 0.05);
    assert!(area(1.0, 5.0) > 1.2 * area(1.0, 0.0), "it lies beside the first");
}

#[test]
fn a_grain_grows() {
    let grain = |scale| {
        let grain = Some(Grain { image: "half".into(), scale, join: Join::Multiply, moves: false });
        let s = click(&Brush { grain, ..round().with(Setting::Size, 200.0) }, [None, None, half()]);
        let row: Vec<bool> = (210..390).map(|x| s.at(x, 200)[3] > 0.5).collect();
        row.windows(2).filter(|p| p[0] != p[1]).count()
    };
    // Its edges lie 16 of its own pixels apart.
    assert!((10..=12).contains(&grain(1.0)) && (5..=6).contains(&grain(2.0)), "{} {}", grain(1.0), grain(2.0));
}

/// As the Brush panel turns it on: with the brush as it comes, every other second tip but a larger or a
/// straying one would leave a stroke as it was.
#[test]
fn a_new_second_tip_shows_at_once() {
    let across = line([100.0, 200.0], [500.0, 200.0], 20);
    for size in [8.0, 20.0, 100.0] {
        let brush = Brush::default().with(Setting::Size, size);
        let plain = paint(Sheet::empty(Depth::U8), &brush, NONE, &across).sum(3);
        let both = paint(Sheet::empty(Depth::U8), &Brush { second_tip: Some(SecondTip::default()), ..brush }, NONE, &across).sum(3);
        assert!((0.3..0.85).contains(&(both / plain)), "size {size}: {both} of {plain}");
    }
}

/// The panel says so when mixing like paint cannot show ([`Brush::covers`]).
#[test]
fn pigment_shows_unless_the_paint_covers() {
    let blue = || Sheet::empty(Depth::U8).filled(|_, _| [0.05, 0.25, 0.75, 1.0]);
    let across = line([100.0, 200.0], [500.0, 200.0], 20);
    let base = Brush { color: [0.98, 0.95, 0.0], ..Brush::default() };
    let driven = base.clone().driven(Setting::Opacity, Input::Distance, 1000.0, Curve::rising());
    let with = |s, v| base.clone().with(s, v);
    let all = [
        (base.clone(), true),
        (with(Setting::Opacity, 0.5), false),
        (with(Setting::Flow, 0.2), false),
        (with(Setting::Smudge, 0.5), false),
        (with(Setting::Thinning, 0.8), false),
        (with(Setting::Load, 2.0), false),
        (driven, false),
    ];
    for (brush, covers) in all {
        let at = |pigment| paint(blue(), &Brush { pigment, ..brush.clone() }, NONE, &across).at(300, 200);
        assert_eq!((brush.covers(), at(true) == at(false)), (covers, covers), "{brush:?}");
    }
}

/// An input that says "half" gives the same dabs as the setting that is half as much. Every input with
/// every setting.
#[test]
fn every_input_drives_every_setting() {
    let points: Vec<Point> = line([100.0, 200.0], [300.0, 260.0], 12)
        .into_iter()
        .map(|p| Point { pressure: 0.4, tilt: 0.7, tilt_direction: 0.2, rotation: 0.9, ..p })
        .collect();
    let dabs = |brush: Brush| -> Vec<Dab> {
        let (mut placer, mut out) = (Placer::new(&Setup { brush, seed: 5, ..Setup::default() }, None), vec![]);
        points.iter().for_each(|p| placer.push(p, &mut out).unwrap());
        placer.finish(&mut out).unwrap();
        out
    };
    for info in &SETTINGS {
        // Something for each setting to work on.
        let base = Brush { color: [0.4, 0.2, 0.2], second_color: [0.2, 0.2, 0.4], ..round() }
            .with(Setting::Smudge, 0.5)
            .with(Setting::Scatter, 1.0)
            .with(Setting::Roundness, 0.5)
            .with(Setting::Count, 2.0)
            .with(Setting::Load, 8.0)
            .with(Setting::Thinning, 0.5)
            .with(Setting::ColorMix, 0.5);
        let (whole, part) = match info.joined {
            Joined::Multiplied => (base.get(info.setting), base.get(info.setting) * 0.5),
            Joined::Added => (0.0, info.max * 0.5),
        };
        let want = dabs(base.clone().with(info.setting, part));
        assert!(want != dabs(base.clone().with(info.setting, whole)), "{} counts", info.name);
        for input in Input::ALL {
            let drive = Drive { setting: info.setting, input, span: 100.0, curve: Curve(vec![[0.0, 0.5]]) };
            let mut brush = base.clone().with(info.setting, whole);
            brush.drive(drive);
            assert!(dabs(brush) == want, "{} drives {}", input.name(), info.name);
        }
    }
}

/// A factor and one of its levels.
type Level = (usize, usize);

/// Rows in which every two levels of two factors meet at least once, where both count. The same every time.
///
/// `may` says which two can be in a row at all. `needs` says which levels of other factors a level has no
/// effect without: two that meet where one of them does nothing have not met.
fn pairs(levels: &[usize], may: impl Fn(Level, Level) -> bool, needs: impl Fn(Level) -> Vec<(usize, Vec<usize>)>) -> Vec<Vec<usize>> {
    let all: Vec<Level> = (0..levels.len()).flat_map(|f| (0..levels[f]).map(move |l| (f, l))).collect();
    let mut left: BTreeSet<(Level, Level)> = all.iter().flat_map(|a| all.iter().map(|b| (*a, *b))).filter(|(a, b)| a.0 < b.0).collect();
    let mut rows = vec![];
    while let Some((a, b)) = left.pop_first() {
        let wants: Vec<_> = [needs(a), needs(b)].concat();
        let fits = |row: &[Level], (f, l): Level| {
            wants.iter().all(|(g, some)| *g != f || some.contains(&l)) && row.iter().all(|o| may(*o, (f, l)) && may((f, l), *o))
        };
        if !fits(&[b], a) || !fits(&[a], b) {
            // They cannot both count.
            continue;
        }
        let mut row = vec![a, b];
        // What the two need comes first, so that nothing else takes its place.
        let first = wants.iter().map(|w| w.0);
        for f in first.chain(0..levels.len()) {
            if row.iter().any(|o| o.0 == f) {
                continue;
            }
            // The level that meets the most others it has not met, the first if as many do. That is the
            // plain one: with everything on there would be little paint left to see a fault in.
            let gain = |l: usize| row.iter().filter(|o| left.contains(&(**o.min(&&(f, l)), **o.max(&&(f, l))))).count();
            let best = (0..levels[f]).filter(|l| fits(&row, (f, *l))).rev().max_by_key(|l| gain(*l));
            row.push((f, best.expect("a level that fits")));
        }
        row.sort();
        let counts = |a: &Level| row.contains(a) && needs(*a).iter().all(|(g, some)| some.contains(&row[*g].1));
        left.retain(|(a, b)| !(counts(a) && counts(b)));
        rows.push(row.into_iter().map(|(_, l)| l).collect());
    }
    rows
}

/// A stroke for a layer or a mask.
pub struct Case {
    pub name: String,
    pub setup: Setup,
    pub images: Images,
    pub layer: Sheet,
}

/// Strokes in which every two choices meet. Nothing of a brush is left out: the settings come from their
/// table, and the brush is written field by field.
pub fn every_pair() -> Vec<Case> {
    const PLANES: [(Depth, bool); 4] = [(Depth::U8, false), (Depth::U16, false), (Depth::F32, false), (Depth::U8, true)];
    let bar =
        || Some(Image::new(64, 40, (0..64 * 40).map(|i| if (i / 64) / 10 % 2 == 0 { 255 } else { (i % 64 * 3) as u8 }).collect()).unwrap());
    let paper = || Some(Image::new(37, 53, (0..37 * 53u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect()).unwrap());
    // Two values for each setting, both of which leave something to see.
    let two = |s: Setting| match s {
        Setting::Size => [24.0, 70.0],
        Setting::Opacity => [1.0, 0.6],
        Setting::Flow => [1.0, 0.35],
        Setting::Hardness => [1.0, 0.3],
        Setting::Spacing => [0.1, 0.4],
        Setting::Roundness => [1.0, 0.4],
        Setting::Angle => [0.0, 35.0],
        Setting::Scatter => [0.0, 0.8],
        Setting::Count => [1.0, 3.0],
        Setting::Grain | Setting::Second => [1.0, 0.7],
        Setting::Hue => [0.0, 100.0],
        Setting::Saturation => [0.0, -0.4],
        Setting::Brightness => [0.0, -0.3],
        Setting::ColorMix => [0.0, 0.4],
        Setting::Smudge => [0.0, 0.6],
        Setting::Drag => [0.5, 0.9],
        Setting::Load => [0.0, 12.0],
        Setting::Thinning => [0.0, 0.3],
    };
    // The plane, mode, pigment, tip, second tip's join, picture and place, grain's join, scale and
    // movement, smoothing, string, the four tapers, symmetry, a drive; then the settings.
    let choices = [PLANES.len(), 3, 2, 2, 5, 2, 2, 4, 2, 2, 2, 2, 2, 2, 2, 2, 4, 4];
    let levels: Vec<usize> = choices.into_iter().chain([2; Setting::COUNT]).collect();
    // Painting behind is refused on masks.
    let may = |a, b| !matches!((a, b), ((0, 3), (1, 1)) | ((1, 1), (0, 3)));
    let setting = |s: Setting| choices.len() + s as usize;
    let needs = |(f, l): Level| -> Vec<(usize, Vec<usize>)> {
        const PLANE: usize = 0;
        const MODE: usize = 1;
        const SECOND: usize = 4;
        const GRAIN: usize = 7;
        let is = |s: Setting| f == setting(s);
        match f {
            _ if l == 0 => vec![],
            2 => vec![(PLANE, vec![0, 1, 2]), (MODE, vec![0, 1])],
            5 | 6 => vec![(SECOND, vec![1, 2, 3, 4])],
            8 | 9 => vec![(GRAIN, vec![1, 2, 3])],
            14 | 15 => vec![(12, vec![1])],
            _ if is(Setting::Second) => vec![(SECOND, vec![1, 2, 3, 4])],
            _ if is(Setting::Grain) => vec![(GRAIN, vec![1, 2, 3])],
            _ if [Setting::Hue, Setting::Saturation, Setting::Brightness, Setting::ColorMix].map(setting).contains(&f) => {
                vec![(MODE, vec![0, 1])]
            }
            _ if is(Setting::Smudge) => vec![(MODE, vec![0])],
            _ if is(Setting::Drag) => vec![(MODE, vec![0]), (setting(Setting::Smudge), vec![1])],
            _ => vec![],
        }
    };
    let rows = pairs(&levels, may, needs);
    let case = |row: &Vec<usize>| {
        let on = |i: usize| row[i] == 1;
        let amount = |i: usize, v: f32| if on(i) { v } else { 0.0 };
        let [tip, second, grain] = [on(3), row[4] > 0 && on(5), row[7] > 0];
        let name = |s: &str| Some(s.to_string());
        let mut brush = Brush {
            values: SETTINGS.each_ref().map(|s| two(s.setting)[row[choices.len() + s.setting as usize]]),
            drives: vec![],
            mode: Mode::ALL[row[1]],
            color: [0.95, 0.8, 0.1],
            second_color: [0.1, 0.3, 0.9],
            pigment: on(2),
            tip: name("bar").filter(|_| tip),
            second_tip: (row[4] > 0).then(|| SecondTip {
                image: name("bar").filter(|_| second),
                size: if on(6) { 1.4 } else { 0.7 },
                angle: amount(6, 0.15),
                scatter: amount(6, 0.4),
                join: Join::ALL[row[4] - 1],
            }),
            grain: grain.then(|| Grain {
                image: "paper".into(),
                scale: if on(8) { 2.3 } else { 1.0 },
                join: Join::ALL[row[7] - 1],
                moves: on(9),
            }),
            smoothing: amount(10, 0.2),
            string: amount(11, 6.0),
            taper_in: amount(12, 80.0),
            taper_out: amount(13, 90.0),
            taper_size: amount(14, 0.8),
            taper_opacity: amount(15, 0.6),
        };
        let from = |low: f32| Curve(vec![[0.0, low], [1.0, 1.0]]);
        match row[17] {
            1 => brush = brush.driven(Setting::Size, Input::Pressure, 1.0, from(0.4)),
            2 => brush = brush.driven(Setting::Angle, Input::Direction, 1.0, from(-1.0)),
            3 => brush = brush.driven(Setting::Flow, Input::Random, 1.0, from(0.3)).driven(Setting::Hue, Input::Speed, 2000.0, from(0.0)),
            _ => {}
        }
        let (sectors, mirrored) = [(1, false), (3, false), (1, true), (2, true)][row[16]];
        let symmetry = Symmetry { center: [300.0, 190.0], angle: 0.1, sectors, mirrored };
        let (depth, mask) = PLANES[row[0]];
        let target = Target { size: SIZE, offset: [-70, 33], depth, outside: mask.then_some(0.6) };
        Case {
            name: format!("{row:?}"),
            setup: Setup { brush, symmetry, seed: 11 },
            images: [bar().filter(|_| tip), bar().filter(|_| second), paper().filter(|_| grain)],
            layer: Sheet { target, ..Sheet::empty(depth) }.filled(scenery),
        }
    };
    rows.iter().map(case).collect()
}

#[test]
fn every_two_choices_meet_where_both_count() {
    let levels = [4, 3, 2, 2, 5];
    let may = |a, b| (a, b) != ((0, 3), (1, 1)) && (a, b) != ((1, 1), (0, 3));
    // The third factor does nothing with the last level of the second.
    let needs = |a| if a == (2, 1) { vec![(1, vec![0, 1])] } else { vec![] };
    let rows = pairs(&levels, may, needs);
    for (f, g) in (0..levels.len()).flat_map(|f| (0..f).map(move |g| (g, f))) {
        for (l, m) in (0..levels[f]).flat_map(|l| (0..levels[g]).map(move |m| (l, m))) {
            let (a, b) = ((f, l), (g, m));
            let counts = |r: &Vec<usize>| (a != (2, 1) && b != (2, 1)) || r[1] != 2;
            let met = rows.iter().any(|r| (r[f], r[g]) == (l, m) && counts(r));
            assert_eq!(met, may(a, b) && (a, b) != ((1, 2), (2, 1)), "{a:?} and {b:?}");
        }
    }
    assert!(rows.iter().all(|r| (r[0], r[1]) != (3, 1)) && rows.len() < 30, "{}", rows.len());
}

/// How much of each colour, and of alpha, there is on average, in thousandths.
fn averages(s: &Sheet) -> [f64; 4] {
    let mut sum = [0.0; 4];
    for (x, y) in (0..SIZE.1 as i32).flat_map(|y| (0..SIZE.0 as i32).map(move |x| (x, y))) {
        let p = s.at(x, y);
        assert!(p.iter().all(|v| (-1e-5..=1.0 + 1e-5).contains(v)), "{p:?} at {x}, {y}");
        let cover = if s.target.outside.is_some() { 1.0 } else { p[3] };
        (0..4).for_each(|c| sum[c] += f64::from(p[c] * if c < 3 { cover } else { 1.0 }));
    }
    sum.map(|v| v / f64::from(SIZE.0 * SIZE.1) * 1000.0)
}

/// Each stroke gives the same bits point by point on four threads as at once on one, leaves only colours
/// there are, and looks as it did when [`LOOKS`] was written.
#[test]
fn every_pair_of_choices_paints_the_same_again() {
    let mut now = vec![];
    for Case { name, setup, images, layer } in every_pair() {
        let paint = |threads, many| {
            let mut s = layer.clone();
            s.paint(&Device::Cpu { threads }, &setup, images.clone(), &scribble(), many).unwrap();
            s
        };
        let whole = paint(1, usize::MAX);
        let pixels = (0..SIZE.1 as i32).flat_map(|y| (0..SIZE.0 as i32).map(move |x| (x, y)));
        let changed = pixels.filter(|(x, y)| whole.at(*x, *y).iter().zip(layer.at(*x, *y)).any(|(a, b)| (a - b).abs() > 0.02)).count();
        assert!(changed > 3000, "{name} leaves too little to see a fault in: {changed} pixels");
        assert!(whole == paint(4, 7), "{name}: seven at a time");
        now.push(averages(&whole));
    }
    let same = now.len() == LOOKS.len() && now.iter().flatten().zip(LOOKS.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.05);
    let table: String = now.iter().map(|[r, g, b, a]| format!("    [{r:.2}, {g:.2}, {b:.2}, {a:.2}],\n")).collect();
    assert!(same, "Strokes look different. If that is meant, or a choice was added, this is the new `LOOKS`:\n{table}");
}

/// [`averages`] of every stroke of [`every_pair`].
#[rustfmt::skip]
const LOOKS: &[[f64; 4]] = &[
    [329.89, 317.17, 229.45, 547.88],
    [257.86, 261.32, 248.32, 508.25],
    [249.54, 251.61, 239.34, 482.77],
    [304.48, 288.45, 272.22, 556.14],
    [243.46, 271.54, 240.48, 512.39],
    [259.66, 262.89, 247.53, 536.10],
    [307.46, 308.49, 280.46, 579.47],
    [247.57, 249.07, 237.44, 479.12],
    [256.08, 259.36, 248.26, 498.21],
    [256.31, 266.71, 268.65, 518.87],
    [120.82, 131.61, 125.92, 250.66],
    [247.36, 249.67, 238.03, 479.17],
    [255.27, 261.65, 247.00, 501.58],
    [406.98, 409.17, 344.92, 751.80],
    [214.32, 219.99, 203.88, 412.79],
    [254.12, 256.04, 244.07, 493.73],
    [195.77, 198.06, 184.19, 371.97],
    [523.00, 523.00, 523.00, 523.00],
    [524.11, 524.11, 524.11, 524.11],
    [496.25, 496.25, 496.25, 496.25],
    [529.38, 529.38, 529.38, 529.38],
    [634.50, 634.50, 634.50, 634.50],
    [558.96, 558.96, 558.96, 558.96],
    [349.48, 343.04, 246.04, 601.66],
    [243.41, 261.72, 277.87, 518.58],
    [314.41, 247.49, 277.81, 540.06],
    [444.70, 407.41, 198.24, 619.44],
    [305.76, 297.50, 233.90, 530.24],
    [367.78, 358.68, 207.26, 587.42],
    [361.83, 345.48, 222.44, 571.24],
    [204.91, 283.58, 456.36, 640.90],
    [424.62, 391.43, 202.85, 605.79],
    [399.04, 358.36, 207.57, 585.34],
    [473.97, 430.88, 191.97, 640.92],
    [329.89, 317.17, 229.45, 547.88],
];
