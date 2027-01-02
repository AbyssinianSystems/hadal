// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pixels in a file's colour space to 8-bit sRGB for display (ADR-043), or to another space and sample size to
//! work on.
//!
//! Build one [`ToSrgb`] or [`Convert`] per image, then call its `convert` for each tile, from any thread.
//! Pixels are RGBA with straight alpha, which is carried over. Colours outside sRGB are clipped.
//!
//! Colour data comes from untrusted files. [`ToSrgb::new`] returns [`Unusable`] for anything it
//! cannot use, a panic in the ICC parser included, so the caller can fall back to another space.

use moxcms::{
    Chromaticity, CicpColorPrimaries, CicpProfile, ColorPrimaries, ColorProfile, DataColorSpace, Layout, LocalizableString,
    MatrixCoefficients, ProfileClass, ProfileText, RenderingIntent, ToneReprCurve, TransferCharacteristics, TransformExecutor,
    TransformOptions,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// What the numbers in an image mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space<'a> {
    Srgb,
    /// Linear light with sRGB primaries.
    LinearSrgb,
    /// An ICC profile for RGB or grey.
    Icc(&'a [u8]),
    /// PNG `cICP`: primaries, transfer function, matrix, full range flag.
    Cicp([u8; 4]),
    /// PNG `gAMA` and `cHRM`: the file gamma, and white, red, green and blue x and y, each times
    /// 100,000. Without `chrm` the primaries are sRGB's.
    Gamma {
        gama: u32,
        chrm: Option<[u32; 8]>,
    },
}

/// `cICP` transfer functions for HDR, and how bright their signal's peak is against SDR white.
/// White is 203 nits (ITU-R BT.2408): PQ peaks at 10,000 nits, HLG at 1,000 on its nominal screen.
const PQ: (u8, f64) = (16, 10_000.0 / 203.0);
const HLG: (u8, f64) = (18, 1_000.0 / 203.0);

impl Space<'_> {
    /// A `cICP` HDR image (PQ or HLG). Everything brighter than SDR white is clipped.
    pub fn is_hdr(&self) -> bool {
        matches!(self, Space::Cicp([_, t, ..]) if [PQ.0, HLG.0].contains(t))
    }
}

/// How a sample is stored, in native byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    U8,
    U16,
    /// 0 to 1.
    F32,
}

impl Sample {
    const fn bytes(self) -> usize {
        match self {
            Sample::U8 => 1,
            Sample::U16 => 2,
            Sample::F32 => 4,
        }
    }
}

/// Why colour data cannot be used, for a message to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unusable(String);

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unusable {}

fn unusable(why: impl std::fmt::Display) -> Unusable {
    Unusable(why.to_string())
}

type Transform<T> = Arc<dyn TransformExecutor<T> + Send + Sync>;

enum How {
    /// Already sRGB: only the sample size changes.
    Srgb,
    Linear,
    U8(Transform<u8>),
    U16(Transform<u16>),
    F32(Transform<f32>),
}

/// A conversion to sRGB, ready for any number of tiles.
pub struct ToSrgb {
    sample: Sample,
    how: How,
}

impl std::fmt::Debug for ToSrgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToSrgb").field("sample", &self.sample).field("converts", &!self.is_srgb()).finish()
    }
}

impl ToSrgb {
    pub fn new(space: Space<'_>, sample: Sample) -> Result<ToSrgb, Unusable> {
        let how = match space {
            Space::Srgb => How::Srgb,
            Space::LinearSrgb => How::Linear,
            // The parser's own state is dropped with the panic.
            _ => catch_unwind(AssertUnwindSafe(|| build(space, sample))).unwrap_or_else(|_| Err(unusable("it broke the colour engine")))?,
        };
        Ok(ToSrgb { sample, how })
    }

    /// The pixels are sRGB as they are: the space is sRGB, or differs from it by no more than
    /// rounding, as the common sRGB profiles do.
    pub fn is_srgb(&self) -> bool {
        matches!(self.how, How::Srgb)
    }

