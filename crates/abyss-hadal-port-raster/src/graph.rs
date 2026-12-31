// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The layer graph: a document's desired state, without its pixels. How it composites is in
//! `docs/design-raster-port.md`, "Compositing".

use crate::Plane;
use port_harness::PortError;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const MAX_LAYERS: usize = 8192;
/// Groups inside groups.
pub const MAX_NESTING: usize = 32;
/// How far a layer or mask can be moved either way, and how far its tiles can reach from its own
/// origin. Keeps every sum of the two far from overflow.
pub const MAX_OFFSET: i32 = 1 << 23;
pub const MAX_BLUR_RADIUS: u32 = 500;
pub const MAX_MASK_STEPS: usize = 32;
pub const MAX_BLEND_RANGES: usize = 8;
/// Operations and masks in one document that read past the pixel they write. Each can need the
/// result of the one below it on a wider area, so an engine's work nests this deep.
pub const MAX_SPREADING: usize = 256;
/// Steps where a rounding error could tip a pixel to the other side give way by this much: half a
/// `U16` step, far more than `f32` arithmetic is off.
pub const TIP: f32 = 1.0 / 131_072.0;

/// Picked by the host; unique in its document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Schema)]
pub struct LayerId(pub u64);

/// Every layer, bottom to top among those with the same `parent`. A flat list, so moving a group
/// moves no children, and where a group stands relative to its own children means nothing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Schema)]
pub struct Graph {
    pub layers: Vec<Layer>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Layer {
    pub id: LayerId,
    /// The group it is in. `None`: the document.
    pub parent: Option<LayerId>,
    pub content: Content,
    pub blend: BlendMode,
    /// Which parts of the layer and of what is below remain. Anything but `Over` needs a pixel
    /// layer, a fill or an isolated group that is not clipped.
    pub composite: Composite,
    /// Limits the layer to ranges of brightness or colour ("Blend If"). All of them count.
    pub blend_if: Vec<BlendRange>,
    /// 0 to 1.
    pub opacity: f32,
    pub visible: bool,
    /// Shows only where the layer it is clipped to has pixels: the nearest one below it, in the
    /// same group, that is not clipped itself.
    pub clip: bool,
    pub mask: Option<Mask>,
}

impl Layer {
    /// A visible, opaque, `Normal` layer in the document itself.
    pub fn new(id: LayerId, content: Content) -> Layer {
        Layer {
            id,
            parent: None,
            content,
            blend: BlendMode::Normal,
            composite: Composite::Over,
            blend_if: vec![],
            opacity: 1.0,
            visible: true,
            clip: false,
            mask: None,
        }
    }

    /// Where `plane` sits on the canvas. `None` if the layer has no such plane.
    pub fn offset(&self, plane: Plane) -> Option<[i32; 2]> {
        match (plane, &self.content) {
            (Plane::Pixels, Content::Pixels { offset, .. }) => Some(*offset),
            (Plane::Pixels, _) => None,
            (Plane::Mask(id), _) => self.mask.as_ref()?.painted().find(|p| p.id == id).map(|p| p.offset),
        }
    }

    /// The value of a painted mask where it has no tile. `None` for pixels, and if there is no such mask.
    pub fn outside(&self, plane: Plane) -> Option<f32> {
        match plane {
            Plane::Pixels => None,
            Plane::Mask(id) => self.mask.as_ref()?.painted().find(|p| p.id == id).map(|p| p.outside),
        }
    }

    /// Whether `plane` is transformed or repeats, so that it is not the canvas at another place.
    pub fn is_resampled(&self, plane: Plane) -> bool {
        match (plane, &self.content) {
            (Plane::Pixels, Content::Pixels { transform, repeat, .. }) => transform.is_some() || repeat.is_some(),
            (Plane::Pixels, _) => false,
            (Plane::Mask(id), _) => self.mask.iter().flat_map(Mask::painted).any(|p| p.id == id && p.transform.is_some()),
        }
    }

    /// The planes the layer has.
    pub fn planes(&self) -> impl Iterator<Item = Plane> {
        let pixels = matches!(self.content, Content::Pixels { .. }).then_some(Plane::Pixels);
        pixels.into_iter().chain(self.mask.iter().flat_map(Mask::painted).map(|p| Plane::Mask(p.id)))
    }

    /// Everything the adapter must declare to take this layer.
    pub fn capabilities(&self) -> Vec<&'static str> {
        let mut needs: Vec<_> = self.blend.capability().into_iter().chain(self.composite.capability()).collect();
        if !self.blend_if.is_empty() {
            needs.push(BLEND_IF);
        }
        match &self.content {
            Content::Adjustment(op) => needs.push(op.capability()),
            Content::Pixels { transform, repeat, .. } => {
                needs.extend(transform.map(|_| TRANSFORM));
                needs.extend(repeat.map(|_| REPEAT));
            }
            Content::Fill(_) | Content::Group { .. } => {}
        }
        for step in self.mask.iter().flat_map(|m| &m.steps) {
            match step {
                MaskStep::Filter(op) => needs.extend([MASK_FILTER, op.capability()]),
                MaskStep::Shape(Shape { source: MaskSource::Painted(p), .. }) => needs.extend(p.transform.map(|_| TRANSFORM)),
                MaskStep::Shape(_) => needs.push(LIVE_MASK),
            }
        }
        needs
    }

