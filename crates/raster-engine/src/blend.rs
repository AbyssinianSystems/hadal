// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which formula each blend mode runs, for both sides, and the random numbers of `Dissolve`.

use crate::formulas::*;
use crate::model::BlendMode;
use crate::vector::{min, vec3f};

/// What to run with a blend formula, compiled once for each so that its loop has no branch on the
/// mode.
pub trait WithFormula {
    fn run(self, blend: impl Fn(vec3f, vec3f) -> vec3f + Copy);
}

/// The highest colour a document can hold. Not infinity, which WGSL does not have.
pub fn most(float: bool) -> f32 {
    if float { f32::MAX } else { 1.0 }
}

/// Makes `with` and `wgsl` from a table of formulas, grouped by how they are run.
macro_rules! blends {
    ($($how:ident { $($mode:ident: $formula:ident,)* })*) => {
        /// Runs `f` with the formula of `mode`: what is below and the layer, straight, to the mixed
        /// colour. `float`: the document keeps colours outside 0 to 1.
        pub fn with(mode: BlendMode, float: bool, f: impl WithFormula) {
            match mode {
                $($(BlendMode::$mode => f.run($how($formula, most(float))),)*)*
            }
        }

        /// The same as a WGSL function: `blend(mode, b, s, most)`.
        #[cfg(feature = "wgpu")]
        pub fn wgsl() -> String {
            let cases = [$($((BlendMode::$mode, stringify!($how), stringify!($formula)),)*)*].map(|(mode, how, formula)| {
                let of = |b: &str, s: &str| match how {
                    "whole" | "clamped_whole" => format!("{formula}({b}, {s})"),
                    _ => format!("vec3f({formula}({b}.x, {s}.x), {formula}({b}.y, {s}.y), {formula}({b}.z, {s}.z))"),
                };
                let mixed = match how {
                    "each" | "whole" => of("b", "s"),
                    "each_up_to" => format!("min({}, vec3f(most))", of("b", "s")),
                    _ => format!("unit_colour({})", of("ub", "us")),
                };
                format!("        case {}u: {{ return {mixed}; }}\n", mode as u32)
            });
            format!(
                "fn blend(mode: u32, b: vec3f, s: vec3f, most: f32) -> vec3f {{\n    let ub = unit_colour(b);\n    let us = \
                 unit_colour(s);\n    switch mode {{\n{}        default: {{ return s; }}\n    }}\n}}\n",
                cases.concat()
            )
        }
    };
}

// The first three groups use colours outside 0 to 1 as they are, where the document holds any.
blends! {
    each {
        Normal: normal,
        Dissolve: normal,
        Multiply: multiply,
        Darken: darken,
        Lighten: lighten,
        Difference: difference,
    }
    each_up_to {
        LinearDodge: linear_dodge,
    }
    whole {
        DarkerColor: darker_color,
        LighterColor: lighter_color,
    }
    clamped {
        Screen: screen,
        Overlay: overlay,
        ColorDodge: color_dodge,
        ColorBurn: color_burn,
        HardLight: hard_light,
        SoftLight: soft_light,
        Exclusion: exclusion,
        LinearBurn: linear_burn,
        Subtract: subtract,
        Divide: divide,
        VividLight: vivid_light,
        LinearLight: linear_light,
        PinLight: pin_light,
        HardMix: hard_mix,
    }
    clamped_whole {
        Hue: hue_of,
        Saturation: saturation_of,
        Color: color_of,
        Luminosity: luminosity_of,
    }
}

fn each(f: impl Fn(f32, f32) -> f32 + Copy, _: f32) -> impl Fn(vec3f, vec3f) -> vec3f + Copy {
    #[inline(always)]
    move |b, s| vec3f(f(b.x, s.x), f(b.y, s.y), f(b.z, s.z))
}

fn each_up_to(f: impl Fn(f32, f32) -> f32 + Copy, most: f32) -> impl Fn(vec3f, vec3f) -> vec3f + Copy {
    each(
        #[inline(always)]
        move |b, s| min(f(b, s), most),
        most,
    )
}

fn whole(f: impl Fn(vec3f, vec3f) -> vec3f + Copy, _: f32) -> impl Fn(vec3f, vec3f) -> vec3f + Copy {
    f
}

fn clamped(f: impl Fn(f32, f32) -> f32 + Copy, most: f32) -> impl Fn(vec3f, vec3f) -> vec3f + Copy {
    clamped_whole(each(f, most), most)
}

fn clamped_whole(f: impl Fn(vec3f, vec3f) -> vec3f + Copy, _: f32) -> impl Fn(vec3f, vec3f) -> vec3f + Copy {
    #[inline(always)]
    move |b, s| unit_colour(f(unit_colour(b), unit_colour(s)))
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
