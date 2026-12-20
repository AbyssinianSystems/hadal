// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! TEMPORARY: PNG decoding inside the shell, so the viewport can show real files before a raster
//! engine exists. File decoding belongs behind an engine port (`design-engine-ports.md`). Per
//! ADR-009 this module stays PNG only, `file.open`'s fallback is its only caller, and it is
//! removed, with the `png` dependency, in the PR that lands the shared image codec port.
//!
//! Limits: 8 and 16 bit PNG, any colour type, decoded to RGBA8. Colour chunks (iCCP, gAMA,
//! cHRM) are ignored and pixels are assumed sRGB.

use gpu_canvas::Pyramid;
use std::path::Path;

pub fn is_png(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
}

pub fn decode_png(path: &Path) -> Result<Pyramid, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| err(&e))?;
    let mut decoder = png::Decoder::new_with_limits(std::io::BufReader::new(file), png::Limits { bytes: 2 << 30 });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|e| err(&e))?;
    let size = reader.output_buffer_size().ok_or_else(|| err(&"image too large"))?;
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).map_err(|e| err(&e))?;
    let (w, h) = (info.width, info.height);
    let rows = buf.chunks(info.line_size).take(h as usize);
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => rows.flat_map(|r| r[..w as usize * 4].iter().copied()).collect(),
        png::ColorType::GrayscaleAlpha => rows.flat_map(|r| r[..w as usize * 2].chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]])).collect(),
        other => return Err(err(&format!("unexpected decoded colour type {other:?}"))),
    };
    Ok(Pyramid::from_rgba8(w, h, &rgba))
}