    /// How many of its operations read past the pixel they write.
    pub fn spreading(&self) -> usize {
        let op = matches!(&self.content, Content::Adjustment(op) if op.reach() > 0);
        usize::from(op) + self.mask.iter().flat_map(|m| &m.steps).filter(|s| s.reach() > 0).count()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Content {
    /// Tiles the host writes with `WriteTile`. `transform` changes where their pixels go, then `offset`
    /// moves them on the canvas.
    ///
    /// With `repeat`, the pixels from the layer's origin to this width and height, 1 to
    /// [`MAX_OFFSET`], stand side by side everywhere, and the layer's other pixels do not show.
    Pixels { offset: [i32; 2], transform: Option<Transform>, repeat: Option<[u32; 2]> },
    /// One colour everywhere: straight RGBA, colours finite (past 0 to 1 only `F32` documents keep
    /// them), alpha 0 to 1.
    Fill([f32; 4]),
    /// Changes what is below it, in its own group if that is isolated.
    Adjustment(Op),
    /// Layers that name this one as their `parent`. Isolated: they composite on their own, and
    /// the result blends as one layer. Not isolated ("pass through"): they composite straight
    /// onto what is below the group, which must then be `Normal` and not clipped.
    Group { isolated: bool },
}

impl Content {
    /// Pixels that are only moved.
    pub const fn pixels(offset: [i32; 2]) -> Content {
        Content::Pixels { offset, transform: None, repeat: None }
    }
}

/// Where the pixels of a layer or a painted mask go: scaled, turned, mirrored, slanted or in
/// perspective. The tiles stay as they are, so changing it again costs no quality.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Transform {
    /// Rows of a 3 x 3 matrix that takes (x, y, 1) to (x', y', w), and the point to
    /// (x' / w, y' / w). Positions count from the plane's origin, where pixel (0, 0) covers 0 to 1
    /// both ways. What gets a `w` of 0 or less does not show.
    ///
    /// It needs an inverse, and no number past [`MAX_MATRIX`].
    pub matrix: [[f64; 3]; 3],
    pub sampling: Sampling,
}

/// The largest number in a [`Transform`].
pub const MAX_MATRIX: f64 = 1e9;

/// How a canvas pixel is made from the pixels around the place it shows, with premultiplied alpha.
///
/// With (u, v) the place of the canvas pixel's middle in the plane, `Linear` and `Cubic` give each
/// pixel the weight `k((x + 0.5 - u) / a) * k((y + 0.5 - v) / b)` and divide by the sum of all. `a` and
/// `b` say how far a step on the canvas goes in the plane, along x and y: the root of the sum of the
/// squares of the derivatives of u, or of v, by the canvas's x and y; at least 1. So a picture that
/// shrinks is averaged, not picked from. Where the smaller of the two is 2 or more, or the larger 8 or
/// more, an engine may read smaller copies instead, and need only come close.
///
/// Where nothing was painted, pixels are transparent, and a mask has its `outside`. Alpha and masks
/// are clamped to 0..=1 after, and so are straight colours except in `F32`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub enum Sampling {
    /// The pixel that has (u, v) in it, for hard edges. A place up to 1/1024 under the border of two
    /// counts as the later one's. It averages only through smaller copies.
    Nearest,
    /// `k(t) = max(1 - |t|, 0)`
    Linear,
    /// Keys' cubic, a = -1/2: `1.5 |t|^3 - 2.5 |t|^2 + 1` up to 1, then
    /// `-0.5 |t|^3 + 2.5 |t|^2 - 4 |t| + 2` up to 2. Sharper than `Linear`; can overshoot at edges.
    Cubic,
}

impl Sampling {
    pub const ALL: [Sampling; 3] = [Sampling::Nearest, Sampling::Linear, Sampling::Cubic];
}

impl Transform {
    fn check(&self) -> Result<(), String> {
        let m = self.matrix;
        if !m.iter().flatten().all(|v| v.abs() <= MAX_MATRIX) {
            return Err(format!("a transform has a number past {MAX_MATRIX}: {m:?}"));
        }
        // By rounding, a matrix without an inverse can still seem to have one, but then it does not undo it.
        let undone = self.inverse().is_some_and(|n| {
            let cell = |i: usize, j: usize| (0..3).map(|k| n[i][k] * m[k][j]).sum::<f64>();
            (0..9).all(|c| (cell(c / 3, c % 3) - f64::from(u8::from(c / 3 == c % 3))).abs() < 1e-6)
        });
        if undone { Ok(()) } else { Err(format!("a transform has no inverse: {m:?}")) }
    }

    /// The matrix that undoes this one.
    pub fn inverse(&self) -> Option<[[f64; 3]; 3]> {
        let m = self.matrix;
        let minor = |i: usize, j: usize| {
            let ([a, b], [c, d]) = ([(i + 1) % 3, (i + 2) % 3], [(j + 1) % 3, (j + 2) % 3]);
            m[a][c] * m[b][d] - m[a][d] * m[b][c]
        };
        let by = 1.0 / (0..3).map(|j| m[0][j] * minor(0, j)).sum::<f64>();
        let out: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| minor(j, i) * by));
        out.iter().flatten().all(|v| v.is_finite()).then_some(out)
    }
}

/// The adapter must declare it to take a layer or a mask with a `transform`.
pub const TRANSFORM: &str = "raster.transform";
/// The adapter must declare it to take a layer with a `repeat`.
pub const REPEAT: &str = "raster.repeat";
/// The adapter must declare it to take a layer with `blend_if`.
pub const BLEND_IF: &str = "raster.blend-if";
/// The adapter must declare it to take a mask made from the picture.
pub const LIVE_MASK: &str = "raster.mask.live";
/// The adapter must declare it to take a mask with an operation in it, and the operation too.
pub const MASK_FILTER: &str = "raster.mask.filter";

/// Where a layer shows. Starts as 1 everywhere, then each step changes it in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Mask {
    /// Off: the layer shows as if it had no mask. The tiles stay.
    pub enabled: bool,
    pub steps: Vec<MaskStep>,
}

