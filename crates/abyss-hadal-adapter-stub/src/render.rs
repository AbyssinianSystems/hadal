// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub's pixel work, on plain byte slices so it tests without a pool.
//!
//! Per pixel (straight-alpha sRGB RGBA8; alpha passes through):
//! 1. invert: `255 - v` on the encoded sRGB value (the classic "invert colours");
//! 2. tint: decode the pixel and the sRGB tint to linear light, multiply, encode back.

use abyss_hadal_port_stub::{StubState, TILE};

pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Per-channel lookup tables for one state: `lut[c][v]` is the output for input byte `v`.
pub struct Luts([[u8; 256]; 3]);

impl Luts {
    pub fn new(state: &StubState) -> Luts {
        let mut luts = [[0u8; 256]; 3];
        for (c, lut) in luts.iter_mut().enumerate() {
            let tint = state.tint.map(|t| srgb_to_linear(t[c] as f32 / 255.0));
            for (v, out) in lut.iter_mut().enumerate() {
                let v = if state.invert { 255 - v as u8 } else { v as u8 };
                *out = match tint {
                    None => v,
                    Some(t) => {
                        let lin = srgb_to_linear(v as f32 / 255.0) * t;
                        (linear_to_srgb(lin) * 255.0).round().clamp(0.0, 255.0) as u8
                    }
                };
            }
        }
        Luts(luts)
    }

    pub fn pixel(&self, px: [u8; 4]) -> [u8; 4] {
        [self.0[0][px[0] as usize], self.0[1][px[1] as usize], self.0[2][px[2] as usize], px[3]]
    }

    /// Maps a run of RGBA8 pixels from `src` into `dst` (same length).
    pub fn row(&self, src: &[u8], dst: &mut [u8]) {
        for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
            *d = self.pixel(*s);
        }
    }
}

/// Renders tile `(tx, ty)` of a `width` x `height` image into `out` (at least `TILE*TILE*4`
/// bytes; only the first `TILE*TILE*4` are written). Pixels past the image edge are
/// transparent black. The caller checks the tile is inside the grid.
pub fn render_tile(src: &[u8], width: u32, height: u32, luts: &Luts, tx: u32, ty: u32, out: &mut [u8]) {
    let tile = TILE as usize;
    let out = &mut out[..tile * tile * 4];
    out.fill(0);
    let x0 = (tx * TILE) as usize;
    let y0 = (ty * TILE) as usize;
    let (w, h) = (width as usize, height as usize);
    let cols = tile.min(w.saturating_sub(x0));
    let rows = tile.min(h.saturating_sub(y0));
    for r in 0..rows {
        let s = ((y0 + r) * w + x0) * 4;
        let d = r * tile * 4;
        luts.row(&src[s..s + cols * 4], &mut out[d..d + cols * 4]);
    }
}

/// Bytes of pixels [`write_image`] maps and writes between two calls of `wrote`.
pub const WRITE_BLOCK: usize = 1 << 20;

/// How many blocks [`write_image`] writes for `pixel_bytes` of pixels.
pub fn write_blocks(pixel_bytes: usize) -> u64 {
    pixel_bytes.div_ceil(WRITE_BLOCK) as u64
}

/// Writes the whole image with the state applied, a block at a time (for export): a second copy
/// of a large image would not fit the adapter's memory limit. Calls `wrote` after each block with
/// the blocks written so far, so the caller can report progress: a slow disk must not look like a
/// hung export (issue #280).
pub fn write_image(src: &[u8], luts: &Luts, out: &mut impl std::io::Write, mut wrote: impl FnMut(u64)) -> std::io::Result<()> {
    let mut block = vec![0u8; WRITE_BLOCK];
    for (i, part) in src.chunks(WRITE_BLOCK).enumerate() {
        let mapped = &mut block[..part.len()];
        luts.row(part, mapped);
        out.write_all(mapped)?;
        wrote(i as u64 + 1);
    }
    Ok(())
}
