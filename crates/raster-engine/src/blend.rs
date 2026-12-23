// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The blend formulas, on straight colours. The fourth number of a colour is along for the ride, so
//! that a pixel stays one group of four; whoever uses the result sets it.

use crate::maths::{max, min, unit};
use crate::model::{Band, BlendMode, Channel, TIP};
use crate::region::Px;
use crate::simd::four;

/// Whether a mode uses colours outside 0 to 1 as they are, where the document holds any.
pub fn keeps_range(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::Normal
            | BlendMode::Multiply
            | BlendMode::Darken
            | BlendMode::Lighten
            | BlendMode::Difference
            | BlendMode::LinearDodge
            | BlendMode::Dissolve
            | BlendMode::DarkerColor
            | BlendMode::LighterColor
    )
}

/// What to run with a blend formula, compiled once for each so that its loop has no branch on the
/// mode.
pub trait WithFormula {
    fn run(self, blend: impl Fn(Px, Px) -> Px + Copy);
}

/// Runs `f` with the formula of `mode`: `(b, s)` to the mixed colour. `float`: the document keeps
/// colours outside 0 to 1.
pub fn with(mode: BlendMode, float: bool, f: impl WithFormula) {
    if keeps_range(mode) {
        // In whole-number documents the inputs are in range already.
        let top = if float { f32::INFINITY } else { 1.0 };
        match mode {
            BlendMode::Multiply => f.run(each(
                #[inline(always)]
                |b, s| b * s,
            )),
            BlendMode::Darken => f.run(each(min)),
            BlendMode::Lighten => f.run(each(max)),
            BlendMode::Difference => f.run(each(
                #[inline(always)]
                |b, s| (b - s).abs(),
            )),
            BlendMode::LinearDodge => f.run(each(
                #[inline(always)]
                move |b, s| min(b + s, top),
            )),
            BlendMode::DarkerColor => f.run(
                #[inline(always)]
                |b, s| if lum(s) < lum(b) - TIP { s } else { b },
            ),
            BlendMode::LighterColor => f.run(
                #[inline(always)]
                |b, s| if lum(s) > lum(b) + TIP { s } else { b },
            ),
            _ => f.run(
                #[inline(always)]
                |_, s| s,
            ),
        }
        return;
    }
    match mode {
        BlendMode::Screen => f.run(clamped(each(screen))),
        BlendMode::Overlay => f.run(clamped(each(
            #[inline(always)]
            |b, s| hard_light(s, b),
        ))),
        BlendMode::ColorDodge => f.run(clamped(each(dodge))),
        BlendMode::ColorBurn => f.run(clamped(each(burn))),
        BlendMode::HardLight => f.run(clamped(each(hard_light))),
        BlendMode::SoftLight => f.run(clamped(each(soft_light))),
        BlendMode::Exclusion => f.run(clamped(each(
            #[inline(always)]
            |b, s| b + s - 2.0 * b * s,
        ))),
        BlendMode::Hue => f.run(clamped(
            #[inline(always)]
            |b, s| set_lum(set_sat(s, sat(b)), lum(b)),
        )),
        BlendMode::Saturation => f.run(clamped(
            #[inline(always)]
            |b, s| set_lum(set_sat(b, sat(s)), lum(b)),
        )),
        BlendMode::Color => f.run(clamped(
            #[inline(always)]
            |b, s| set_lum(s, lum(b)),
        )),
        BlendMode::Luminosity => f.run(clamped(
            #[inline(always)]
            |b, s| set_lum(b, lum(s)),
        )),
        BlendMode::LinearBurn => f.run(clamped(each(
            #[inline(always)]
            |b, s| b + s - 1.0,
        ))),
        BlendMode::Subtract => f.run(clamped(each(
            #[inline(always)]
            |b, s| b - s,
        ))),
        BlendMode::Divide => f.run(clamped(each(divide))),
        BlendMode::VividLight => f.run(clamped(each(
            #[inline(always)]
            |b, s| if s <= 0.5 { burn(b, 2.0 * s) } else { dodge(b, 2.0 * s - 1.0) },
        ))),
        BlendMode::LinearLight => f.run(clamped(each(
            #[inline(always)]
            |b, s| b + 2.0 * s - 1.0,
        ))),
        BlendMode::PinLight => f.run(clamped(each(
            #[inline(always)]
            |b, s| if s <= 0.5 { min(b, 2.0 * s) } else { max(b, 2.0 * s - 1.0) },
        ))),
        _ => f.run(clamped(each(
            #[inline(always)]
            |b, s| if b + s >= 1.0 - TIP { 1.0 } else { 0.0 },
        ))),
    }
}

fn each(f: impl Fn(f32, f32) -> f32 + Copy) -> impl Fn(Px, Px) -> Px + Copy {
    #[inline(always)]
    move |b, s| [f(b[0], s[0]), f(b[1], s[1]), f(b[2], s[2]), f(b[3], s[3])]
}

