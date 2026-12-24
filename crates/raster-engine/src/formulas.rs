// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Everything that works on one pixel at a time, written once. Each formula is a Rust function here,
//! and the same text is in [`WGSL`] for the GPU.
//!
//! What the text may use is what both languages read the same way:
//!
//! - `f32`, `bool`, `vec3f` and `vec4f`, `+ - * /`, and the functions in [`vector`](crate::vector);
//! - steps `let name = value;`, then `return value;`. A name is used once, arguments included;
//! - `select(no, yes, (condition))` for a choice, each comparison in its own parentheses;
//! - numbers with a decimal point.
//!
//! Rust checks the types; the test at the end has WGSL's compiler read the text. What needs loops,
//! whole numbers or neighbouring pixels does not belong here: it is written by hand for each side.

// WGSL could take `a < b, c > d` for a list of types, so comparisons stay in parentheses.
#![allow(unused_parens)]

use crate::maths::{FULL, LEAN};
use crate::model::TIP;
use crate::vector::*;

/// Makes each formula a Rust function and a WGSL one. The names it uses, `vec3f` for one, have to be in
/// scope: they are in [`vector`](crate::vector).
#[macro_export]
macro_rules! formulas {
    ($(
        $(#[$doc:meta])*
        fn $name:ident($($arg:ident: $type:ident),*) -> $out:ident {
            $(let $step:ident = $value:expr;)*
            return $result:expr;
        }
    )*) => {
        $(
            $(#[$doc])*
            #[inline(always)]
            pub fn $name($($arg: $type),*) -> $out {
                $(let $step = $value;)*
                $result
            }
        )*

        /// The formulas as WGSL functions.
        #[cfg(feature = "wgpu")]
        pub const WGSL: &str = concat!($(
            "fn ", stringify!($name), "(", $(stringify!($arg), ": ", stringify!($type), ", ",)* ") -> ", stringify!($out), " {\n",
            $("    let ", stringify!($step), " = ", stringify!($value), ";\n",)*
            "    return ", stringify!($result), ";\n}\n",
        )*);
    };
}

formulas! {
    fn unit(v: f32) -> f32 {
        return min(max(v, 0.0), 1.0);
    }

    fn unit_colour(c: vec3f) -> vec3f {
        return vec3f(unit(c.x), unit(c.y), unit(c.z));
    }

    /// Premultiplied to straight.
    fn straight(p: vec4f) -> vec4f {
        let by = select(0.0, 1.0 / p.w, (p.w > 0.0));
        return rgba(rgb(p) * by, p.w);
    }

    fn premultiplied(p: vec4f) -> vec4f {
        return rgba(rgb(p) * p.w, p.w);
    }

    fn lerp(a: vec4f, b: vec4f, t: f32) -> vec4f {
        return a + (b - a) * t;
    }

    /// `v` in the steps of 16 bits, for a smaller copy to round. Halves go down.
    fn kept_steps(v: f32) -> f32 {
        return unit(v) * FULL - LEAN;
    }

    // ---- Resampling. `t`: how far a pixel is from the place shown, in pixels of the filter.

    fn tent(t: f32) -> f32 {
        return max(1.0 - abs(t), 0.0);
    }

    /// Keys' cubic convolution with a = -1/2.
    fn cubic(t: f32) -> f32 {
        let d = abs(t);
        let near = (1.5 * d - 2.5) * d * d + 1.0;
        let far = ((2.5 - 0.5 * d) * d - 4.0) * d + 2.0;
        return select(select(0.0, far, (d < 2.0)), near, (d < 1.0));
    }

    /// How far a filter widens where a step on the canvas moves (x, y) in the picture.
    fn widened(x: f32, y: f32, most: f32) -> f32 {
        return min(max(sqrt(x * x + y * y), 1.0), most);
    }

    /// What a cubic made too large or too small, back to a premultiplied pixel with straight colours
    /// from `low` to `high`.
    fn settled(p: vec4f, low: f32, high: f32) -> vec4f {
        let a = unit(p.w);
        let bottom = low * a;
        let top = high * a;
        return vec4f(min(max(p.x, bottom), top), min(max(p.y, bottom), top), min(max(p.z, bottom), top), a);
    }

    // ---- Blend modes that work on each channel: the colour below, the layer's. W3C Compositing and
    // Blending Level 1, and the definitions on `BlendMode`.

    fn normal(_b: f32, s: f32) -> f32 {
        return s;
    }

    fn multiply(b: f32, s: f32) -> f32 {
        return b * s;
    }

    fn darken(b: f32, s: f32) -> f32 {
        return min(b, s);
    }

    fn lighten(b: f32, s: f32) -> f32 {
        return max(b, s);
    }

    fn difference(b: f32, s: f32) -> f32 {
        return abs(b - s);
    }

    fn linear_dodge(b: f32, s: f32) -> f32 {
        return b + s;
    }

    fn screen(b: f32, s: f32) -> f32 {
        return b + s - b * s;
    }

    fn hard_light(b: f32, s: f32) -> f32 {
        return select(screen(b, 2.0 * s - 1.0), 2.0 * b * s, (s <= 0.5));
    }

    fn overlay(b: f32, s: f32) -> f32 {
        return hard_light(s, b);
    }

    fn soft_light(b: f32, s: f32) -> f32 {
        let d = select(sqrt(b), ((16.0 * b - 12.0) * b + 4.0) * b, (b <= 0.25));
        return select(b + (2.0 * s - 1.0) * (d - b), b - (1.0 - 2.0 * s) * b * (1.0 - b), (s <= 0.5));
    }

    /// The caller clamps the result. `s` is at most 1.
    fn color_dodge(b: f32, s: f32) -> f32 {
        return select(select(b / (1.0 - s), 1.0, (s >= 1.0)), 0.0, (b == 0.0));
    }

    /// White stays white under black, and white in a see-through pixel comes back from `straight` a
    /// little under 1.
    fn color_burn(b: f32, s: f32) -> f32 {
        return select(select(1.0 - (1.0 - b) / s, 0.0, (s <= 0.0)), 1.0, (b >= 1.0 - TIP));
    }

    fn exclusion(b: f32, s: f32) -> f32 {
        return b + s - 2.0 * b * s;
    }

    fn linear_burn(b: f32, s: f32) -> f32 {
        return b + s - 1.0;
    }

    fn subtract(b: f32, s: f32) -> f32 {
        return b - s;
    }

    fn divide(b: f32, s: f32) -> f32 {
        return select(select(b / s, 1.0, (s == 0.0)), 0.0, (b == 0.0));
    }

    fn vivid_light(b: f32, s: f32) -> f32 {
        return select(color_dodge(b, 2.0 * s - 1.0), color_burn(b, 2.0 * s), (s <= 0.5));
    }

    fn linear_light(b: f32, s: f32) -> f32 {
        return b + 2.0 * s - 1.0;
    }

    fn pin_light(b: f32, s: f32) -> f32 {
        return select(max(b, 2.0 * s - 1.0), min(b, 2.0 * s), (s <= 0.5));
    }

    fn hard_mix(b: f32, s: f32) -> f32 {
        return select(0.0, 1.0, (b + s >= 1.0 - TIP));
    }

    // ---- Blend modes that work on the whole colour.

    /// Brightness: W3C's `Lum`.
    fn lum(c: vec3f) -> f32 {
        return 0.3 * c.x + 0.59 * c.y + 0.11 * c.z;
    }

    fn lowest(c: vec3f) -> f32 {
        return min(min(c.x, c.y), c.z);
    }

    fn highest(c: vec3f) -> f32 {
        return max(max(c.x, c.y), c.z);
    }

    /// W3C's `Sat`.
    fn chroma(c: vec3f) -> f32 {
        return highest(c) - lowest(c);
    }

    fn set_sat(c: vec3f, s: f32) -> vec3f {
        let range = chroma(c);
        return (c - lowest(c)) * select(0.0, s / range, (range > 0.0));
    }

    /// W3C's `SetLum` with its `ClipColor`.
    fn set_lum(c: vec3f, l: f32) -> vec3f {
        let moved = c + (l - lum(c));
        let lo = lowest(moved);
        let hi = highest(moved);
        let raised = (moved - l) * select(1.0, l / (l - lo), (lo < 0.0)) + l;
        return (raised - l) * select(1.0, (1.0 - l) / (hi - l), (hi > 1.0)) + l;
    }

    fn hue_of(b: vec3f, s: vec3f) -> vec3f {
        return set_lum(set_sat(s, chroma(b)), lum(b));
    }

    fn saturation_of(b: vec3f, s: vec3f) -> vec3f {
        return set_lum(set_sat(b, chroma(s)), lum(b));
    }

    fn color_of(b: vec3f, s: vec3f) -> vec3f {
        return set_lum(s, lum(b));
    }

    fn luminosity_of(b: vec3f, s: vec3f) -> vec3f {
        return set_lum(b, lum(s));
    }

    fn darker_color(b: vec3f, s: vec3f) -> vec3f {
        return select(b, s, (lum(s) < lum(b) - TIP));
    }

    fn lighter_color(b: vec3f, s: vec3f) -> vec3f {
        return select(b, s, (lum(s) > lum(b) + TIP));
    }

    // ---- Putting a layer onto what is below, `b`. `s` is the layer, both premultiplied; `mixed` is
    // what the blend mode made of their straight colours, `m` the mask and `t` the strength.

    /// `c`, a straight colour, with alpha `a`.
    fn over(b: vec4f, c: vec3f, a: f32) -> vec4f {
        let keep = 1.0 - a;
        return rgba(c * a + rgb(b) * keep, a + b.w * keep);
    }

    /// A `Normal` layer with `Over`.
    fn cover(b: vec4f, s: vec4f, t: f32) -> vec4f {
        return s * t + b * (1.0 - s.w * t);
    }

    /// The colour where layer and backdrop meet: blended only as far as there is a backdrop.
    fn meet(b: vec4f, s: vec4f, mixed: vec3f) -> vec3f {
        let own = rgb(straight(s));
        return own + (mixed - own) * b.w;
    }

    fn blended(b: vec4f, s: vec4f, mixed: vec3f, m: f32, t: f32) -> vec4f {
        return over(b, meet(b, s, mixed), s.w * m * t);
    }

    /// A W3C operator: `s * Fa + b * Fb` with `Fa = f.x + f.y * below's alpha` and
    /// `Fb = f.z + f.w * the layer's alpha`, no more than `most`.
    fn combined(b: vec4f, s: vec4f, mixed: vec3f, m: f32, t: f32, f: vec4f, most: vec4f) -> vec4f {
        let a = s.w * m;
        let own = rgba(meet(b, s, mixed) * a, a);
        let sum = own * (f.x + f.y * b.w) + b * (f.z + f.w * a);
        return lerp(b, vec4f(min(sum.x, most.x), min(sum.y, most.y), min(sum.z, most.z), min(sum.w, most.w)), t);
    }

    /// An adjustment's result `s`.
    fn adjusted(b: vec4f, s: vec4f, mixed: vec3f, t: f32) -> vec4f {
        return lerp(b, rgba(meet(b, s, mixed) * s.w, s.w), t);
    }

    /// What is clipped to `b` changes its colour and leaves its alpha. For `t = 0` the pixel stays
    /// exactly as it is.
    fn tinted(b: vec4f, mixed: vec3f, t: f32) -> vec4f {
        return lerp(b, rgba(mixed * b.w, b.w), t);
    }

    // ---- Ranges and masks.

    /// From 0 at `start` to 1 at `end`. Where they are one step, `v` on it counts as `on`.
    fn rise(v: f32, start: f32, end: f32, on: bool) -> f32 {
        let past = (on && (v >= start - TIP)) || (v > end + TIP);
        return select(select(0.0, 1.0, past), unit((v - start) / (end - start)), (end - start > TIP));
    }

    /// `band` is a `Band`: where it rises, then where it falls.
    fn in_band(v: f32, band: vec4f) -> f32 {
        let inside = unit(v);
        return rise(inside, band.x, band.y, true) * (1.0 - rise(inside, band.z, band.w, false));
    }

    fn weighed(c: vec3f, weights: vec3f) -> f32 {
        return weights.x * c.x + weights.y * c.y + weights.z * c.z;
    }

    /// The strength `t` after a blend range looked at `p`, of which `counts` counts.
    fn allowed(t: f32, p: vec4f, counts: f32, weights: vec3f, band: vec4f) -> f32 {
        return t * (1.0 - counts * (1.0 - in_band(weighed(rgb(straight(p)), weights), band)));
    }

    /// HSV's, in turns; 0 for a grey.
    fn hue(c: vec3f) -> f32 {
        let hi = highest(c);
        let d = chroma(c);
        let by = select(0.0, 1.0 / d, (d > 0.0));
        let blue_or_green = select(4.0 + (c.x - c.y) * by, 2.0 + (c.z - c.x) * by, (hi == c.y));
        let sixth = select(blue_or_green, (c.y - c.z) * by, (hi == c.x));
        return select(select(sixth / 6.0, sixth / 6.0 + 1.0, (sixth < 0.0)), 0.0, (d <= 0.0));
    }

    fn brightness_mask(p: vec4f, band: vec4f) -> f32 {
        return p.w * in_band(lum(rgb(straight(p))), band);
    }

    fn hue_mask(p: vec4f, center: f32, width: f32, softness: f32) -> f32 {
        let c = unit_colour(rgb(straight(p)));
        let away = abs(hue(c) - center);
        let past = min(away, 1.0 - away) - width / 2.0;
        return p.w * (1.0 - rise(past, 0.0, softness, false)) * min(16.0 * chroma(c), 1.0);
    }

    /// The brightness a detail mask compares with its surroundings.
    fn detail_grey(p: vec4f) -> f32 {
        return p.w * lum(rgb(straight(p)));
    }

    fn detail_mask(v: f32, mean: f32, band: vec4f) -> f32 {
        return in_band(abs(v - mean), band);
    }

    // The ways a shape `s` joins a mask `m`.

    fn intersect(m: f32, s: f32) -> f32 {
        return m * s;
    }

    fn add(m: f32, s: f32) -> f32 {
        return m + s * (1.0 - m);
    }

    fn take_away(m: f32, s: f32) -> f32 {
        return m * (1.0 - s);
    }

    fn exclude(m: f32, s: f32) -> f32 {
        return m + s * (1.0 - 2.0 * m);
    }

    // ---- Operations, on a straight colour value.

    fn invert(v: f32) -> f32 {
        return 1.0 - v;
    }

    fn levels(v: f32, in_black: f32, scale: f32, exponent: f32, out_black: f32, range: f32) -> f32 {
        return out_black + power(unit((v - in_black) * scale), exponent) * range;
    }

    /// `levels` with an exponent of 1.
    fn even_levels(v: f32, in_black: f32, scale: f32, out_black: f32, range: f32) -> f32 {
        return out_black + unit((v - in_black) * scale) * range;
    }

    fn slope_offset(v: f32, slope: f32, offset: f32) -> f32 {
        return v * slope + offset;
    }

    fn slope_offset_power(v: f32, slope: f32, offset: f32, exponent: f32) -> f32 {
        let moved = slope_offset(v, slope, offset);
        return select(power(max(moved, 0.0), exponent), moved, (exponent == 1.0));
    }

    fn clamp_alpha(p: vec4f, least: f32, most: f32) -> vec4f {
        let a = min(max(p.w, least), most);
        return rgba(rgb(p) * select(0.0, a / p.w, (p.w > 0.0)), a);
    }
}
