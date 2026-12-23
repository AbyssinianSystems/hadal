// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! How a layer joins what is below it, for both sides, and the CPU's loops that do it row by row.

use crate::blend::{self, WithFormula, dissolve_threshold};
use crate::formulas::*;
use crate::model::{BlendMode, BlendRange, Channel, Composite, Input};
use crate::program::How;
use crate::simd::{Lane, Lanes, N, copy_block, lanes, load, load_block, pixel, set_pixel, store, widest};
use crate::vector::{rgb, vec3f, vec4f};

/// What a step joins to the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// A layer. What is below may have holes.
    Layer,
    /// What an adjustment made of what is below.
    Adjustment,
    /// The same two for clipped ones, which take what is below as solid.
    ClippedLayer,
    ClippedAdjustment,
    /// The end of a pass-through group: the picture with the group on it.
    Leave,
}

/// Which formula puts a pixel onto the one below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    /// The straight colour, where the strength is 1: a layer that dissolves.
    Show,
    /// `cover`
    Cover,
    /// `blended`
    Blend,
    /// `combined`, with these factors.
    Combine(vec4f),
    /// `lerp`
    Fade,
    /// `adjusted`
    Adjust,
    /// `tinted`, as strong as the layer's alpha.
    TintByAlpha,
    /// `tinted`
    Tint,
}

/// What stays the same for all pixels of a layer.
#[derive(Clone, Copy)]
pub struct Style<'a> {
    pub kind: Kind,
    pub how: &'a How,
    /// Colours outside 0 to 1 are kept.
    pub float: bool,
    /// Pixels stand for canvas pixels one to one, so `Dissolve` can pick them.
    pub full_size: bool,
}