impl Mask {
    /// The plain mask: one plane of tiles (`Plane::Mask(0)`), and `outside` where it has none.
    pub fn plain(offset: [i32; 2], outside: f32) -> Mask {
        let source = MaskSource::Painted(Painted { id: 0, offset, transform: None, outside });
        Mask { enabled: true, steps: vec![MaskStep::Shape(Shape { source, invert: false, combine: Combine::Intersect })] }
    }

    fn painted(&self) -> impl Iterator<Item = &Painted> {
        self.steps.iter().filter_map(|s| match s {
            MaskStep::Shape(Shape { source: MaskSource::Painted(p), .. }) => Some(p),
            _ => None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum MaskStep {
    /// Combines another shape with the mask so far.
    Shape(Shape),
    /// Runs an operation on the mask so far, as if it were an opaque grey picture the size of the
    /// canvas. The result is clamped to 0..=1. `ClampAlpha` has no meaning here and is refused; of
    /// an operation with a value per channel, the red one counts.
    Filter(Op),
}

impl MaskStep {
    /// How many pixels away it reads.
    pub const fn reach(&self) -> u32 {
        match self {
            MaskStep::Filter(op) => op.reach(),
            MaskStep::Shape(Shape { source: MaskSource::Detail { radius, .. }, .. }) => *radius,
            MaskStep::Shape(_) => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Shape {
    pub source: MaskSource,
    /// Uses `1 - shape`.
    pub invert: bool,
    pub combine: Combine,
}

/// How a shape `s` joins the mask `m` so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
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

/// Where a mask's values come from. All but `Painted` are live: they follow the picture `of` which
/// they are made. There, `c` is a pixel's straight colour, `a` its alpha, and brightness is
/// `0.3 r + 0.59 g + 0.11 b`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum MaskSource {
    Painted(Painted),
    /// `a * band(brightness(c))`
    Brightness {
        of: MaskInput,
        band: Band,
    },
    /// `a * near(hue) * min(16 * chroma, 1)`, so greys, which have no hue, stay out. Chroma is the
    /// largest channel minus the smallest, and hue is HSV's, in turns: red 0, green 1/3, blue 2/3.
    /// `near` is 1 up to `width / 2` from `center` round the circle, then falls to 0 over
    /// `softness`. Colours are clamped to 0..=1 first. `center` 0 to 1, the others 0 to 0.5.
    Hue {
        of: MaskInput,
        center: f32,
        width: f32,
        softness: f32,
    },
    /// `band(|v - mean(v)|)` with `v = a * brightness(c)` and the mean that of [`Op::BoxBlur`]:
    /// high at edges and in fine texture. Radius 1 to [`MAX_BLUR_RADIUS`].
    Detail {
        of: MaskInput,
        radius: u32,
        band: Band,
    },
}

/// Tiles the host writes with `WriteTile` to `Plane::Mask(id)`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Painted {
    /// Unique in its mask.
    pub id: u32,
    pub offset: [i32; 2],
    /// As in [`Content::Pixels`].
    pub transform: Option<Transform>,
    /// The value where it has no tile, 0 to 1.
    pub outside: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum MaskInput {
    /// What the layer composites onto. For a clipped layer, the layer it is clipped to as changed
    /// so far.
    Below,
    /// The layer itself, with what is clipped to it, before this mask. For an adjustment, what it
    /// makes of the picture below. A pass-through group has none.
    Own,
}

/// A range of values with soft ends: 0 up to `rise[0]`, 1 from `rise[1]` to `fall[0]`, 0 from
/// `fall[1]`, straight lines between. Equal numbers make a hard end that includes the value itself,
/// give or take [`TIP`]. The four rise from 0 to 1 in this order. Values are clamped to 0..=1 first.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Band {
    pub rise: [f32; 2],
    pub fall: [f32; 2],
}

impl Band {
    pub const ALL: Band = Band { rise: [0.0; 2], fall: [1.0; 2] };

    fn check(&self) -> Result<(), String> {
        let [a, b, c, d] = [self.rise[0], self.rise[1], self.fall[0], self.fall[1]];
        if 0.0 <= a && a <= b && b <= c && c <= d && d <= 1.0 { Ok(()) } else { Err(format!("{self:?} is not in order from 0 to 1")) }
    }
}

/// Multiplies a layer's opacity by `band(channel)` of a colour.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct BlendRange {
    /// The colour looked at. Under a layer that is not clipped, `Below` counts only as far as there
    /// is something: the factor is `1 - a * (1 - band)` for alpha `a`.
    pub of: MaskInput,
    pub channel: Channel,
    pub band: Band,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Channel {
    /// `0.3 r + 0.59 g + 0.11 b`
    Brightness,
    Red,
    Green,
    Blue,
}

/// An operation an adjustment layer runs. More arrive with the filter batches
/// (`docs/raster-engine.md`). Parameters out of the stated range are refused, never clamped.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Op {
    /// `1 - c` for each colour channel.
    Invert,
    /// Each colour channel: `x = clamp((c - in_black) / (in_white - in_black), 0, 1)`, then
    /// `out_black + x^(1 / gamma) * (out_white - out_black)`. `in_black < in_white`,
    /// `gamma` 0.01 to 100, the outputs 0 to 1 in either order.
    Levels { in_black: f32, in_white: f32, gamma: f32, out_black: f32, out_white: f32 },
    /// The mean of the `2 * radius + 1` square around each pixel, with premultiplied alpha. Past
    /// the canvas edge the nearest canvas pixel repeats. Radius 1 to [`MAX_BLUR_RADIUS`].
    BoxBlur { radius: u32 },
    /// Each colour channel: `(c * slope + offset) ^ power`, the ASC CDL formula. Unless `power` is 1
    /// the base is clamped to 0 or more. All finite, `slope` 0 or more, `power` 0.01 to 100.
    SlopeOffsetPower { slope: [f32; 3], offset: [f32; 3], power: [f32; 3] },
    /// Alpha clamped to `low..=high`, straight colour kept (black where alpha was 0).
    /// `0 <= low <= high <= 1`. Changes nothing on a clipped layer, which never changes alpha.
    ClampAlpha { low: f32, high: f32 },
}

impl Op {
    /// What the adapter must declare to run it.
    pub const fn capability(&self) -> &'static str {
        match self {
            Op::Invert => "raster.op.invert",
            Op::Levels { .. } => "raster.op.levels",
            Op::BoxBlur { .. } => "raster.op.box-blur",
            Op::SlopeOffsetPower { .. } => "raster.op.slope-offset-power",
            Op::ClampAlpha { .. } => "raster.op.clamp-alpha",
        }
    }

    /// How many pixels away it reads: how far it spreads a change below it, and how far past a
    /// tile it needs its input.
    pub const fn reach(&self) -> u32 {
        match self {
            Op::Invert | Op::Levels { .. } | Op::SlopeOffsetPower { .. } | Op::ClampAlpha { .. } => 0,
            Op::BoxBlur { radius } => *radius,
        }
    }

    fn check(&self) -> Result<(), String> {
        let ok = match *self {
            Op::Invert => true,
            Op::Levels { in_black, in_white, gamma, out_black, out_white } => {
                in_black.is_finite()
                    && in_white.is_finite()
                    && in_black < in_white
                    && (0.01..=100.0).contains(&gamma)
                    && (0.0..=1.0).contains(&out_black)
                    && (0.0..=1.0).contains(&out_white)
            }
            Op::BoxBlur { radius } => (1..=MAX_BLUR_RADIUS).contains(&radius),
            Op::SlopeOffsetPower { slope, offset, power } => {
                slope.iter().all(|v| v.is_finite() && *v >= 0.0)
                    && offset.iter().all(|v| v.is_finite())
                    && power.iter().all(|v| (0.01..=100.0).contains(v))
            }
            Op::ClampAlpha { low, high } => 0.0 <= low && low <= high && high <= 1.0,
        };
        if ok { Ok(()) } else { Err(format!("a parameter is out of range: {self:?}")) }
    }
}

/// How a layer's colour `s` mixes with the colour `b` below it. The W3C Compositing Level 1
/// formulas, up to `Luminosity`; it does not have the others. `lum` is its `Lum`.
///
/// `F32` documents can hold colours outside 0 to 1. [`BlendMode::keeps_range`] says which modes
/// use them as they are; the others clamp both colours to 0..=1 first. In `U8` and `U16`
/// documents every result is clamped to 0..=1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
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
    /// `Normal`, but each pixel shows whole or not at all, at random: whole where its alpha, mask
    /// and opacity multiplied are over [`dissolve_threshold`]. Needs `Composite::Over`. Previews
    /// may show the average instead.
    Dissolve,
    /// The colour with the lower `lum`, whole; `b` if they are within [`TIP`].
    DarkerColor,
    /// The colour with the higher `lum`, whole; `b` if they are within [`TIP`].
    LighterColor,
    /// `ColorBurn` with `2 s` up to `s = 0.5`, then `ColorDodge` with `2 s - 1`.
    VividLight,
    /// `b + 2 s - 1`, clamped to 0..=1.
    LinearLight,
    /// `min(b, 2 s)` up to `s = 0.5`, then `max(b, 2 s - 1)`.
    PinLight,
    /// 1 where `b + s >= 1 - TIP`, else 0.
    HardMix,
}

impl BlendMode {
    pub const ALL: [BlendMode; 27] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::LinearDodge,
        BlendMode::LinearBurn,
        BlendMode::Subtract,
        BlendMode::Divide,
        BlendMode::Dissolve,
        BlendMode::DarkerColor,
        BlendMode::LighterColor,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
    ];

    /// What the adapter must declare to use it. `Normal` always works.
    pub const fn capability(self) -> Option<&'static str> {
        Some(match self {
            BlendMode::Normal => return None,
            BlendMode::Multiply => "raster.blend.multiply",
            BlendMode::Screen => "raster.blend.screen",
            BlendMode::Overlay => "raster.blend.overlay",
            BlendMode::Darken => "raster.blend.darken",
            BlendMode::Lighten => "raster.blend.lighten",
            BlendMode::ColorDodge => "raster.blend.color-dodge",
            BlendMode::ColorBurn => "raster.blend.color-burn",
            BlendMode::HardLight => "raster.blend.hard-light",
            BlendMode::SoftLight => "raster.blend.soft-light",
            BlendMode::Difference => "raster.blend.difference",
            BlendMode::Exclusion => "raster.blend.exclusion",
            BlendMode::Hue => "raster.blend.hue",
            BlendMode::Saturation => "raster.blend.saturation",
            BlendMode::Color => "raster.blend.color",
            BlendMode::Luminosity => "raster.blend.luminosity",
            BlendMode::LinearDodge => "raster.blend.linear-dodge",
            BlendMode::LinearBurn => "raster.blend.linear-burn",
            BlendMode::Subtract => "raster.blend.subtract",
            BlendMode::Divide => "raster.blend.divide",
            BlendMode::Dissolve => "raster.blend.dissolve",
            BlendMode::DarkerColor => "raster.blend.darker-color",
            BlendMode::LighterColor => "raster.blend.lighter-color",
            BlendMode::VividLight => "raster.blend.vivid-light",
            BlendMode::LinearLight => "raster.blend.linear-light",
            BlendMode::PinLight => "raster.blend.pin-light",
            BlendMode::HardMix => "raster.blend.hard-mix",
        })
    }

