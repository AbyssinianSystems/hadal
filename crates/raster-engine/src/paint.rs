// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The loops that put one picture onto another, row by row.

use crate::blend::{self, WithFormula, channel, dissolve_threshold, in_band};
use crate::maths::min;
use crate::model::{BlendMode, BlendRange, Composite, Input};
use crate::program::How;
use crate::region::Px;
use crate::simd::{Block, Lane, N, four, load, load_block, pixel, set_pixel, widest};

/// One row of a layer and where it goes.
pub struct Row<'a> {
    /// What is below, and the result.
    pub onto: [&'a mut [f32]; 4],
    /// The layer, or for an adjustment what it made of `onto`.
    pub own: [&'a [f32]; 4],
    pub mask: Option<&'a [f32]>,
    /// The canvas pixel the row starts at.
    pub at: (u32, u32),
}

/// What stays the same for all rows of a layer.
#[derive(Clone, Copy)]
pub struct Style<'a> {
    pub how: &'a How,
    /// Colours outside 0 to 1 are kept.
    pub float: bool,
    /// Pixels stand for canvas pixels one to one, so `Dissolve` can pick them.
    pub full_size: bool,
}

/// What a layer's strength at a pixel is made of, besides its mask and opacity.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Its own alpha. What is below may have holes.
    Layer,
    /// Nothing.
    Adjustment,
    /// The same two for clipped ones, which take what is below as solid.
    ClippedLayer,
    ClippedAdjustment,
}

#[inline(always)]
fn straight([r, g, b, a]: Px) -> Px {
    let by = if a > 0.0 { 1.0 / a } else { 0.0 };
    [r * by, g * by, b * by, a]
}

#[inline(always)]
fn lerp(a: Px, b: Px, t: f32) -> Px {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

/// `own * strength` over `b`, for a mixed colour `c` and the layer's alpha `a` with all that lowers
/// it.
#[inline(always)]
fn over(b: Px, c: Px, a: f32) -> Px {
    let keep = 1.0 - a;
    [c[0] * a + b[0] * keep, c[1] * a + b[1] * keep, c[2] * a + b[2] * keep, a + b[3] * keep]
}

/// The colour where layer and backdrop meet: blended only as far as there is a backdrop.
#[inline(always)]
fn meet(cb: Px, cs: Px, mixed: Px) -> Px {
    std::array::from_fn(|k| cs[k] + (mixed[k] - cs[k]) * cb[3])
}

impl Style<'_> {
    fn dissolves(&self) -> bool {
        // Of a smaller copy, the plain alpha is the average.
        self.how.blend == BlendMode::Dissolve && self.full_size
    }

    /// Replaces each pixel below with `f(below, own, mask, strength)`. The strength is the opacity
    /// and what the layer's ranges allow. If the layer dissolves it is everything together, 0 or 1,
    /// and the mask is 1.
    #[inline(always)]
    fn each<'r>(&self, kind: Kind, rows: impl Iterator<Item = Row<'r>>, f: impl Fn(Px, Px, f32, f32) -> Px) {
        widest(
            #[inline(always)]
            || {
                for mut row in rows {
                    let len = row.onto[0].len();
                    for start in (0..len).step_by(N) {
                        let end = (start + N).min(len);
                        let mut below = load_block(row.onto.each_ref().map(|c| &**c), start..end);
                        let own = load_block(row.own, start..end);
                        let mut mask = row.mask.map_or([1.0; N], |m| load(&m[start..end]));
                        let mut strength = [self.how.opacity; N];
                        for range in &self.how.blend_if {
                            self.allow(range, kind, &below, &own, &mut strength);
                        }
                        if self.dissolves() {
                            let alpha = if matches!(kind, Kind::Layer | Kind::ClippedLayer) { own[3] } else { [1.0; N] };
                            for i in 0..N {
                                let threshold = dissolve_threshold(self.how.id, row.at.0 + start as u32 + i as u32, row.at.1);
                                strength[i] = if alpha[i] * mask[i] * strength[i] > threshold { 1.0 } else { 0.0 };
                            }
                            mask = [1.0; N];
                        }
                        for i in 0..N {
                            let p = f(pixel(&below, i), pixel(&own, i), mask[i], strength[i]);
                            set_pixel(&mut below, i, p);
                        }
                        row.onto.iter_mut().zip(&below).for_each(|(o, b)| o[start..end].copy_from_slice(&b[..end - start]));
                    }
                }
            },
        );
    }

    /// Lowers `strength` as far as a range asks for.
    #[inline(always)]
    fn allow(&self, range: &BlendRange, kind: Kind, below: &Block, own: &Block, strength: &mut Lane) {
        let solid = matches!(kind, Kind::ClippedLayer | Kind::ClippedAdjustment);
        for (i, strength) in strength.iter_mut().enumerate() {
            let looked = if range.of == Input::Own { pixel(own, i) } else { pixel(below, i) };
            let fits = in_band(&range.band, channel(straight(looked), range.channel));
            let counts = if range.of == Input::Own || solid { 1.0 } else { looked[3] };
            *strength *= 1.0 - counts * (1.0 - fits);
        }
    }

    /// A layer onto what is below.
    pub fn paint<'r>(&self, rows: impl Iterator<Item = Row<'r>>) {
        match (self.how.blend, self.how.composite) {
            (BlendMode::Dissolve, _) if self.full_size => {
                self.each(
                    Kind::Layer,
                    rows,
                    #[inline(always)]
                    |b, s, _, shows| over(b, straight(s), shows),
                );
            }
            (BlendMode::Normal | BlendMode::Dissolve, Composite::Over) => {
                self.each(
                    Kind::Layer,
                    rows,
                    #[inline(always)]
                    |b, s, m, t| {
                        let keep = 1.0 - s[3] * (m * t);
                        std::array::from_fn(|k| s[k] * (m * t) + b[k] * keep)
                    },
                );
            }
            _ => blend::with(self.how.blend, self.float, Paint(self, rows)),
        }
    }

    /// An adjustment's result onto what it was made from.
    pub fn adjust<'r>(&self, rows: impl Iterator<Item = Row<'r>>) {
        match self.how.blend {
            BlendMode::Normal | BlendMode::Dissolve => {
                self.each(
                    Kind::Adjustment,
                    rows,
                    #[inline(always)]
                    |b, s, m, t| lerp(b, s, m * t),
                );
            }
            mode => blend::with(mode, self.float, Adjust(self, rows)),
        }
    }

    /// A clipped layer or adjustment (`adjusts`) onto what it is clipped to: colour changes, alpha
    /// does not.
    pub fn clip<'r>(&self, adjusts: bool, rows: impl Iterator<Item = Row<'r>>) {
        let kind = if adjusts { Kind::ClippedAdjustment } else { Kind::ClippedLayer };
        blend::with(self.how.blend, self.float, Clip(self, kind, rows));
    }

    /// The end of a pass-through group: `own` is the picture with the group on it.
    pub fn leave<'r>(&self, rows: impl Iterator<Item = Row<'r>>) {
        self.each(
            Kind::Adjustment,
            rows,
            #[inline(always)]
            |b, s, m, t| lerp(b, s, m * t),
        );
    }
}

