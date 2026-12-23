// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a document is made of. The caller keeps to the ranges stated here.

use crate::PlaneId;
use crate::op::blur_spread;
use crate::place::Placed;
use crate::vector::vec4f;

/// Steps where a rounding error could tip a pixel to the other side give way by this much: half a
/// `U16` step, far more than `f32` arithmetic is off.
pub const TIP: f32 = 1.0 / 131_072.0;

/// A layer, with the layers clipped to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// Unique in its document.
    pub id: u64,
    pub content: Content,
    pub blend: BlendMode,
    /// `Over` for adjustments, pass-through groups and clipped layers.
    pub composite: Composite,
    /// Each multiplies the opacity by how well a colour fits a range.
    pub blend_if: Vec<BlendRange>,
    /// 0 to 1.
    pub opacity: f32,
    /// Hiding a layer hides what is clipped to it.
    pub visible: bool,
    /// Where it shows: starts as 1, then each step changes it. Applies after `clipped`.
    pub mask: Vec<MaskStep>,
    /// Off: it shows as if it had no mask, which keeps its tiles.
    pub mask_enabled: bool,
    /// Layers that change this one's colour where it has pixels, bottom to top. Theirs is empty.
    pub clipped: Vec<Layer>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    /// Tiles from [`Document::write_tile`](crate::Document::write_tile): transformed, then moved by
    /// `offset`. With `repeat`, the pixels from the plane's origin to that width and height, at least
    /// 1, stand side by side everywhere, and the others do not show.
    Pixels { offset: [i32; 2], transform: Option<Transform>, repeat: Option<[u32; 2]> },
    /// Straight RGBA everywhere.
    Fill([f32; 4]),
    /// Changes what is below, in its own group if that is isolated.
    Adjustment(Op),
    /// Bottom to top. Isolated: composited on their own, then blended as one layer. Otherwise they go
    /// straight onto what is below, and the group is `Normal`, without `blend_if`.
    Group { isolated: bool, layers: Vec<Layer> },
}

impl Content {
    /// Pixels that are only moved.
    pub fn pixels(offset: [i32; 2]) -> Content {
        Content::Pixels { offset, transform: None, repeat: None }
    }
}

/// Rows of a 3 x 3 matrix that takes (x, y, 1) to (x', y', w), and the point to (x' / w, y' / w).
pub type Matrix = [[f64; 3]; 3];

/// Where a plane's pixels go: scaled, turned, mirrored, slanted or in perspective.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    /// Positions count from the plane's origin, where pixel (0, 0) covers 0 to 1 both ways. It has an
    /// inverse. What gets a `w` of 0 or less does not show.
    pub matrix: Matrix,
    pub sampling: Sampling,
}

/// How a canvas pixel is made from the plane's pixels around the place it shows, premultiplied. Where
/// the picture shrinks, `Linear` and `Cubic` widen with the pixels, and from half size on all three
/// read a smaller copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sampling {
    /// The pixel that has the place in it; hard edges.
    Nearest,
    /// The two by two nearest, by distance.
    Linear,
    /// The four by four nearest, with Keys' cubic (a = -1/2, Catmull-Rom). Sharper; can overshoot.
    Cubic,
}

/// Changes a picture. Colours are straight; results are clamped to 0..=1 except in `F32`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    /// `1 - c`
    Invert,
    /// `x = clamp((c - in_black) / (in_white - in_black), 0, 1)`, then
    /// `out_black + x^(1 / gamma) * (out_white - out_black)`.
    Levels { in_black: f32, in_white: f32, gamma: f32, out_black: f32, out_white: f32 },
    /// The mean of the square of `2 * radius + 1` pixels, premultiplied. Past the canvas edge the
    /// nearest pixel repeats.
    BoxBlur { radius: u32 },
    /// `(c * slope + offset) ^ power` per channel (ASC CDL). The base is clamped to 0 or more unless
    /// `power` is 1.
    SlopeOffsetPower { slope: [f32; 3], offset: [f32; 3], power: [f32; 3] },
    /// Alpha clamped to `low..=high`.
    ClampAlpha { low: f32, high: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MaskStep {
    /// Joins a shape, or with `invert` 1 minus it, to the mask so far.
    Shape { source: MaskSource, invert: bool, combine: Combine },
    /// Runs on the mask so far as on an opaque grey picture. Not `ClampAlpha`. Of a value per
    /// channel the red one counts.
    Filter(Op),
}

/// How a shape `s` joins a mask `m`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combine {
    /// `m * s`
    Intersect,
    /// `m + s - m * s`
    Add,
    /// `m * (1 - s)`
    Subtract,
    /// `m + s - 2 * m * s`
    Exclude,
}