    /// Whether colours outside 0 to 1 pass through it in an `F32` document.
    pub const fn keeps_range(self) -> bool {
        matches!(
            self,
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
}

/// The alpha a `Dissolve` layer needs to show at canvas pixel (x, y), between 0 and 1. The same on
/// every engine and device, so a recipe replays the same.
pub fn dissolve_threshold(layer: LayerId, x: u32, y: u32) -> f32 {
    let mut h = (layer.0 as u32 ^ (layer.0 >> 32) as u32).wrapping_mul(0x9E37_79B1);
    for v in [x, y] {
        // The finaliser of MurmurHash3, which is in the public domain.
        h ^= v;
        h = (h ^ (h >> 16)).wrapping_mul(0x85EB_CA6B);
        h = (h ^ (h >> 13)).wrapping_mul(0xC2B2_AE35);
        h ^= h >> 16;
    }
    ((h >> 16) as f32 + 0.5) / 65536.0
}

/// The operators of W3C Compositing Level 1. With `as` the layer's alpha, `ab` that below, and `Cs`
/// the layer's colour after the blend formula, the result is `as * Fa * Cs + ab * Fb * Cb` with
/// alpha `as * Fa + ab * Fb`.
///
/// Left out are its `clear` and `destination`, which a hidden layer or an emptied one gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub enum Composite {
    /// `Fa = 1`, `Fb = 1 - as`
    Over,
    /// `Fa = 1 - ab`, `Fb = 1`: the layer goes behind what is below.
    Behind,
    /// `Fa = 1`, `Fb = 0`: the layer replaces what is below.
    Copy,
    /// `Fa = ab`, `Fb = 0`
    In,
    /// `Fa = 0`, `Fb = as`: the layer cuts out what is below.
    BelowIn,
    /// `Fa = 1 - ab`, `Fb = 0`
    Out,
    /// `Fa = 0`, `Fb = 1 - as`: the layer erases what is below.
    BelowOut,
    /// `Fa = ab`, `Fb = 1 - as`
    Atop,
    /// `Fa = 1 - ab`, `Fb = as`
    BelowAtop,
    /// `Fa = 1 - ab`, `Fb = 1 - as`
    Xor,
    /// `Fa = Fb = 1`, alpha at most 1. Colours multiplied by alpha are clamped to 1 too, except in
    /// `F32` documents.
    Lighter,
}

impl Composite {
    pub const ALL: [Composite; 11] = [
        Composite::Over,
        Composite::Behind,
        Composite::Copy,
        Composite::In,
        Composite::BelowIn,
        Composite::Out,
        Composite::BelowOut,
        Composite::Atop,
        Composite::BelowAtop,
        Composite::Xor,
        Composite::Lighter,
    ];

