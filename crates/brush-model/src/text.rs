// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Brushes, symmetries and points as text, for recipes and command files.
//!
//! A brush is `name=value` pairs with spaces between them, for example
//! `size=40 flow=0.5 mode=erase drive=size/pressure/1/0:0,1:1`. Writing one names every value, so a
//! recipe stays the same if a default changes; reading one takes defaults for what is missing. Names of
//! images have their spaces, `%` and `/` written as `%20`, `%25` and `%2F`.
//!
//! Points are numbers with commas, a point after a space: x, y, pressure, tilt, tilt direction,
//! rotation, time. Those left out at the end are 1 for the pressure, 0 for the pen, and 8 ms after the
//! point before.
//!
//! Numbers are written so that reading them gives the same bits.

use crate::{Brush, Curve, Drive, Grain, Input, Join, Mode, Point, SETTINGS, SecondTip, Setting, Symmetry};
use std::fmt::Write as _;

/// The time between points that have none.
const STEP_MS: f32 = 8.0;

fn escape(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_whitespace() || c.is_control() || c == '%' || c == '/' || c == '"' {
            c.encode_utf8(&mut [0; 4]).bytes().for_each(|b| write!(out, "%{b:02X}").expect("strings do not fail"));
        } else {
            out.push(c);
        }
    }
    out
}

fn unescape(text: &str) -> Result<String, String> {
    let bad = || format!("`{text}` has a `%` without two hex digits after it, or is not UTF-8");
    let mut out = vec![];
    let mut rest = text.as_bytes();
    while let [first, more @ ..] = rest {
        rest = more;
        if *first == b'%' {
            let (digits, more) = rest.split_at_checked(2).ok_or_else(bad)?;
            let digits = digits.iter().map(|d| char::from(*d).to_digit(16)).collect::<Option<Vec<_>>>().ok_or_else(bad)?;
            out.push((digits[0] * 16 + digits[1]) as u8);
            rest = more;
        } else {
            out.push(*first);
        }
    }
    String::from_utf8(out).map_err(|_| bad())
}

fn number(text: &str) -> Result<f32, String> {
    text.parse().map_err(|_| format!("`{text}` is not a number"))
}

fn numbers<const N: usize>(text: &str) -> Result<[f32; N], String> {
    let all = text.split(',').map(number).collect::<Result<Vec<_>, _>>()?;
    all.try_into().map_err(|_| format!("`{text}` should be {N} numbers with commas"))
}

fn flag(text: &str) -> Result<bool, String> {
    text.parse().map_err(|_| format!("`{text}` is not true or false"))
}

fn named<T: Copy>(all: &[T], name: fn(T) -> &'static str, text: &str) -> Result<T, String> {
    let names = || all.iter().map(|t| name(*t)).collect::<Vec<_>>().join(", ");
    all.iter().copied().find(|t| name(*t) == text).ok_or_else(|| format!("`{text}` is none of {}", names()))
}

pub fn join(text: &str) -> Result<Join, String> {
    named(&Join::ALL, Join::name, text)
}

pub fn mode(text: &str) -> Result<Mode, String> {
    named(&Mode::ALL, Mode::name, text)
}

/// `0:0,0.5:0.2,1:1`
pub fn curve(text: &str) -> Result<Curve, String> {
    let point = |p: &str| {
        let (x, y) = p.split_once(':').ok_or_else(|| format!("`{p}` is not x:y"))?;
        Ok([number(x)?, number(y)?])
    };
    text.split(',').map(point).collect::<Result<_, String>>().map(Curve)
}

/// As [`curve`] reads it.
pub fn write_curve(curve: &Curve) -> String {
    curve.0.iter().map(|[x, y]| format!("{x}:{y}")).collect::<Vec<_>>().join(",")
}

pub fn setting(text: &str) -> Result<Setting, String> {
    Setting::from_name(text).ok_or_else(|| format!("there is no brush setting `{text}`"))
}

pub fn input(text: &str) -> Result<Input, String> {
    named(&Input::ALL, Input::name, text)
}

/// `a/b/c`
fn parts<const N: usize>(text: &str) -> Result<[&str; N], String> {
    let all: Vec<&str> = text.split('/').collect();
    all.try_into().map_err(|_| format!("`{text}` should have {N} parts with `/` between them"))
}