    /// Converts whole RGBA pixels. `out` has one byte per sample of `pixels`.
    ///
    /// # Panics
    /// If the lengths do not match, or `pixels` is not whole pixels.
    pub fn convert(&self, pixels: &[u8], out: &mut [u8]) {
        assert!(pixels.len().is_multiple_of(4 * self.sample.bytes()) && out.len() * self.sample.bytes() == pixels.len(), "pixel lengths");
        // `new` ran each transform over sample pixels; only a wrong length can fail here.
        const RAN: &str = "lengths checked";
        match &self.how {
            How::Srgb => plain(self.sample, pixels, out),
            How::Linear => {
                let v = floats(self.sample, pixels);
                // Alpha is linear in both.
                out.iter_mut().zip(v).enumerate().for_each(|(i, (o, v))| *o = byte(if i % 4 == 3 { v } else { encode(v) }));
            }
            How::U8(t) => t.transform(pixels, out).expect(RAN),
            How::U16(t) => {
                let src: Vec<u16> = pixels.as_chunks().0.iter().map(|s| u16::from_ne_bytes(*s)).collect();
                let mut dst = vec![0; src.len()];
                t.transform(&src, &mut dst).expect(RAN);
                out.iter_mut().zip(dst).for_each(|(o, v)| *o = narrow(v));
            }
            How::F32(t) => {
                let src = floats(Sample::F32, pixels).collect::<Vec<_>>();
                let mut dst = vec![0.0; src.len()];
                t.transform(&src, &mut dst).expect(RAN);
                out.iter_mut().zip(dst).for_each(|(o, v)| *o = byte(v));
            }
        }
    }
}

/// A conversion from one space and sample size to another, ready for any number of tiles. It goes through 32-bit
/// float.
pub struct Convert {
    from: Sample,
    to: Sample,
    /// `None`: only the sample size changes.
    how: Option<Transform<f32>>,
}

impl std::fmt::Debug for Convert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Convert").field("from", &self.from).field("to", &self.to).field("colours", &self.changes_colours()).finish()
    }
}

impl Convert {
    /// Fails if either space cannot be used, or if colours cannot be converted to the second one, as with some
    /// printer profiles.
    pub fn new(from: Space<'_>, from_sample: Sample, to: Space<'_>, to_sample: Sample) -> Result<Convert, Unusable> {
        let same = Convert { from: from_sample, to: to_sample, how: None };
        if from == to {
            return Ok(same);
        }
        // The parser's own state is dropped with the panic.
        let how = catch_unwind(AssertUnwindSafe(|| between(from, to))).unwrap_or_else(|_| Err(unusable("it broke the colour engine")))?;
        Ok(Convert { how, ..same })
    }

    /// Whether the numbers mean other colours before and after. If not, the spaces differ by no more than rounding.
    pub fn changes_colours(&self) -> bool {
        self.how.is_some()
    }

    /// Pixels come out as they go in.
    pub fn changes_nothing(&self) -> bool {
        self.how.is_none() && self.from == self.to
    }