    /// What the adapter must declare to use it. `Over` always works.
    pub const fn capability(self) -> Option<&'static str> {
        Some(match self {
            Composite::Over => return None,
            Composite::Behind => "raster.composite.behind",
            Composite::Copy => "raster.composite.copy",
            Composite::In => "raster.composite.in",
            Composite::BelowIn => "raster.composite.below-in",
            Composite::Out => "raster.composite.out",
            Composite::BelowOut => "raster.composite.below-out",
            Composite::Atop => "raster.composite.atop",
            Composite::BelowAtop => "raster.composite.below-atop",
            Composite::Xor => "raster.composite.xor",
            Composite::Lighter => "raster.composite.lighter",
        })
    }

    /// Whether it changes what is below even where the layer has no pixels.
    pub const fn clears(self) -> bool {
        matches!(self, Composite::Copy | Composite::In | Composite::BelowIn | Composite::Out | Composite::BelowAtop)
    }
}

/// One edit. Each states its result and not a difference, so applying it twice is harmless.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum GraphDelta {
    /// Replaces the layer with the same id, where it stands. For every property change.
    Set(Layer),
    /// Puts the layer in the list right before `before` (so under it, among siblings), or last
    /// (on top). A layer with the same id moves there: this adds, reorders and regroups.
    Place { layer: Layer, before: Option<LayerId> },
    /// Takes out the layer and everything inside it. One that is not there is fine.
    Remove(LayerId),
}

fn invalid(m: String) -> PortError {
    PortError::InvalidRequest(m)
}

impl Graph {
    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    /// The layers directly in `parent`, bottom to top.
    pub fn children(&self, parent: Option<LayerId>) -> impl Iterator<Item = &Layer> {
        self.layers.iter().filter(move |l| l.parent == parent)
    }

    /// Whether the graph has a place for tiles of `plane` on `layer`.
    pub fn has_plane(&self, layer: LayerId, plane: Plane) -> bool {
        self.layer(layer).is_some_and(|l| l.offset(plane).is_some())
    }

    /// The graph after `deltas`, checked. `self` is what remains if they are refused.
    pub fn applied(&self, deltas: &[GraphDelta]) -> Result<Graph, PortError> {
        let mut layers = self.layers.clone();
        for delta in deltas {
            match delta {
                GraphDelta::Set(layer) => {
                    let at = layers.iter().position(|l| l.id == layer.id);
                    layers[at.ok_or_else(|| invalid(format!("cannot set {:?}: no such layer", layer.id)))?] = layer.clone();
                }
                GraphDelta::Place { layer, before } => {
                    layers.retain(|l| l.id != layer.id);
                    let at = match before {
                        None => layers.len(),
                        Some(b) => {
                            let at = layers.iter().position(|l| l.id == *b);
                            at.ok_or_else(|| invalid(format!("cannot place {:?} before {b:?}: no such layer", layer.id)))?
                        }
                    };
                    layers.insert(at, layer.clone());
                }
                GraphDelta::Remove(id) => {
                    let mut gone = HashSet::from([*id]);
                    // A child can stand before its group in the list, so repeat until nothing is added.
                    while layers.iter().any(|l| l.parent.is_some_and(|p| gone.contains(&p)) && gone.insert(l.id)) {}
                    layers.retain(|l| !gone.contains(&l.id));
                }
            }
        }
        let next = Graph { layers };
        next.validate()?;
        Ok(next)
    }

