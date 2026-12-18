// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Generated test images. Never committed as files: they are rebuilt from code.

use crate::pyramid::{Pyramid, TILE, TILE_BYTES};

/// The 100-megapixel stress image from Phase 0a: gradient, 100 px grid, 4 px checker detail.
pub const LARGE: [u32; 2] = [10_000, 10_000];

pub fn large() -> Pyramid {
    let [width, height] = LARGE;
    Pyramid::from_tiles(width, height, |tx, ty| {
        let mut out = vec![0u8; TILE_BYTES].into_boxed_slice();
        for y in 0..TILE {
            for x in 0..TILE {
                let (gx, gy) = (tx * TILE + x, ty * TILE + y);
                if gx >= width || gy >= height {
                    continue;
                }
                let mut r = (gx * 200 / width) as u8 + 30;
                let mut g = (gy * 200 / height) as u8 + 30;
                let mut b = (((gx / 500) + (gy / 500)) % 2 * 60 + 60) as u8;
                if ((gx / 4) + (gy / 4)) % 2 == 0 {
                    b = b.saturating_add(25);
                }
                if gx % 100 == 0 || gy % 100 == 0 {
                    (r, g, b) = (230, 230, 230);
                }
                if gx % 1000 < 3 || gy % 1000 < 3 {
                    (r, g, b) = (255, 80, 60);
                }
                let i = ((y * TILE + x) * 4) as usize;
                out[i..i + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        out
    })
}

/// The colour test chart. Regions, in image pixels `[x0, y0, x1, y1)`:
pub mod chart {
    pub const SIZE: [u32; 2] = [1024, 768];
    /// One-pixel black and white checker. Shown at 50% it must read sRGB 188 (linear 0.5), not 128.
    pub const CHECKER: [u32; 4] = [0, 0, 256, 256];
    /// Black left of x = 384, white from there. A half-pixel offset must read 188 at the edge.
    pub const EDGE: [u32; 4] = [256, 0, 512, 256];
    pub const EDGE_X: u32 = 384;
    /// White at alpha 128: over the surround it must mix in linear light.
    pub const ALPHA_FLAT: [u32; 4] = [512, 0, 768, 256];
    /// Opaque white left of x = 896, fully transparent (0,0,0,0) from there. Halfway between
    /// the two texels must read like 50% white over the surround, with no dark fringe.
    pub const ALPHA_EDGE: [u32; 4] = [768, 0, 1024, 256];
    pub const ALPHA_EDGE_X: u32 = 896;
    /// Flat patches, 128 px wide each, in this order. Must reproduce exactly at any zoom.
    pub const PATCHES: [u32; 4] = [0, 256, 1024, 512];
    pub const PATCH_COLOURS: [[u8; 3]; 8] =
        [[0, 0, 0], [255, 255, 255], [128, 128, 128], [255, 0, 0], [0, 255, 0], [0, 0, 255], [44, 44, 44], [192, 128, 64]];
    /// Horizontal grey ramp 0..=255, crossing tile seams at x = 256, 512, 768.
    pub const RAMP: [u32; 4] = [0, 512, 1024, 768];
}

pub fn chart_pixel(x: u32, y: u32) -> [u8; 4] {
    use chart::*;
    let inside = |r: [u32; 4]| x >= r[0] && x < r[2] && y >= r[1] && y < r[3];
    if inside(ALPHA_FLAT) {
        return [255, 255, 255, 128];
    }
    if inside(ALPHA_EDGE) {
        return if x < ALPHA_EDGE_X { [255, 255, 255, 255] } else { [0, 0, 0, 0] };
    }
    let rgb = if inside(CHECKER) {
        let v = if (x + y).is_multiple_of(2) { 255 } else { 0 };
        [v, v, v]
    } else if inside(EDGE) {
        let v = if x < EDGE_X { 0 } else { 255 };
        [v, v, v]
    } else if inside(PATCHES) {
        PATCH_COLOURS[(x / 128) as usize]
    } else if inside(RAMP) {
        let v = (x * 255 / (RAMP[2] - 1)) as u8;
        [v, v, v]
    } else {
        [128, 128, 128]
    };
    [rgb[0], rgb[1], rgb[2], 255]
}

pub fn colour_chart() -> Pyramid {
    let [w, h] = chart::SIZE;
    let px: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| chart_pixel(x, y))).collect();
    Pyramid::from_rgba8(w, h, &px)
}