pub fn write_brush(b: &Brush) -> String {
    let mut out = String::new();
    let mut put = |name: &str, value: String| {
        let space = if out.is_empty() { "" } else { " " };
        write!(out, "{space}{name}={value}").expect("strings do not fail");
    };
    for s in &SETTINGS {
        put(s.name, b.get(s.setting).to_string());
    }
    let colour = |[r, g, b]: [f32; 3]| format!("{r},{g},{b}");
    put("mode", b.mode.name().into());
    put("color", colour(b.color));
    put("second_color", colour(b.second_color));
    put("pigment", b.pigment.to_string());
    if let Some(tip) = &b.tip {
        put("tip", escape(tip));
    }
    if let Some(s) = &b.second_tip {
        let image = s.image.as_deref().map(escape).unwrap_or_default();
        put("second_tip", format!("{image}/{}/{}/{}/{}", s.size, s.angle, s.scatter, s.join.name()));
    }
    if let Some(g) = &b.grain {
        put("grain_image", format!("{}/{}/{}/{}", escape(&g.image), g.scale, g.join.name(), g.moves));
    }
    for (name, value) in [
        ("smoothing", b.smoothing),
        ("string", b.string),
        ("taper_in", b.taper_in),
        ("taper_out", b.taper_out),
        ("taper_size", b.taper_size),
        ("taper_opacity", b.taper_opacity),
    ] {
        put(name, value.to_string());
    }
    for d in &b.drives {
        put("drive", format!("{}/{}/{}/{}", d.setting.info().name, d.input.name(), d.span, write_curve(&d.curve)));
    }
    out
}

pub fn read_brush(text: &str) -> Result<Brush, String> {
    let mut b = Brush::default();
    for pair in text.split_whitespace() {
        let (name, value) = pair.split_once('=').ok_or_else(|| format!("`{pair}` is not name=value"))?;
        read_value(&mut b, name, value).map_err(|e| format!("{name}: {e}"))?;
    }
    b.validate()?;
    Ok(b)
}

fn read_value(b: &mut Brush, name: &str, value: &str) -> Result<(), String> {
    match name {
        "mode" => b.mode = mode(value)?,
        "color" => b.color = numbers(value)?,
        "second_color" => b.second_color = numbers(value)?,
        "pigment" => b.pigment = flag(value)?,
        "tip" => b.tip = Some(unescape(value)?),
        "second_tip" => {
            let [image, size, angle, scatter, how] = parts(value)?;
            let image = if image.is_empty() { None } else { Some(unescape(image)?) };
            let (size, angle, scatter) = (number(size)?, number(angle)?, number(scatter)?);
            b.second_tip = Some(SecondTip { image, size, angle, scatter, join: join(how)? });
        }
        "grain_image" => {
            let [image, scale, how, moves] = parts(value)?;
            b.grain = Some(Grain { image: unescape(image)?, scale: number(scale)?, join: join(how)?, moves: flag(moves)? });
        }
        "smoothing" => b.smoothing = number(value)?,
        "string" => b.string = number(value)?,
        "taper_in" => b.taper_in = number(value)?,
        "taper_out" => b.taper_out = number(value)?,
        "taper_size" => b.taper_size = number(value)?,
        "taper_opacity" => b.taper_opacity = number(value)?,
        "drive" => {
            let [what, by, span, along] = parts(value)?;
            b.drives.push(Drive { setting: setting(what)?, input: input(by)?, span: number(span)?, curve: curve(along)? });
        }
        _ => b.set(setting(name)?, number(value)?),
    }
    Ok(())
}

/// `x,y/angle/sectors/mirrored`, or nothing for none.
pub fn write_symmetry(s: &Symmetry) -> String {
    if *s == Symmetry::default() {
        return String::new();
    }
    format!("{},{}/{}/{}/{}", s.center[0], s.center[1], s.angle, s.sectors, s.mirrored)
}

pub fn read_symmetry(text: &str) -> Result<Symmetry, String> {
    if text.is_empty() {
        return Ok(Symmetry::default());
    }
    let [center, angle, sectors, mirrored] = parts(text)?;
    let sectors = sectors.parse().map_err(|_| format!("`{sectors}` is not a whole number"))?;
    let s = Symmetry { center: numbers(center)?, angle: number(angle)?, sectors, mirrored: flag(mirrored)? };
    s.validate()?;
    Ok(s)
}