    /// The checks both sides make on a whole graph.
    pub fn validate(&self) -> Result<(), PortError> {
        if self.layers.len() > MAX_LAYERS {
            return Err(PortError::ResourceLimit(format!("{} layers, the limit is {MAX_LAYERS}", self.layers.len())));
        }
        let by_id: HashMap<LayerId, &Layer> = self.layers.iter().map(|l| (l.id, l)).collect();
        if by_id.len() != self.layers.len() {
            return Err(invalid("two layers have the same id".into()));
        }
        let spreading: usize = self.layers.iter().map(Layer::spreading).sum();
        if spreading > MAX_SPREADING {
            return Err(PortError::ResourceLimit(format!("{spreading} operations that read past a pixel, the limit is {MAX_SPREADING}")));
        }
        // The last layer that is not clipped, per group: what a clipped one above it clips to.
        let mut base: HashMap<Option<LayerId>, &Layer> = HashMap::new();
        for layer in &self.layers {
            let refuse = |m: &str| Err(invalid(format!("{:?}: {m}", layer.id)));
            if let Err(m) = check_values(layer) {
                return refuse(&m);
            }
            let (mut parent, mut depth) = (layer.parent, 0);
            while let Some(id) = parent {
                match by_id.get(&id) {
                    Some(Layer { content: Content::Group { .. }, parent: up, .. }) => parent = *up,
                    Some(_) => return refuse("its parent is not a group"),
                    None => return refuse("its parent does not exist"),
                }
                depth += 1;
                // Also ends a cycle of groups.
                if depth > MAX_NESTING {
                    return refuse("groups are nested too deep, or in a circle");
                }
            }
            if layer.content == (Content::Group { isolated: false })
                && (layer.clip || layer.blend != BlendMode::Normal || !layer.blend_if.is_empty() || looks_at_own(layer))
            {
                return refuse("a pass-through group must be Normal and not clipped, and has no pixels of its own to look at");
            }
            let has_pixels = matches!(layer.content, Content::Pixels { .. } | Content::Fill(_) | Content::Group { isolated: true });
            if layer.composite != Composite::Over && (!has_pixels || layer.clip || layer.blend == BlendMode::Dissolve) {
                return refuse("only Composite::Over works on adjustments, pass-through groups, clipped layers and Dissolve");
            }
            if !layer.clip {
                base.insert(layer.parent, layer);
            } else {
                match base.get(&layer.parent).map(|b| &b.content) {
                    Some(Content::Pixels { .. } | Content::Fill(_) | Content::Group { isolated: true }) => {}
                    Some(_) => return refuse("it is clipped to a layer without pixels of its own"),
                    None => return refuse("it is clipped, with nothing below it"),
                }
            }
        }
        Ok(())
    }
}

/// Whether its mask is made from the layer itself.
fn looks_at_own(layer: &Layer) -> bool {
    layer.mask.iter().flat_map(|m| &m.steps).any(|s| match s {
        MaskStep::Shape(shape) => match shape.source {
            MaskSource::Painted(_) => false,
            MaskSource::Brightness { of, .. } | MaskSource::Hue { of, .. } | MaskSource::Detail { of, .. } => of == MaskInput::Own,
        },
        MaskStep::Filter(_) => false,
    })
}

fn check_values(layer: &Layer) -> Result<(), String> {
    check_unit("opacity", layer.opacity)?;
    match &layer.content {
        Content::Adjustment(op) => op.check()?,
        Content::Fill([r, g, b, a]) => {
            check_unit("fill alpha", *a)?;
            if ![r, g, b].into_iter().all(|v| v.is_finite()) {
                return Err("a fill colour is not a number".into());
            }
        }
        Content::Pixels { transform, repeat, .. } => {
            transform.iter().try_for_each(Transform::check)?;
            if repeat.iter().flatten().any(|len| !(1..=MAX_OFFSET.unsigned_abs()).contains(len)) {
                return Err(format!("a repeat of {repeat:?} pixels is out of range"));
            }
        }
        Content::Group { .. } => {}
    }
    if layer.blend_if.len() > MAX_BLEND_RANGES {
        return Err(format!("{} blend ranges, the limit is {MAX_BLEND_RANGES}", layer.blend_if.len()));
    }
    layer.blend_if.iter().try_for_each(|r| r.band.check())?;
    if let Some(mask) = &layer.mask {
        check_mask(mask)?;
    }
    for plane in layer.planes() {
        if let Some(offset) = layer.offset(plane)
            && offset.iter().any(|v| v.unsigned_abs() > MAX_OFFSET.unsigned_abs())
        {
            return Err(format!("offset {offset:?} is past {MAX_OFFSET}"));
        }
    }
    Ok(())
}

fn check_unit(what: &str, v: f32) -> Result<(), String> {
    if (0.0..=1.0).contains(&v) { Ok(()) } else { Err(format!("{what} {v} is not in 0..=1")) }
}