/// Values for a mask. All but `Painted` follow a picture with straight colour `c` and alpha `a`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MaskSource {
    /// Tiles from `PlaneId::Mask(layer, id)`, and `outside` where there is none.
    /// Placed as `Content::Pixels` are.
    Painted { id: u32, offset: [i32; 2], transform: Option<Transform>, outside: f32 },
    /// `a * band(brightness(c))`
    Brightness { of: Input, band: Band },
    /// `a * near(hue) * min(16 * chroma, 1)`, the hue in turns, on colours clamped to 0..=1. `near`
    /// is 1 up to `width / 2` from `center`, then falls to 0 over `softness`.
    Hue { of: Input, center: f32, width: f32, softness: f32 },
    /// `band(|v - mean(v)|)` with `v = a * brightness(c)` and the mean of a box blur.
    Detail { of: Input, radius: u32, band: Band },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// What the layer composites onto. For a clipped layer, what it is clipped to.
    Below,
    /// The layer with what is clipped to it, before the mask. An adjustment's result. Not for
    /// pass-through groups.
    Own,
}

/// 0 up to `rise[0]`, 1 from `rise[1]` to `fall[0]`, 0 from `fall[1]`, straight lines between. Ends
/// that are the same number include it, give or take [`TIP`]. In order, 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub rise: [f32; 2],
    pub fall: [f32; 2],
}

impl Band {
    pub(crate) fn numbers(&self) -> vec4f {
        vec4f(self.rise[0], self.rise[1], self.fall[0], self.fall[1])
    }
}

/// `band(channel)`; for `Below` under a layer that is not clipped, `1 - a * (1 - band(channel))`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlendRange {
    pub of: Input,
    pub channel: Channel,
    pub band: Band,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// `0.3 r + 0.59 g + 0.11 b`
    Brightness,
    Red,
    Green,
    Blue,
}

/// How a colour `s` mixes with the colour `b` below. The first 16 are the W3C formulas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    /// 1 where `b >= 1 - TIP`, whatever `s` is.
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// `b + s`
    LinearDodge,
    /// `max(b + s - 1, 0)`
    LinearBurn,
    /// `max(b - s, 0)`
    Subtract,
    /// `min(b / s, 1)`; for `s = 0`, 0 where `b = 0` and 1 elsewhere.
    Divide,
    /// `Normal`, but a pixel shows whole where its alpha, mask and opacity multiplied are over a
    /// fixed random number, and not at all elsewhere. With `Composite::Over` only. Previews show
    /// the average.
    Dissolve,
    /// The darker of the two by brightness, `b` if they are within [`TIP`].
    DarkerColor,
    /// The lighter of the two by brightness, `b` if they are within [`TIP`].
    LighterColor,
    /// `ColorBurn` with `2 s` up to `s = 0.5`, then `ColorDodge` with `2 s - 1`.
    VividLight,
    /// `b + 2 s - 1`, clamped
    LinearLight,
    /// `min(b, 2 s)` up to `s = 0.5`, then `max(b, 2 s - 1)`.
    PinLight,
    /// 1 where `b + s >= 1 - TIP`, else 0.
    HardMix,
}

/// The W3C operators, named from the layer's side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Composite {
    Over,
    /// destination-over
    Behind,
    Copy,
    In,
    /// destination-in
    BelowIn,
    Out,
    /// destination-out
    BelowOut,
    Atop,
    /// destination-atop
    BelowAtop,
    Xor,
    Lighter,
}

impl Composite {
    /// Whether it changes what is below even where the layer has no pixels.
    pub(crate) fn clears(self) -> bool {
        matches!(self, Composite::Copy | Composite::In | Composite::BelowIn | Composite::Out | Composite::BelowAtop)
    }
}

impl Op {
    /// How many full-size pixels away it reads, in a preview of any size.
    pub(crate) fn reach(&self) -> u32 {
        match self {
            Op::BoxBlur { radius } => blur_spread(*radius),
            _ => 0,
        }
    }
}

impl MaskSource {
    pub(crate) fn input(&self) -> Option<Input> {
        match self {
            MaskSource::Painted { .. } => None,
            MaskSource::Brightness { of, .. } | MaskSource::Hue { of, .. } | MaskSource::Detail { of, .. } => Some(*of),
        }
    }
}

impl MaskStep {
    pub(crate) fn reach(&self) -> u32 {
        match self {
            MaskStep::Shape { source: MaskSource::Detail { radius, .. }, .. } => blur_spread(*radius),
            MaskStep::Shape { .. } => 0,
            MaskStep::Filter(op) => op.reach(),
        }
    }
}

/// Every plane the layers have, those in groups and clipped ones included.
pub(crate) fn planes(layers: &[Layer]) -> Vec<(PlaneId, Placed)> {
    let mut out = vec![];
    for layer in layers {
        match &layer.content {
            Content::Pixels { offset, transform, repeat } => {
                let placed = Placed { offset: *offset, outside: 0.0, transform: *transform, repeat: *repeat };
                out.push((PlaneId::Pixels(layer.id), placed));
            }
            Content::Group { layers, .. } => out.extend(planes(layers)),
            Content::Fill(_) | Content::Adjustment(_) => {}
        }
        for step in &layer.mask {
            if let MaskStep::Shape { source: MaskSource::Painted { id, offset, transform, outside }, .. } = *step {
                out.push((PlaneId::Mask(layer.id, id), Placed { offset, outside, transform, repeat: None }));
            }
        }
        out.extend(planes(&layer.clipped));
    }
    out
}
