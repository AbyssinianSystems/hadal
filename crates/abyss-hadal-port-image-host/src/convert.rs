// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tiles at the file's depth to the viewport's sRGB RGBA8.

use abyss_hadal_port_image::Depth;

/// `out` has room for `tile`'s samples at one byte each.
pub fn to_srgb8(depth: Depth, tile: &[u8], out: &mut [u8]) {
    match depth {
        Depth::U8 => out.copy_from_slice(tile),
        Depth::U16 => {
            for (o, s) in out.iter_mut().zip(tile.as_chunks::<2>().0) {
                // To the nearest: 65535 / 255 is 257.
                *o = ((u32::from(u16::from_ne_bytes(*s)) + 128) / 257) as u8;
            }
        }
        Depth::F32 => {
            for (i, (o, s)) in out.iter_mut().zip(tile.as_chunks::<4>().0).enumerate() {
                // NaN clamps to NaN, which casts to 0.
                let v = f32::from_ne_bytes(*s).clamp(0.0, 1.0);
                // Alpha is linear in both.
                *o = (if i % 4 == 3 { v } else { gpu_canvas::linear_to_srgb(v) } * 255.0).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_samples_convert_to_srgb_bytes() {
        let mut out = [0; 4];
        let deep: Vec<u8> = [0u16, 65535, 128 * 257 + 100, 129].into_iter().flat_map(u16::to_ne_bytes).collect();
        to_srgb8(Depth::U16, &deep, &mut out);
        assert_eq!(out, [0, 255, 128, 1]);
        // Linear half is sRGB 188; alpha half stays 128; out of range clamps.
        let float = |v: [f32; 4]| v.into_iter().flat_map(f32::to_ne_bytes).collect::<Vec<u8>>();
        to_srgb8(Depth::F32, &float([0.5, 7.0, -1.0, 0.5]), &mut out);
        assert_eq!(out, [188, 255, 0, 128]);
        to_srgb8(Depth::F32, &float([f32::NAN, f32::INFINITY, 0.0, 1.0]), &mut out);
        assert_eq!(out, [0, 255, 0, 255]);
    }
}