fn clamped(f: impl Fn(Px, Px) -> Px + Copy) -> impl Fn(Px, Px) -> Px + Copy {
    #[inline(always)]
    move |b, s| four(f(four(b, unit), four(s, unit)), unit)
}

#[inline(always)]
fn screen(b: f32, s: f32) -> f32 {
    b + s - b * s
}

#[inline(always)]
fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 { 2.0 * b * s } else { screen(b, 2.0 * s - 1.0) }
}

#[inline(always)]
fn soft_light(b: f32, s: f32) -> f32 {
    let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
    if s <= 0.5 { b - (1.0 - 2.0 * s) * b * (1.0 - b) } else { b + (2.0 * s - 1.0) * (d - b) }
}

/// The caller clamps the result. `s` is at most 1.
#[inline(always)]
fn dodge(b: f32, s: f32) -> f32 {
    let q = b / (1.0 - s);
    if b == 0.0 {
        0.0
    } else if s >= 1.0 {
        1.0
    } else {
        q
    }
}

#[inline(always)]
fn burn(b: f32, s: f32) -> f32 {
    let q = 1.0 - (1.0 - b) / s;
    if b >= 1.0 {
        1.0
    } else if s <= 0.0 {
        0.0
    } else {
        q
    }
}

#[inline(always)]
fn divide(b: f32, s: f32) -> f32 {
    let q = b / s;
    if b == 0.0 {
        0.0
    } else if s == 0.0 {
        1.0
    } else {
        q
    }
}

/// Brightness: W3C's `Lum`.
#[inline(always)]
pub fn lum(c: Px) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

#[inline(always)]
fn low(c: Px) -> f32 {
    min(min(c[0], c[1]), c[2])
}

#[inline(always)]
fn high(c: Px) -> f32 {
    max(max(c[0], c[1]), c[2])
}

#[inline(always)]
fn sat(c: Px) -> f32 {
    high(c) - low(c)
}

#[inline(always)]
fn set_sat(c: Px, s: f32) -> Px {
    let (lo, range) = (low(c), sat(c));
    let by = if range > 0.0 { s / range } else { 0.0 };
    c.map(|v| (v - lo) * by)
}

/// W3C's `SetLum` with its `ClipColor`.
#[inline(always)]
fn set_lum(c: Px, l: f32) -> Px {
    let d = l - lum(c);
    let c = c.map(|v| v + d);
    let lo = low(c);
    let by = if lo < 0.0 { l / (l - lo) } else { 1.0 };
    let hi = high(c);
    let c = c.map(|v| l + (v - l) * by);
    let by = if hi > 1.0 { (1.0 - l) / (hi - l) } else { 1.0 };
    c.map(|v| l + (v - l) * by)
}

#[inline(always)]
pub fn in_band(band: &Band, v: f32) -> f32 {
    let v = unit(v);
    rise(v, band.rise, true) * (1.0 - rise(v, band.fall, false))
}

/// From 0 at `from` to 1 at `to`. Where they are one step, `v` on it counts as `on`.
#[inline(always)]
pub fn rise(v: f32, [from, to]: [f32; 2], on: bool) -> f32 {
    if to - from > TIP {
        unit((v - from) / (to - from))
    } else if (on && v >= from - TIP) || v > to + TIP {
        1.0
    } else {
        0.0
    }
}

#[inline(always)]
pub fn channel(c: Px, which: Channel) -> f32 {
    match which {
        Channel::Brightness => lum(c),
        Channel::Red => c[0],
        Channel::Green => c[1],
        Channel::Blue => c[2],
    }
}

/// HSV's, in turns; 0 for a grey.
#[inline(always)]
pub fn hue(c: Px) -> f32 {
    let (hi, d) = (high(c), sat(c));
    let by = if d > 0.0 { 1.0 / d } else { 0.0 };
    let (red, green, blue) = ((c[1] - c[2]) * by, 2.0 + (c[2] - c[0]) * by, 4.0 + (c[0] - c[1]) * by);
    let sixth = if hi == c[0] {
        red
    } else if hi == c[1] {
        green
    } else {
        blue
    };
    if d <= 0.0 {
        0.0
    } else if sixth < 0.0 {
        sixth / 6.0 + 1.0
    } else {
        sixth / 6.0
    }
}

#[inline(always)]
pub fn chroma(c: Px) -> f32 {
    sat(c)
}

/// The alpha a `Dissolve` layer needs to show at a canvas pixel.
#[inline(always)]
pub fn dissolve_threshold(layer: u64, x: u32, y: u32) -> f32 {
    let mut h = (layer as u32 ^ (layer >> 32) as u32).wrapping_mul(0x9E37_79B1);
    for v in [x, y] {
        // The finaliser of MurmurHash3, which is in the public domain.
        h ^= v;
        h = (h ^ (h >> 16)).wrapping_mul(0x85EB_CA6B);
        h = (h ^ (h >> 13)).wrapping_mul(0xC2B2_AE35);
        h ^= h >> 16;
    }
    ((h >> 16) as f32 + 0.5) / 65536.0
}