/// One row of a layer and where it goes.
pub struct Row<'a> {
    /// What is below, and the result.
    pub onto: [&'a mut [f32]; 4],
    pub own: [&'a [f32]; 4],
    pub mask: Option<&'a [f32]>,
    /// The canvas pixel the row starts at.
    pub at: (u32, u32),
}

/// The W3C operators as `combined` takes them.
fn factors(composite: Composite) -> vec4f {
    match composite {
        Composite::Over => vec4f(1.0, 0.0, 1.0, -1.0),
        Composite::Behind => vec4f(1.0, -1.0, 1.0, 0.0),
        Composite::Copy => vec4f(1.0, 0.0, 0.0, 0.0),
        Composite::In => vec4f(0.0, 1.0, 0.0, 0.0),
        Composite::BelowIn => vec4f(0.0, 0.0, 0.0, 1.0),
        Composite::Out => vec4f(1.0, -1.0, 0.0, 0.0),
        Composite::BelowOut => vec4f(0.0, 0.0, 1.0, -1.0),
        Composite::Atop => vec4f(0.0, 1.0, 1.0, -1.0),
        Composite::BelowAtop => vec4f(1.0, -1.0, 0.0, 1.0),
        Composite::Xor => vec4f(1.0, -1.0, 1.0, -1.0),
        Composite::Lighter => vec4f(1.0, 0.0, 1.0, 0.0),
    }
}

/// How much of each channel a range looks at.
pub fn weights(channel: Channel) -> vec3f {
    match channel {
        Channel::Brightness => vec3f(0.3, 0.59, 0.11),
        Channel::Red => vec3f(1.0, 0.0, 0.0),
        Channel::Green => vec3f(0.0, 1.0, 0.0),
        Channel::Blue => vec3f(0.0, 0.0, 1.0),
    }
}

impl Style<'_> {
    /// Whether the strength is everything together, alpha and mask included, and then 0 or 1 by a
    /// random number.
    pub fn dissolves(&self) -> bool {
        // Of a smaller copy, the plain alpha is the average.
        self.kind != Kind::Leave && self.how.blend == BlendMode::Dissolve && self.full_size
    }

    /// Whether the layer's own alpha is part of its strength.
    pub fn has_alpha(&self) -> bool {
        matches!(self.kind, Kind::Layer | Kind::ClippedLayer)
    }

    /// Whether a range that looks at what is below takes it as solid.
    pub fn on_solid(&self) -> bool {
        matches!(self.kind, Kind::ClippedLayer | Kind::ClippedAdjustment)
    }

    pub fn way(&self) -> Way {
        let plain = matches!(self.how.blend, BlendMode::Normal | BlendMode::Dissolve);
        match (self.kind, self.how.composite) {
            (Kind::Layer, _) if self.dissolves() => Way::Show,
            (Kind::Layer, Composite::Over) => {
                if plain {
                    Way::Cover
                } else {
                    Way::Blend
                }
            }
            (Kind::Layer, composite) => Way::Combine(factors(composite)),
            (Kind::Leave, _) => Way::Fade,
            (Kind::Adjustment, _) => {
                if plain {
                    Way::Fade
                } else {
                    Way::Adjust
                }
            }
            // A layer that dissolves has its alpha in the strength already.
            (Kind::ClippedLayer, _) if !self.dissolves() => Way::TintByAlpha,
            (Kind::ClippedLayer | Kind::ClippedAdjustment, _) => Way::Tint,
        }
    }

    /// The most `combined` lets a pixel be: only `Lighter` can go past what the document holds.
    pub fn most(&self) -> vec4f {
        let (colour, alpha) = if self.how.composite == Composite::Lighter { (blend::most(self.float), 1.0) } else { (f32::MAX, f32::MAX) };
        vec4f(colour, colour, colour, alpha)
    }

    /// Joins the rows of a layer to what is below them.
    pub fn join<'r>(&self, rows: impl Iterator<Item = Row<'r>>) {
        match self.way() {
            Way::Show => self.each(
                rows,
                #[inline(always)]
                |b, s, _, t| over(b, rgb(straight(s)), t),
            ),
            Way::Cover => self.each(
                rows,
                #[inline(always)]
                |b, s, m, t| cover(b, s, m * t),
            ),
            Way::Fade => self.each(
                rows,
                #[inline(always)]
                |b, s, m, t| lerp(b, s, m * t),
            ),
            way => blend::with(self.how.blend, self.float, Mixed(self, way, rows)),
        }
    }

    /// Replaces each pixel below with `f(below, own, mask, strength)`. The strength is the opacity
    /// and what the layer's ranges allow. If the layer dissolves it is everything together, 0 or 1,
    /// and the mask is 1.
    #[inline(always)]
    fn each<'r>(&self, rows: impl Iterator<Item = Row<'r>>, f: impl Fn(vec4f, vec4f, f32, f32) -> vec4f) {
        widest(
            #[inline(always)]
            || {
                // Outside the loops, because clearing them for each block takes longer than the block.
                let (mut below, mut spare, mut spare_mask) = ([[0.0; N]; 4], [[0.0; N]; 4], [0.0; N]);
                for mut row in rows {
                    let len = row.onto[0].len();
                    for start in (0..len).step_by(N) {
                        let end = (start + N).min(len);
                        let [r, g, b, a] = &row.onto;
                        copy_block([r, g, b, a], start..end, &mut below);
                        let own = load_block(row.own, start..end, &mut spare);
                        let mut mask = match row.mask {
                            Some(m) => load(&m[start..end], &mut spare_mask),
                            None => &[1.0; N],
                        };
                        let mut strength = [self.how.opacity; N];
                        for range in &self.how.blend_if {
                            self.allow(range, lanes(&below), own, &mut strength);
                        }
                        if self.dissolves() {
                            let alpha = if self.has_alpha() { own[3] } else { &[1.0; N] };
                            for i in 0..N {
                                let threshold = dissolve_threshold(self.how.id, row.at.0 + start as u32 + i as u32, row.at.1);
                                strength[i] = if alpha[i] * mask[i] * strength[i] > threshold { 1.0 } else { 0.0 };
                            }
                            mask = &[1.0; N];
                        }
                        for i in 0..N {
                            let p = f(pixel(lanes(&below), i), pixel(own, i), mask[i], strength[i]);
                            set_pixel(&mut below, i, p);
                        }
                        row.onto.iter_mut().zip(&below).for_each(|(o, b)| store(&mut o[start..end], b));
                    }
                }
            },
        );
    }

    /// Lowers `strength` as far as a range asks for.
    #[inline(always)]
    fn allow(&self, range: &BlendRange, below: Lanes, own: Lanes, strength: &mut Lane) {
        let (weights, band) = (weights(range.channel), range.band.numbers());
        let solid = self.on_solid();
        for (i, strength) in strength.iter_mut().enumerate() {
            let looked = if range.of == Input::Own { pixel(own, i) } else { pixel(below, i) };
            let counts = if range.of == Input::Own || solid { 1.0 } else { looked.w };
            *strength = allowed(*strength, looked, counts, weights, band);
        }
    }
}

/// What a blend mode makes of two premultiplied pixels.
#[inline(always)]
fn mix(blend: impl Fn(vec3f, vec3f) -> vec3f, b: vec4f, s: vec4f) -> vec3f {
    blend(rgb(straight(b)), rgb(straight(s)))
}

struct Mixed<'a, R>(&'a Style<'a>, Way, R);

impl<'r, R: Iterator<Item = Row<'r>>> WithFormula for Mixed<'_, R> {
    fn run(self, blend: impl Fn(vec3f, vec3f) -> vec3f + Copy) {
        let Mixed(style, way, rows) = self;
        match way {
            Way::Blend => style.each(
                rows,
                #[inline(always)]
                |b, s, m, t| blended(b, s, mix(blend, b, s), m, t),
            ),
            Way::Combine(f) => {
                let most = style.most();
                style.each(
                    rows,
                    #[inline(always)]
                    |b, s, m, t| combined(b, s, mix(blend, b, s), m, t, f, most),
                );
            }
            Way::Adjust => style.each(
                rows,
                #[inline(always)]
                |b, s, m, t| adjusted(b, s, mix(blend, b, s), m * t),
            ),
            Way::TintByAlpha => style.each(
                rows,
                #[inline(always)]
                |b, s, m, t| tinted(b, mix(blend, b, s), s.w * m * t),
            ),
            Way::Tint => style.each(
                rows,
                #[inline(always)]
                |b, s, m, t| tinted(b, mix(blend, b, s), m * t),
            ),
            Way::Show | Way::Cover | Way::Fade => unreachable!("these mix no colours"),
        }
    }
}