fn check_mask(mask: &Mask) -> Result<(), String> {
    if mask.steps.len() > MAX_MASK_STEPS {
        return Err(format!("a mask with {} steps, the limit is {MAX_MASK_STEPS}", mask.steps.len()));
    }
    let mut ids = HashSet::new();
    for step in &mask.steps {
        match step {
            MaskStep::Filter(Op::ClampAlpha { .. }) => return Err("a mask has no alpha to clamp".into()),
            MaskStep::Filter(op) => op.check()?,
            MaskStep::Shape(shape) => match shape.source {
                MaskSource::Painted(Painted { id, transform, outside, .. }) => {
                    check_unit("mask value", outside)?;
                    transform.iter().try_for_each(Transform::check)?;
                    if !ids.insert(id) {
                        return Err(format!("two painted masks have the id {id}"));
                    }
                }
                MaskSource::Brightness { band, .. } => band.check()?,
                MaskSource::Hue { center, width, softness, .. } => {
                    check_unit("hue", center)?;
                    if !(0.0..=0.5).contains(&width) || !(0.0..=0.5).contains(&softness) {
                        return Err(format!("hue width {width} or softness {softness} is not in 0..=0.5"));
                    }
                }
                MaskSource::Detail { radius, band, .. } => {
                    band.check()?;
                    if !(1..=MAX_BLUR_RADIUS).contains(&radius) {
                        return Err(format!("detail radius {radius} is out of range"));
                    }
                }
            },
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(id: u64) -> Layer {
        Layer::new(LayerId(id), Content::pixels([0, 0]))
    }
    fn group(id: u64) -> Layer {
        Layer::new(LayerId(id), Content::Group { isolated: true })
    }
    fn within(parent: u64, layer: Layer) -> Layer {
        Layer { parent: Some(LayerId(parent)), ..layer }
    }
    fn clipped(layer: Layer) -> Layer {
        Layer { clip: true, ..layer }
    }
    fn place(layer: Layer, before: Option<u64>) -> GraphDelta {
        GraphDelta::Place { layer, before: before.map(LayerId) }
    }
    fn ids(g: &Graph) -> Vec<u64> {
        g.layers.iter().map(|l| l.id.0).collect()
    }
    fn refused(layers: Vec<Layer>) -> String {
        match (Graph { layers }).validate() {
            Err(PortError::InvalidRequest(m)) => m,
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn place_adds_moves_and_regroups() {
        let g = Graph::default().applied(&[place(pixels(1), None), place(pixels(2), None), place(pixels(3), Some(2))]).unwrap();
        assert_eq!(ids(&g), [1, 3, 2]);
        let moved = g.applied(&[place(pixels(1), None)]).unwrap();
        assert_eq!(ids(&moved), [3, 2, 1]);
        assert_eq!(moved.applied(&[place(pixels(1), None)]).unwrap(), moved, "twice is harmless");
        let grouped = g.applied(&[place(group(9), None), place(within(9, pixels(1)), None)]).unwrap();
        assert_eq!(grouped.children(Some(LayerId(9))).map(|l| l.id.0).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn remove_takes_the_whole_group() {
        let g = Graph { layers: vec![within(5, pixels(1)), within(6, group(5)), group(6), pixels(2)] };
        g.validate().unwrap();
        assert_eq!(ids(&g.applied(&[GraphDelta::Remove(LayerId(6))]).unwrap()), [2]);
        assert_eq!(g.applied(&[GraphDelta::Remove(LayerId(77))]).unwrap(), g);
    }

    #[test]
    fn only_the_result_of_a_list_is_checked() {
        let g = Graph { layers: vec![pixels(1), clipped(pixels(2))] };
        assert!(g.applied(&[GraphDelta::Remove(LayerId(1))]).is_err());
        let both = [GraphDelta::Remove(LayerId(1)), GraphDelta::Set(pixels(2))];
        assert_eq!(ids(&g.applied(&both).unwrap()), [2]);
    }

    #[test]
    fn broken_graphs_are_refused() {
        assert!(refused(vec![pixels(1), pixels(1)]).contains("same id"));
        assert!(refused(vec![within(9, pixels(1))]).contains("does not exist"));
        assert!(refused(vec![pixels(1), within(1, pixels(2))]).contains("not a group"));
        assert!(refused(vec![within(2, group(1)), within(1, group(2))]).contains("circle"));
        assert!(refused(vec![clipped(pixels(1))]).contains("nothing below"));
        let invert = Layer::new(LayerId(1), Content::Adjustment(Op::Invert));
        assert!(refused(vec![invert, clipped(pixels(2))]).contains("without pixels"));
        // Clipping never crosses into another group.
        assert!(refused(vec![pixels(1), group(2), within(2, clipped(pixels(3)))]).contains("nothing below"));
        let pass = Layer { blend: BlendMode::Multiply, ..Layer::new(LayerId(1), Content::Group { isolated: false }) };
        assert!(refused(vec![pass]).contains("pass-through"));
    }

    #[test]
    fn values_out_of_range_are_refused() {
        for opacity in [-0.1, 1.1, f32::NAN] {
            assert!(refused(vec![Layer { opacity, ..pixels(1) }]).contains("opacity"));
        }
        assert!(refused(vec![Layer::new(LayerId(1), Content::pixels([0, i32::MIN]))]).contains("offset"));
        for op in [
            Op::BoxBlur { radius: 0 },
            Op::BoxBlur { radius: MAX_BLUR_RADIUS + 1 },
            Op::Levels { in_black: 0.5, in_white: 0.5, gamma: 1.0, out_black: 0.0, out_white: 1.0 },
            Op::Levels { in_black: 0.0, in_white: 1.0, gamma: f32::NAN, out_black: 0.0, out_white: 1.0 },
            Op::SlopeOffsetPower { slope: [-1.0; 3], offset: [0.0; 3], power: [1.0; 3] },
            Op::SlopeOffsetPower { slope: [1.0; 3], offset: [f32::INFINITY; 3], power: [1.0; 3] },
            Op::ClampAlpha { low: 0.6, high: 0.5 },
        ] {
            assert!(refused(vec![Layer::new(LayerId(1), Content::Adjustment(op))]).contains("out of range"));
        }
    }

    #[test]
    fn transforms_need_an_inverse() {
        let placed = |matrix, repeat| {
            let transform = Some(Transform { matrix, sampling: Sampling::Linear });
            vec![Layer::new(LayerId(1), Content::Pixels { offset: [0, 0], transform, repeat })]
        };
        let turned = [[0.6, -0.8, 1e6], [0.8, 0.6, -40.5], [1e-4, 0.0, 1.0]];
        Graph { layers: placed(turned, Some([1, 700])) }.validate().unwrap();
        // Shrunk to a thousandth, which is small but not nothing.
        Graph { layers: placed([[1e-3, 0.0, 0.0], [0.0, 1e-3, 0.0], [0.0, 0.0, 1.0]], None) }.validate().unwrap();
        for flat in
            [[[1.0, 2.0, 0.0], [2.0, 4.0, 0.0], [0.0, 0.0, 1.0]], [[0.1, 0.3, 5.0], [0.2, 0.6, 7.0], [0.0, 0.0, 1.0]], [[0.0; 3]; 3]]
        {
            assert!(refused(placed(flat, None)).contains("no inverse"));
        }
        for bad in [f64::NAN, f64::INFINITY, 1e10] {
            assert!(refused(placed([[bad, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], None)).contains("past"));
        }
        for repeat in [[0, 5], [5, u32::MAX]] {
            assert!(refused(placed(turned, Some(repeat))).contains("repeat"));
        }
    }

    #[test]
    fn masks_and_ranges_are_checked() {
        let masked = |steps| Layer { mask: Some(Mask { enabled: true, steps }), ..pixels(1) };
        let shape = |source| MaskStep::Shape(Shape { source, invert: false, combine: Combine::Add });
        let painted = |id, outside| shape(MaskSource::Painted(Painted { id, offset: [0, 0], transform: None, outside }));
        let own = shape(MaskSource::Brightness { of: MaskInput::Own, band: Band::ALL });
        Graph { layers: vec![masked(vec![painted(0, 1.0), painted(1, 0.0), own, MaskStep::Filter(Op::Invert)])] }.validate().unwrap();
        assert!(refused(vec![masked(vec![painted(3, 1.0), painted(3, 0.0)])]).contains("the id 3"));
        assert!(refused(vec![masked(vec![painted(0, 1.5)])]).contains("mask value"));
        assert!(refused(vec![masked(vec![MaskStep::Filter(Op::ClampAlpha { low: 0.0, high: 1.0 })])]).contains("no alpha"));
        assert!(refused(vec![masked(vec![MaskStep::Filter(Op::Invert); MAX_MASK_STEPS + 1])]).contains("steps"));
        let hue = MaskSource::Hue { of: MaskInput::Own, center: 0.1, width: 0.6, softness: 0.0 };
        assert!(refused(vec![masked(vec![shape(hue)])]).contains("hue width"));
        let pass = Layer { content: Content::Group { isolated: false }, ..masked(vec![own]) };
        assert!(refused(vec![pass]).contains("of its own"));
        for (rise, fall) in [([0.5, 0.4], [1.0; 2]), ([0.0; 2], [0.5, 1.1]), ([0.0, f32::NAN], [1.0; 2]), ([0.0, 0.6], [0.5, 1.0])] {
            let blend_if = vec![BlendRange { of: MaskInput::Below, channel: Channel::Red, band: Band { rise, fall } }];
            assert!(refused(vec![Layer { blend_if, ..pixels(1) }]).contains("in order"));
        }
    }

    #[test]
    fn only_layers_with_pixels_take_other_composites() {
        let cut = |layer: Layer| Layer { composite: Composite::BelowIn, ..layer };
        Graph { layers: vec![pixels(1), cut(group(2))] }.validate().unwrap();
        for top in
            [clipped(pixels(2)), Layer::new(LayerId(2), Content::Adjustment(Op::Invert)), Layer { blend: BlendMode::Dissolve, ..pixels(2) }]
        {
            assert!(refused(vec![pixels(1), cut(top)]).contains("Composite::Over"));
        }
    }

    #[test]
    fn spreading_operations_have_a_limit() {
        let blurs = |n: usize| Graph {
            layers: (0..n as u64).map(|i| Layer::new(LayerId(i), Content::Adjustment(Op::BoxBlur { radius: 1 }))).collect(),
        };
        blurs(MAX_SPREADING).validate().unwrap();
        assert!(matches!(blurs(MAX_SPREADING + 1).validate(), Err(PortError::ResourceLimit(_))));
    }

    /// The numbers every engine has to repeat, on either device.
    #[test]
    fn dissolve_noise_is_fixed_and_even() {
        let all: Vec<f32> = (0..1u32 << 16).map(|i| dissolve_threshold(LayerId(7), i % 256, i / 256)).collect();
        assert!(all.iter().all(|t| *t > 0.0 && *t < 1.0));
        for tenth in 1..10 {
            let under = all.iter().filter(|t| **t < tenth as f32 / 10.0).count() as f32 / all.len() as f32;
            assert!((under - tenth as f32 / 10.0).abs() < 0.01, "{under} are under 0.{tenth}");
        }
        assert_ne!(dissolve_threshold(LayerId(7), 3, 4), dissolve_threshold(LayerId(8), 3, 4));
        assert_ne!(dissolve_threshold(LayerId(7), 3, 4), dissolve_threshold(LayerId(7), 4, 3));
    }

    #[test]
    fn nesting_has_a_limit() {
        let nested =
            |n: usize| Graph { layers: (0..n as u64).map(|i| Layer { parent: i.checked_sub(1).map(LayerId), ..group(i) }).collect() };
        nested(MAX_NESTING + 1).validate().unwrap();
        assert!(nested(MAX_NESTING + 2).validate().is_err());
    }

    #[test]
    fn capabilities_are_distinct() {
        let names: HashSet<_> = BlendMode::ALL.iter().map(|m| m.capability()).collect();
        assert_eq!(names.len(), BlendMode::ALL.len());
        let names: HashSet<_> = Composite::ALL.iter().map(|c| c.capability()).collect();
        assert_eq!(names.len(), Composite::ALL.len());
    }
}