pub fn write_points(points: &[Point]) -> String {
    let mut out = String::new();
    for p in points {
        let space = if out.is_empty() { "" } else { " " };
        let Point { x, y, pressure, tilt, tilt_direction, rotation, time } = p;
        write!(out, "{space}{x},{y},{pressure},{tilt},{tilt_direction},{rotation},{time}").expect("strings do not fail");
    }
    out
}

pub fn read_points(text: &str) -> Result<Vec<Point>, String> {
    let mut points: Vec<Point> = vec![];
    for part in text.split_whitespace() {
        let n = part.split(',').map(number).collect::<Result<Vec<_>, _>>()?;
        if n.len() < 2 || n.len() > 7 {
            return Err(format!("`{part}` should be 2 to 7 numbers with commas"));
        }
        let after = points.last().map_or(0.0, |p| p.time + STEP_MS);
        let or = |i: usize, default: f32| n.get(i).copied().unwrap_or(default);
        let p = Point {
            x: n[0],
            y: n[1],
            pressure: or(2, 1.0),
            tilt: or(3, 0.0),
            tilt_direction: or(4, 0.0),
            rotation: or(5, 0.0),
            time: or(6, after),
        };
        p.validate()?;
        points.push(p);
    }
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Brush {
        let mut b = Brush::default()
            .with(Setting::Size, 0.1 + 0.2)
            .with(Setting::ColorMix, 0.25)
            .driven(Setting::Size, Input::Pressure, 1.0, Curve::rising())
            .driven(Setting::Angle, Input::Speed, 1234.5, Curve(vec![[0.1, -0.7], [1.0 / 3.0, 0.0]]));
        b.mode = Mode::Behind;
        b.color = [0.1, 2.0 / 3.0, -4.5e-7];
        b.pigment = true;
        b.tip = Some("my tips/50% chalk é.png".into());
        b.second_tip = Some(SecondTip { image: None, size: 0.5, angle: 0.1, scatter: 0.3, join: Join::Subtract });
        b.grain = Some(Grain { image: "C:\\papers\\a b.png".into(), scale: 1.5, join: Join::Darken, moves: true });
        (b.smoothing, b.string, b.taper_in, b.taper_out, b.taper_size, b.taper_opacity) = (0.3, 4.0, 10.0, 20.0, 0.5, 0.25);
        b
    }

    #[test]
    fn a_brush_comes_back_from_its_text() {
        for b in [Brush::default(), full()] {
            let text = write_brush(&b);
            assert_eq!(read_brush(&text).unwrap(), b, "{text}");
        }
        assert_eq!(read_brush("").unwrap(), Brush::default());
        let short = read_brush("size=40 drive=size/pressure/1/0:0,1:1").unwrap();
        assert_eq!((short.get(Setting::Size), short.drives.len()), (40.0, 1));
    }

    #[test]
    fn mistakes_are_named() {
        for (text, part) in [
            ("size", "name=value"),
            ("sise=4", "no brush setting `sise`"),
            ("size=big", "size: `big`"),
            ("size=0", "outside"),
            ("mode=wipe", "paint, behind, erase, inside"),
            ("tip=a%2", "hex"),
            ("drive=size/pressure", "4 parts"),
            ("color=1,1", "3 numbers"),
        ] {
            let e = read_brush(text).unwrap_err();
            assert!(e.contains(part), "{text}: {e}");
        }
        assert!(read_points("1").is_err() && read_points("1,2,3").is_err() && read_points("nan,1").is_err());
    }

    #[test]
    fn points_and_symmetry_come_back() {
        let p = Point { x: 1.0 / 3.0, y: -7.25, pressure: 0.3, tilt: 0.2, tilt_direction: 0.9, rotation: 0.1, time: 16.67 };
        let points = vec![p, Point { time: 20.0, ..p }];
        assert_eq!(read_points(&write_points(&points)).unwrap(), points);
        assert_eq!(read_points("1,2 3,4,0.5").unwrap(), [Point::new(1.0, 2.0, 0.0), Point { pressure: 0.5, ..Point::new(3.0, 4.0, 8.0) }]);
        let s = Symmetry { center: [100.5, 20.0], angle: 0.25, sectors: 6, mirrored: true };
        for s in [s, Symmetry::default()] {
            assert_eq!(read_symmetry(&write_symmetry(&s)).unwrap(), s);
        }
    }
}
