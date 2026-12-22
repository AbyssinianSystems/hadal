// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Between whole images in a file's own channels and RGBA tiles.

use crate::decode::Decoded;
use abyss_hadal_port_image::{Channels, Depth, TILE};

/// Fills `out` (one tile at the image's depth) with tile (tx, ty), upright: the file's
/// orientation is applied here, pixel by pixel, so no second copy of the image is needed.
pub fn read(d: &Decoded, tx: u32, ty: u32, out: &mut [u8]) {
    match d.info.depth {
        Depth::U8 => read_samples(d, tx, ty, out, [u8::MAX]),
        Depth::U16 => read_samples(d, tx, ty, out, u16::MAX.to_ne_bytes()),
        Depth::F32 => read_samples(d, tx, ty, out, 1.0f32.to_ne_bytes()),
    }
}

fn read_samples<const S: usize>(d: &Decoded, tx: u32, ty: u32, out: &mut [u8], opaque: [u8; S]) {
    out.fill(0);
    let src = d.pixels.bytes.as_chunks::<S>().0;
    let out = out.as_chunks_mut::<S>().0;
    let n = d.info.channels.count();
    let (x0, y0) = (tx * TILE, ty * TILE);
    for y in y0..d.info.height.min(y0 + TILE) {
        let row = ((y - y0) * TILE * 4) as usize;
        for (i, x) in (x0..d.info.width.min(x0 + TILE)).enumerate() {
            let (sx, sy) = stored_position(d.info.orientation, d.stored, x, y);
            let px = &src[(sy as usize * d.stored.0 as usize + sx as usize) * n..][..n];
            out[row + i * 4..][..4].copy_from_slice(&match d.info.channels {
                Channels::Gray => [px[0], px[0], px[0], opaque],
                Channels::GrayAlpha => [px[0], px[0], px[0], px[1]],
                Channels::Rgb => [px[0], px[1], px[2], opaque],
                Channels::Rgba => [px[0], px[1], px[2], px[3]],
            });
        }
    }
}

/// Where the upright pixel (x, y) is in a stored image of size (w, h), for an EXIF orientation.
fn stored_position(orientation: u8, (w, h): (u32, u32), x: u32, y: u32) -> (u32, u32) {
    match orientation {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (y, h - 1 - x),
        7 => (w - 1 - y, h - 1 - x),
        8 => (w - 1 - y, x),
        _ => (x, y),
    }
}

/// Copies an RGBA tile into a whole image of size (width, height) with `channels`.
pub fn write(image: &mut [u8], (width, height): (u32, u32), depth: Depth, channels: Channels, tx: u32, ty: u32, tile: &[u8]) {
    let (s, n) = (depth.sample_bytes(), channels.count());
    // The RGBA samples each stored pixel takes.
    let take: &[usize] = match channels {
        Channels::Gray => &[0],
        Channels::GrayAlpha => &[0, 3],
        Channels::Rgb => &[0, 1, 2],
        Channels::Rgba => &[0, 1, 2, 3],
    };
    let (x0, y0) = (tx * TILE, ty * TILE);
    let cols = TILE.min(width - x0) as usize;
    for y in 0..TILE.min(height - y0) as usize {
        let src = &tile[y * TILE as usize * 4 * s..][..cols * 4 * s];
        let start = ((y0 as usize + y) * width as usize + x0 as usize) * n * s;
        let dst = &mut image[start..][..cols * n * s];
        for (to, from) in dst.chunks_exact_mut(n * s).zip(src.chunks_exact(4 * s)) {
            for (c, &k) in to.chunks_exact_mut(s).zip(take) {
                c.copy_from_slice(&from[k * s..][..s]);
            }
        }
    }
}
