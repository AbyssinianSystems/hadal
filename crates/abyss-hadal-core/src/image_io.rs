// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! TEMPORARY: PNG decoding inside the shell, so the viewport can show real files before a raster
//! engine exists. File decoding belongs behind an engine port (`design-engine-ports.md`). Per
//! ADR-009 this module stays PNG only, `file.open`'s fallback is its only caller, and it is
//! removed, with the `png` dependency, in the PR that lands the shared image codec port.
//!
//! Limits: 8 and 16 bit PNG, any colour type, decoded to RGBA8. Colour chunks (iCCP, gAMA,
//! cHRM) are ignored and pixels are assumed sRGB. At most [`MAX_PIXELS`] pixels: the size is
//! checked from the header before anything is allocated, so a small file that claims a huge
//! image fails fast instead of taking the shell's memory (issue #41). Tiles are built straight
//! from the decoded rows, so an open peaks at about twice the image's RGBA size.

use gpu_canvas::{Pyramid, TILE, TILE_BYTES};
use std::path::Path;

/// The largest image this decoder opens: 2^27 pixels (about 134 MP), above the 100 MP stress
/// size the viewport is built for. Decoded RGBA plus level 0 tiles is then at most about 1 GiB.
pub const MAX_PIXELS: u64 = 1 << 27;

pub fn is_png(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
}

pub fn decode_png(path: &Path) -> Result<Pyramid, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| err(&e))?;
    decode(std::io::BufReader::new(file)).map_err(|e| err(&e))
}

fn decode(src: impl std::io::BufRead + std::io::Seek) -> Result<Pyramid, String> {
    // The decoder's own limit backs up the pixel cap: 8 bytes a pixel covers 16-bit RGBA.
    let mut decoder = png::Decoder::new_with_limits(src, png::Limits { bytes: (MAX_PIXELS * 8) as usize });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let (w, h) = (reader.info().width, reader.info().height);
    let pixels = w as u64 * h as u64;
    if pixels > MAX_PIXELS {
        return Err(format!(
            "image too large: {w} x {h} is {:.0} MP; this build opens up to {} MP",
            pixels as f64 / 1e6,
            MAX_PIXELS / 1_000_000
        ));
    }
    let size = reader.output_buffer_size().ok_or("image too large")?;
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let channels = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::GrayscaleAlpha => 2,
        other => return Err(format!("unexpected decoded colour type {other:?}")),
    };
    Ok(from_rows(w, h, &buf, info.line_size, channels))
}

/// Level 0 tiles straight from decoded rows `stride` bytes apart, each pixel RGBA (4 channels)
/// or grey and alpha (2), with no whole-image RGBA copy in between.
fn from_rows(w: u32, h: u32, buf: &[u8], stride: usize, channels: usize) -> Pyramid {
    Pyramid::from_tiles(w, h, |tx, ty| {
        let mut out = vec![0u8; TILE_BYTES].into_boxed_slice();
        let x0 = (tx * TILE) as usize;
        let n = TILE.min(w - tx * TILE) as usize;
        for y in 0..TILE.min(h - ty * TILE) as usize {
            let row = &buf[(ty * TILE) as usize * stride + y * stride..][x0 * channels..(x0 + n) * channels];
            let dst = &mut out[y * TILE as usize * 4..][..n * 4];
            if channels == 4 {
                dst.copy_from_slice(row);
            } else {
                for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(row.as_chunks::<2>().0) {
                    *d = [s[0], s[0], s[0], s[1]];
                }
            }
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn encode(w: u32, h: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(color);
        e.set_depth(depth);
        e.write_header().unwrap().write_image_data(data).unwrap();
        out
    }

    fn pixel(p: &Pyramid, x: u32, y: u32) -> [u8; 4] {
        let px = p.tile_with_gutter(gpu_canvas::TileKey { level: 0, x: x / TILE, y: y / TILE });
        // One-pixel gutter around the tile.
        let i = (((y % TILE + 1) * (TILE + 2) + x % TILE + 1) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    #[test]
    fn rgba_across_tile_edges_matches_the_source() {
        // Not a multiple of the tile size, so edge tiles are partial.
        let (w, h) = (300u32, 270u32);
        let src: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| [x as u8, y as u8, (x ^ y) as u8, 200])).collect();
        let p = decode(Cursor::new(encode(w, h, png::ColorType::Rgba, png::BitDepth::Eight, &src))).unwrap();
        assert_eq!((p.width, p.height), (w, h));
        for (x, y) in [(0, 0), (255, 0), (256, 0), (299, 269), (17, 263)] {
            let i = ((y * w + x) * 4) as usize;
            assert_eq!(pixel(&p, x, y), src[i..i + 4], "pixel {x},{y}");
        }
    }

    #[test]
    fn grey_and_palette_expand_to_rgba() {
        let p =
            decode(Cursor::new(encode(3, 1, png::ColorType::GrayscaleAlpha, png::BitDepth::Eight, &[10, 255, 20, 128, 30, 0]))).unwrap();
        assert_eq!(pixel(&p, 1, 0), [20, 20, 20, 128]);
        // 16-bit RGB: stripped to 8 bits, opaque alpha added.
        let p =
            decode(Cursor::new(encode(1, 1, png::ColorType::Rgb, png::BitDepth::Sixteen, &[0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]))).unwrap();
        assert_eq!(pixel(&p, 0, 0), [0x12, 0x56, 0x9A, 255]);
    }

    #[test]
    fn huge_header_is_refused_before_allocating() {
        // A valid header claiming 20000 x 20000 (400 MP), then an empty IDAT chunk: a few dozen
        // bytes. Decoding it in full would need 1.6 GB.
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, 20_000, 20_000);
        e.set_color(png::ColorType::Rgba);
        let mut w = e.write_header().unwrap();
        w.write_chunk(png::chunk::IDAT, &[]).unwrap();
        drop(w);
        assert!(out.len() < 100);
        let Err(err) = decode(Cursor::new(out)) else { panic!("a 400 MP header was accepted") };
        assert!(err.contains("too large") && err.contains("20000 x 20000"), "{err}");
    }
}