    /// Converts whole RGBA pixels. Samples past 0 to 1 are clipped, unless nothing changes.
    ///
    /// # Panics
    /// If the lengths do not match, or `pixels` is not whole pixels.
    pub fn convert(&self, pixels: &[u8], out: &mut [u8]) {
        let (from, to) = (self.from.bytes(), self.to.bytes());
        assert!(
            pixels.len().is_multiple_of(4 * from) && out.len() / to == pixels.len() / from && out.len().is_multiple_of(to),
            "pixel lengths"
        );
        if self.changes_nothing() {
            return out.copy_from_slice(pixels);
        }
        let mut px: Vec<f32> = floats(self.from, pixels).collect();
        if let Some(t) = &self.how {
            let mut done = vec![0.0; px.len()];
            t.transform(&px, &mut done).expect("lengths checked");
            // Carried over exactly.
            done.iter_mut().skip(3).step_by(4).zip(px.iter().skip(3).step_by(4)).for_each(|(o, a)| *o = *a);
            px = done;
        }
        match self.to {
            Sample::U8 => out.iter_mut().zip(px).for_each(|(o, v)| *o = byte(v)),
            Sample::U16 => out.as_chunks_mut().0.iter_mut().zip(px).for_each(|(o, v)| {
                *o = ((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_ne_bytes();
            }),
            Sample::F32 => out.as_chunks_mut().0.iter_mut().zip(px).for_each(|(o, v)| {
                *o = (if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }).to_ne_bytes();
            }),
        }
    }
}

/// The transform, or `None` if the spaces differ by no more than rounding.
fn between(from: Space<'_>, to: Space<'_>) -> Result<Option<Transform<f32>>, Unusable> {
    let ((source, intent), (target, _)) = (profile(from)?, profile(to)?);
    let options = TransformOptions {
        rendering_intent: intent,
        allow_use_cicp_transfer: matches!(from, Space::Cicp(_)) || matches!(to, Space::Cicp(_)),
        prefer_fixed_point: false,
        ..TransformOptions::default()
    };
    let t = source.create_transform_f32(Layout::Rgba, &target, Layout::Rgba, options).map_err(unusable)?;
    let probe: Vec<f32> = probe().iter().map(|v| f32::from(*v) / 255.0).collect();
    let mut done = vec![0.0; probe.len()];
    t.transform(&probe, &mut done).map_err(unusable)?;
    let same = probe.iter().zip(&done).all(|(a, b)| (a - b).abs() <= 1.0 / 255.0);
    Ok((!same).then_some(t))
}

/// An ICC profile for a space that a file describes in another way, for formats that hold only profiles.
/// The numbers of the pixels stay as they are. `None` for an HDR space, whose brightness a profile does not
/// say in a way that other programs read alike, for one that cannot be used, and for sRGB and linear light.
/// A profile comes back as it is.
pub fn profile_of(space: Space<'_>) -> Option<Vec<u8>> {
    if space.is_hdr() {
        return None;
    }
    let make = || {
        let mut p = match space {
            Space::Icc(bytes) => return Some(bytes.to_vec()),
            Space::Cicp(code) => cicp(code).ok()?,
            Space::Gamma { gama, chrm } => gamma(gama, chrm).ok()?,
            Space::Srgb | Space::LinearSrgb => return None,
        };
        let name = match space {
            Space::Cicp([primaries, transfer, ..]) => format!("CICP {primaries}/{transfer}"),
            _ => "Gamma and primaries of a PNG".to_string(),
        };
        let text = |s: &str| LocalizableString { language: "en".into(), country: "US".into(), value: s.into() };
        p.description = Some(ProfileText::Localizable(vec![text(&name)]));
        p.encode().ok()
    };
    // The engine's own state is dropped with the panic.
    catch_unwind(AssertUnwindSafe(make)).ok().flatten()
}

/// To the nearest: 65535 / 255 is 257.
fn narrow(v: u16) -> u8 {
    ((u32::from(v) + 128) / 257) as u8
}

/// NaN becomes 0.
fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The sRGB curve, linear light to signal.
fn encode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Samples as 0 to 1. Infinities and NaN are made finite, as transforms look values up in tables.
fn floats(sample: Sample, pixels: &[u8]) -> impl Iterator<Item = f32> {
    pixels.chunks_exact(sample.bytes()).map(move |s| match *s {
        [a] => f32::from(a) / 255.0,
        [a, b] => f32::from(u16::from_ne_bytes([a, b])) / 65535.0,
        [a, b, c, d] => {
            let v = f32::from_ne_bytes([a, b, c, d]);
            if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
        }
        _ => unreachable!("samples have 1, 2 or 4 bytes"),
    })
}

/// Only the sample size changes.
fn plain(sample: Sample, pixels: &[u8], out: &mut [u8]) {
    match sample {
        Sample::U8 => out.copy_from_slice(pixels),
        Sample::U16 => out.iter_mut().zip(pixels.as_chunks().0).for_each(|(o, s)| *o = narrow(u16::from_ne_bytes(*s))),
        Sample::F32 => out.iter_mut().zip(floats(sample, pixels)).for_each(|(o, v)| *o = byte(v)),
    }
}

/// The space as the engine has it, and how to convert from it.
fn profile(space: Space<'_>) -> Result<(ColorProfile, RenderingIntent), Unusable> {
    let plain = RenderingIntent::RelativeColorimetric;
    Ok(match space {
        Space::Icc(bytes) => icc(bytes)?,
        Space::Cicp(code) => (cicp(code)?, plain),
        Space::Gamma { gama, chrm } => (gamma(gama, chrm)?, plain),
        Space::Srgb => (ColorProfile::new_srgb(), plain),
        Space::LinearSrgb => (gamma(100_000, None)?, plain),
    })
}

/// Greys and a grid of colours, to try a transform with inside the caller's guard.
fn probe() -> Vec<u8> {
    let steps = (0..=255u8).step_by(17);
    let colours = steps.clone().flat_map(|r| {
        steps.clone().flat_map({
            let steps = steps.clone();
            move |g| steps.clone().map(move |b| [r, g, b, 255])
        })
    });
    (0..=255).map(|v| [v, v, v, 255]).chain(colours).flatten().collect()
}

fn build(space: Space<'_>, sample: Sample) -> Result<How, Unusable> {
    let (profile, intent) = profile(space)?;
    let options = TransformOptions {
        rendering_intent: intent,
        // An ICC profile's own curves are what other programs use. `cicp` tables are exact.
        allow_use_cicp_transfer: matches!(space, Space::Cicp(_)),
        // Fixed point holds a matrix up to 4; HDR needs more.
        prefer_fixed_point: false,
        ..TransformOptions::default()
    };
    let (srgb, rgba) = (ColorProfile::new_srgb(), Layout::Rgba);
    let how = match sample {
        Sample::U8 => How::U8(profile.create_transform_8bit(rgba, &srgb, rgba, options).map_err(unusable)?),
        Sample::U16 => How::U16(profile.create_transform_16bit(rgba, &srgb, rgba, options).map_err(unusable)?),
        Sample::F32 => How::F32(profile.create_transform_f32(rgba, &srgb, rgba, options).map_err(unusable)?),
    };
    // Run it here, inside the caller's guard.
    let probe = probe();
    let pixels: Vec<u8> = match sample {
        Sample::U8 => probe.clone(),
        Sample::U16 => probe.iter().flat_map(|v| (u16::from(*v) * 257).to_ne_bytes()).collect(),
        Sample::F32 => probe.iter().flat_map(|v| (f32::from(*v) / 255.0).to_ne_bytes()).collect(),
    };
    let mut shown = vec![0; probe.len()];
    let to = ToSrgb { sample, how };
    to.convert(&pixels, &mut shown);
    let same = probe.iter().zip(&shown).all(|(a, b)| a.abs_diff(*b) <= 1);
    Ok(if same { How::Srgb } else { to.how })
}

fn icc(bytes: &[u8]) -> Result<(ColorProfile, RenderingIntent), Unusable> {
    let mut p = ColorProfile::new_from_slice(bytes).map_err(unusable)?;
    if !matches!(
        p.profile_class,
        ProfileClass::InputDevice | ProfileClass::DisplayDevice | ProfileClass::OutputDevice | ProfileClass::ColorSpace
    ) {
        return Err(unusable("it does not describe an image's colours"));
    }
    match p.color_space {
        DataColorSpace::Rgb => {}
        // Grey pixels arrive as R = G = B, so the grey curve on all three does it.
        DataColorSpace::Gray if p.pcs == DataColorSpace::Xyz && p.gray_trc.is_some() => {
            let curve = p.gray_trc.take().expect("checked above");
            p = with_curve(ColorProfile::new_srgb(), curve);
        }
        other => return Err(unusable(format!("it is for {other:?} images"))),
    }
    // Colours sRGB has stay exact with the relative table; perceptual is the one every table
    // profile must have. Matrix profiles have neither and ignore the intent.
    let intent = if p.lut_a_to_b_colorimetric.is_some() { RenderingIntent::RelativeColorimetric } else { RenderingIntent::Perceptual };
    Ok((p, intent))
}

fn with_curve(mut p: ColorProfile, curve: ToneReprCurve) -> ColorProfile {
    p.cicp = None;
    p.red_trc = Some(curve.clone());
    p.green_trc = Some(curve.clone());
    p.blue_trc = Some(curve);
    p
}

fn cicp([primaries, transfer, matrix, full_range]: [u8; 4]) -> Result<ColorProfile, Unusable> {
    if matrix != 0 {
        return Err(unusable("it is not for RGB"));
    }
    if full_range != 1 {
        return Err(unusable("narrow-range video levels are not supported"));
    }
    let code = CicpProfile {
        color_primaries: CicpColorPrimaries::try_from(primaries).map_err(unusable)?,
        transfer_characteristics: TransferCharacteristics::try_from(transfer).map_err(unusable)?,
        matrix_coefficients: MatrixCoefficients::Identity,
        full_range: true,
    };
    let mut p = ColorProfile::new_from_cicp(code);
    // Left without curves when a code is reserved or means "unspecified". The engine has no
    // working matrix for XYZ (10).
    if !p.is_matrix_shaper() || primaries == 10 {
        return Err(unusable(format!("colour primaries {primaries} with transfer function {transfer} are not supported")));
    }
    if let Some((_, peak)) = [PQ, HLG].into_iter().find(|(t, _)| *t == transfer) {
        for c in [&mut p.red_colorant, &mut p.green_colorant, &mut p.blue_colorant] {
            (c.x, c.y, c.z) = (c.x * peak, c.y * peak, c.z * peak);
        }
    }
    Ok(p)
}

fn gamma(gama: u32, chrm: Option<[u32; 8]>) -> Result<ColorProfile, Unusable> {
    // Exponents from 0.1 to 10. Real files have 1 to 2.8; past these an image is one flat colour.
    if !(10_000..=1_000_000).contains(&gama) {
        return Err(unusable(format!("a gamma of {} makes no sense", f64::from(gama) / 100_000.0)));
    }
    let mut p = ColorProfile::new_srgb();
    if let Some(c) = chrm {
        let [wx, wy, rx, ry, gx, gy, bx, by] = c.map(|v| f64::from(v) / 100_000.0);
        let area = ((gx - rx) * (by - ry) - (bx - rx) * (gy - ry)).abs();
        // Points on one line, off the chart, or with no brightness make no matrix.
        if area < 1e-3 || [wy, ry, gy, by].contains(&0.0) || c.iter().any(|v| *v > 100_000) {
            return Err(unusable("its primaries make no sense"));
        }
        let at = |x: f64, y: f64| Chromaticity { x: x as f32, y: y as f32 };
        p.update_rgb_colorimetry(at(wx, wy).to_xyyb(), ColorPrimaries { red: at(rx, ry), green: at(gx, gy), blue: at(bx, by) });
        let sums = [p.red_colorant, p.green_colorant, p.blue_colorant].map(|c| c.x + c.y + c.z);
        if !sums.iter().all(|v| v.is_finite() && *v > 0.0) {
            return Err(unusable("its white is outside its primaries"));
        }
    }
    Ok(with_curve(p, ToneReprCurve::Parametric(vec![100_000.0 / gama as f32])))
}