struct Paint<'a, R>(&'a Style<'a>, R);

impl<'r, R: Iterator<Item = Row<'r>>> WithFormula for Paint<'_, R> {
    fn run(self, blend: impl Fn(Px, Px) -> Px + Copy) {
        let Paint(style, rows) = self;
        let composite = style.how.composite;
        if composite == Composite::Over {
            style.each(
                Kind::Layer,
                rows,
                #[inline(always)]
                |b, s, m, t| {
                    let (cb, cs) = (straight(b), straight(s));
                    over(b, meet(cb, cs, blend(cb, cs)), s[3] * m * t)
                },
            );
            return;
        }
        let float = style.float;
        style.each(
            Kind::Layer,
            rows,
            #[inline(always)]
            |b, s, m, t| {
                let (cb, cs) = (straight(b), straight(s));
                let (c, a) = (meet(cb, cs, blend(cb, cs)), s[3] * m);
                lerp(b, combine(composite, [c[0] * a, c[1] * a, c[2] * a, a], b, float), t)
            },
        );
    }
}

struct Adjust<'a, R>(&'a Style<'a>, R);

impl<'r, R: Iterator<Item = Row<'r>>> WithFormula for Adjust<'_, R> {
    fn run(self, blend: impl Fn(Px, Px) -> Px + Copy) {
        let Adjust(style, rows) = self;
        style.each(
            Kind::Adjustment,
            rows,
            #[inline(always)]
            |b, s, m, t| {
                let (cb, cs) = (straight(b), straight(s));
                let c = meet(cb, cs, blend(cb, cs));
                lerp(b, [c[0] * s[3], c[1] * s[3], c[2] * s[3], s[3]], m * t)
            },
        );
    }
}

struct Clip<'a, R>(&'a Style<'a>, Kind, R);

impl<'r, R: Iterator<Item = Row<'r>>> WithFormula for Clip<'_, R> {
    fn run(self, blend: impl Fn(Px, Px) -> Px + Copy) {
        let Clip(style, kind, rows) = self;
        // A layer that dissolves has its alpha in the strength already.
        let own_alpha = kind == Kind::ClippedLayer && !style.dissolves();
        style.each(
            kind,
            rows,
            #[inline(always)]
            |b, s, m, t| {
                let (cb, cs) = (straight(b), straight(s));
                let mixed = blend(cb, cs);
                let t = if own_alpha { s[3] } else { 1.0 } * m * t;
                // Leaves the pixel exactly as it is for t = 0: where nothing is painted, nothing runs.
                lerp(b, [mixed[0] * b[3], mixed[1] * b[3], mixed[2] * b[3], b[3]], t)
            },
        );
    }
}

/// The W3C operators on premultiplied pixels: `s * Fa + b * Fb`.
#[inline(always)]
fn combine(composite: Composite, s: Px, b: Px, float: bool) -> Px {
    let (a, ab) = (s[3], b[3]);
    let (fa, fb) = match composite {
        Composite::Over => (1.0, 1.0 - a),
        Composite::Behind => (1.0 - ab, 1.0),
        Composite::Copy => (1.0, 0.0),
        Composite::In => (ab, 0.0),
        Composite::BelowIn => (0.0, a),
        Composite::Out => (1.0 - ab, 0.0),
        Composite::BelowOut => (0.0, 1.0 - a),
        Composite::Atop => (ab, 1.0 - a),
        Composite::BelowAtop => (1.0 - ab, a),
        Composite::Xor => (1.0 - ab, 1.0 - a),
        Composite::Lighter => (1.0, 1.0),
    };
    let mut out: Px = std::array::from_fn(|k| s[k] * fa + b[k] * fb);
    if composite == Composite::Lighter {
        out[3] = min(out[3], 1.0);
        if !float {
            out = four(
                out,
                #[inline(always)]
                |v| min(v, 1.0),
            );
        }
    }
    out
}
