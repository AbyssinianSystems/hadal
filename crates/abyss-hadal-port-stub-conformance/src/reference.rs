// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The CPU reference: procedural images, an independent stub-file codec, the expected render,
//! and the tolerance metric. Deliberately separate from the adapter's code, so a bug shared by
//! adapter and host client cannot hide.
//!
//! Render semantics assumed (they must match `abyss-hadal-adapter-stub`):
//! - invert: `255 - c` on the sRGB-encoded RGB values; alpha untouched;
//! - tint: after invert, multiply RGB by the tint in linear light (decode sRGB, multiply,
//!   encode); alpha untouched.

use abyss_hadal_port_stub::{FILE_MAGIC, StubState};

/// An RGBA8 image, straight alpha, sRGB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A deterministic test image: gradients, a fine pattern, dark ramps (where linear and sRGB
/// arithmetic differ most) and a band of partial alpha.
pub fn generate(width: u32, height: u32) -> Image {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    let span = |n: u32| (n.max(2) - 1) as f32;
    for y in 0..height {
        for x in 0..width {
            let r = (x as f32 / span(width) * 255.0).round() as u8;
            let g = (y as f32 / span(height) * 255.0).round() as u8;
            let b = if y % 16 < 8 { ((x * 7 + y * 13) % 48) as u8 } else { ((x * 31 + y * 17) % 256) as u8 };
            let a = if (8..16).contains(&y) { 128 } else { 255 };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Image { width, height, rgba }
}

/// Stub file bytes: `HSTB`, u32 LE width, u32 LE height, RGBA8 rows.
pub fn encode(img: &Image) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + img.rgba.len());
    out.extend_from_slice(&FILE_MAGIC);
    out.extend_from_slice(&img.width.to_le_bytes());
    out.extend_from_slice(&img.height.to_le_bytes());
    out.extend_from_slice(&img.rgba);
    out
}

pub fn decode(bytes: &[u8]) -> Result<Image, String> {
    if bytes.len() < 12 || bytes[..4] != FILE_MAGIC {
        return Err("not a stub file".into());
    }
    let width = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
    let height = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
    let want = (width as u128) * (height as u128) * 4;
    let body = &bytes[12..];
    if body.len() as u128 != want {
        return Err(format!("{width}x{height} needs {want} pixel bytes, file has {}", body.len()));
    }
    Ok(Image { width, height, rgba: body.to_vec() })
}

/// Malformed variants: each must be refused with `EngineError`.
pub fn malformed_files() -> Vec<(&'static str, Vec<u8>)> {
    let good = encode(&generate(8, 8));
    let mut bad_magic = good.clone();
    bad_magic[..4].copy_from_slice(b"PNG\0");
    let truncated = good[..good.len() - 7].to_vec();
    let mut huge = good[..12].to_vec();
    huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    vec![("bad-magic", bad_magic), ("truncated", truncated), ("huge-header", huge), ("empty", Vec::new())]
}

pub fn srgb_to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

pub fn linear_to_srgb(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0).round() as u8
}

/// The expected output of rendering `src` with `state`.
pub fn render(src: &Image, state: &StubState) -> Image {
    let mut rgba = src.rgba.clone();
    for px in rgba.as_chunks_mut::<4>().0 {
        for (i, c) in px[..3].iter_mut().enumerate() {
            let mut v = *c;
            if state.invert {
                v = 255 - v;
            }
            if let Some(t) = state.tint {
                v = linear_to_srgb(srgb_to_linear(v) * srgb_to_linear(t[i]));
            }
            *c = v;
        }
    }
    Image { width: src.width, height: src.height, rgba }
}

/// Largest per-channel difference, or `Err` if the sizes differ.
pub fn max_channel_delta(a: &[u8], b: &[u8]) -> Result<u8, String> {
    if a.len() != b.len() {
        return Err(format!("sizes differ: {} vs {} bytes", a.len(), b.len()));
    }
    Ok(a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0))
}

/// `Ok` if every channel is within `tol`; otherwise names the worst pixel.
pub fn within(got: &[u8], want: &[u8], width: u32, tol: u8) -> Result<(), String> {
    let d = max_channel_delta(got, want)?;
    if d <= tol {
        return Ok(());
    }
    let i = got.iter().zip(want).position(|(x, y)| x.abs_diff(*y) == d).expect("max exists");
    let p = i / 4;
    let (x, y) = (p as u32 % width.max(1), p as u32 / width.max(1));
    Err(format!(
        "max channel delta {d} > {tol} at ({x}, {y}) channel {}: got {:?}, want {:?}",
        i % 4,
        &got[p * 4..p * 4 + 4],
        &want[p * 4..p * 4 + 4]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TINT, TOLERANCE};

    #[test]
    fn codec_round_trip() {
        let img = generate(130, 70);
        assert_eq!(img.rgba.len(), 130 * 70 * 4);
        assert_eq!(decode(&encode(&img)).unwrap(), img);
        for (name, bytes) in malformed_files() {
            assert!(decode(&bytes).is_err(), "{name} decoded");
        }
    }

    #[test]
    fn srgb_round_trip_is_exact_on_u8() {
        for c in 0..=255u8 {
            assert_eq!(linear_to_srgb(srgb_to_linear(c)), c);
        }
    }

    #[test]
    fn invert_twice_is_identity_and_alpha_kept() {
        let img = generate(20, 20);
        let inv = render(&img, &StubState { invert: true, tint: None });
        assert_ne!(inv, img);
        assert!(inv.rgba.chunks(4).zip(img.rgba.chunks(4)).all(|(a, b)| a[3] == b[3]));
        let back = render(&inv, &StubState { invert: true, tint: None });
        assert_eq!(back, img);
    }

    #[test]
    fn white_tint_is_identity() {
        let img = generate(20, 20);
        assert_eq!(render(&img, &StubState { invert: false, tint: Some([255, 255, 255]) }), img);
    }

    /// The tint case must catch an adapter that multiplies in sRGB instead of linear light.
    #[test]
    fn linear_tint_differs_from_srgb_tint_beyond_tolerance() {
        let img = generate(150, 90);
        let linear = render(&img, &StubState { invert: false, tint: Some(TINT) });
        let mut naive = img.rgba.clone();
        for px in naive.as_chunks_mut::<4>().0 {
            for i in 0..3 {
                px[i] = ((px[i] as u32 * TINT[i] as u32 + 127) / 255) as u8;
            }
        }
        let d = max_channel_delta(&linear.rgba, &naive).unwrap();
        assert!(d > TOLERANCE, "sRGB multiply is within tolerance of linear ({d}); pick a different tint");
    }

    #[test]
    fn within_names_the_worst_pixel() {
        let a = [0, 0, 0, 255, 10, 10, 10, 255];
        let b = [0, 0, 1, 255, 10, 19, 10, 255];
        assert!(within(&a, &b, 2, 9).is_ok());
        let e = within(&a, &b, 2, 2).unwrap_err();
        assert!(e.contains("delta 9") && e.contains("(1, 0) channel 1"), "{e}");
        assert!(within(&a, &b[..4], 2, 255).is_err());
    }
}
