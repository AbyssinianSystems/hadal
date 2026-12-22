// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tiles to files. A spec the format cannot hold is refused up front: nothing is converted or
//! dropped here.

use crate::budget::{Budget, Pixels};
use crate::tiles;
use abyss_hadal_port_image::{Channels, Colour, Depth, EncodeFormat, EncodeSpec, MAX_ICC_BYTES, tile_grid};
use image::codecs::{jpeg::JpegEncoder, tiff::TiffEncoder};
use image::{ExtendedColorType, ImageEncoder};
use port_harness::PortError;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::{BufWriter, Seek, Write};

/// An encode in progress.
pub struct Canvas {
    spec: EncodeSpec,
    pixels: Pixels,
    written: BTreeSet<(u32, u32)>,
}

fn failed(e: impl std::fmt::Display) -> PortError {
    PortError::EngineError(format!("cannot encode the image: {e}"))
}

fn check(spec: &EncodeSpec) -> Result<(), PortError> {
    let no = |why: &str| Err(PortError::Unsupported(why.into()));
    let bad = |why: &str| Err(PortError::InvalidRequest(why.into()));
    let c = &spec.colour;
    if c.icc.as_ref().is_some_and(|p| p.is_empty() || p.len() > MAX_ICC_BYTES) {
        return bad("the ICC profile is empty or over the size limit");
    }
    if c.icc.is_some() && c.srgb_intent.is_some() {
        return bad("an image has an ICC profile or an sRGB intent, not both");
    }
    if c.srgb_intent.is_some_and(|i| i > 3) {
        return bad("the sRGB rendering intent is 0 to 3");
    }
    let (max_side, name) = match spec.format {
        EncodeFormat::Png => (i32::MAX as u32, "PNG"),
        EncodeFormat::Tiff => (u32::MAX, "TIFF"),
        EncodeFormat::Jpeg { .. } => (u32::from(u16::MAX), "JPEG"),
        EncodeFormat::WebpLossless | EncodeFormat::WebpLossy { .. } => (1 << 14, "WebP"),
    };
    if spec.width.max(spec.height) > max_side {
        return no(&format!("{name} images are at most {max_side} pixels a side"));
    }
    match (spec.format, spec.depth, spec.channels) {
        (EncodeFormat::Jpeg { quality }, ..) if !(1..=100).contains(&quality) => return bad("JPEG quality is 1 to 100"),
        (EncodeFormat::WebpLossy { quality }, ..) if quality > 100 => return bad("WebP quality is 0 to 100"),
        (EncodeFormat::Png, Depth::F32, _) => return no("PNG holds 8 or 16 bit samples, not float"),
        (EncodeFormat::Jpeg { .. }, Depth::U16 | Depth::F32, _) => return no("JPEG holds 8 bit samples"),
        (EncodeFormat::WebpLossless | EncodeFormat::WebpLossy { .. }, Depth::U16 | Depth::F32, _) => {
            return no("WebP holds 8 bit samples");
        }
        (EncodeFormat::Jpeg { .. }, _, Channels::GrayAlpha | Channels::Rgba) => return no("JPEG has no alpha channel"),
        (EncodeFormat::Tiff, _, Channels::GrayAlpha) => return no("this adapter writes no grey TIFF with alpha; use RGBA"),
        (EncodeFormat::Tiff, Depth::F32, Channels::Gray) => return no("this adapter writes no grey float TIFF; use RGB"),
        _ => {}
    }
    // An untagged file means sRGB, so a plain sRGB intent (with the gAMA and cHRM that repeat it)
    // loses nothing in the other formats. Anything else would.
    let lost = c.cicp.is_some() || (c.icc.is_none() && c.srgb_intent.is_none() && (c.gama.is_some() || c.chrm.is_some()));
    if spec.format != EncodeFormat::Png && lost {
        return no(&format!("{name} cannot hold gAMA, cHRM or cICP colour data; give it an ICC profile"));
    }
    Ok(())
}

impl Canvas {
    pub fn new(spec: EncodeSpec, budget: &Budget) -> Result<Canvas, PortError> {
        check(&spec)?;
        let pixels = budget.alloc(spec.width, spec.height, spec.depth, spec.channels)?;
        Ok(Canvas { spec, pixels, written: BTreeSet::new() })
    }

    pub fn depth(&self) -> Depth {
        self.spec.depth
    }

    pub fn size(&self) -> (u32, u32) {
        (self.spec.width, self.spec.height)
    }

    /// `tile` holds at least one tile at the spec's depth; (tx, ty) is inside the grid.
    pub fn write_tile(&mut self, tx: u32, ty: u32, tile: &[u8]) {
        let size = self.size();
        tiles::write(&mut self.pixels.bytes, size, self.spec.depth, self.spec.channels, tx, ty, tile);
        self.written.insert((tx, ty));
    }

    /// Encodes into `out`, from its start. Returns the bytes written.
    pub fn finish(self, out: impl Write + Seek) -> Result<u64, PortError> {
        let (w, h) = self.size();
        let (cols, rows) = tile_grid(w, h);
        let want = cols as usize * rows as usize;
        if self.written.len() != want {
            return Err(PortError::InvalidRequest(format!("{} of {want} tiles were written", self.written.len())));
        }
        let Canvas { spec, mut pixels, .. } = self;
        let mut out = BufWriter::new(out);
        match spec.format {
            EncodeFormat::Png => png(&spec, &mut pixels.bytes, &mut out)?,
            EncodeFormat::Jpeg { quality } => {
                let e = JpegEncoder::new_with_quality(&mut out, quality);
                through_image(e, &spec, &pixels.bytes)?;
            }
            EncodeFormat::Tiff => through_image(TiffEncoder::new(&mut out), &spec, &pixels.bytes)?,
            EncodeFormat::WebpLossless => webp(&spec, None, &pixels.bytes, &mut out)?,
            EncodeFormat::WebpLossy { quality } => webp(&spec, Some(quality), &pixels.bytes, &mut out)?,
        }
        out.flush().map_err(failed)?;
        out.seek(std::io::SeekFrom::End(0)).map_err(failed)
    }
}

fn through_image(mut e: impl ImageEncoder, spec: &EncodeSpec, bytes: &[u8]) -> Result<(), PortError> {
    let color = match (spec.channels, spec.depth) {
        (Channels::Gray, Depth::U8) => ExtendedColorType::L8,
        (Channels::Rgb, Depth::U8) => ExtendedColorType::Rgb8,
        (Channels::Rgba, Depth::U8) => ExtendedColorType::Rgba8,
        (Channels::Gray, Depth::U16) => ExtendedColorType::L16,
        (Channels::Rgb, Depth::U16) => ExtendedColorType::Rgb16,
        (Channels::Rgba, Depth::U16) => ExtendedColorType::Rgba16,
        (Channels::Rgb, Depth::F32) => ExtendedColorType::Rgb32F,
        (Channels::Rgba, Depth::F32) => ExtendedColorType::Rgba32F,
        (c, d) => return Err(PortError::Unsupported(format!("{c:?} at {d:?}"))),
    };
    if let Some(icc) = &spec.colour.icc {
        e.set_icc_profile(icc.clone()).map_err(failed)?;
    }
    e.write_image(bytes, spec.width, spec.height, color).map_err(failed)
}

fn webp(spec: &EncodeSpec, quality: Option<u8>, bytes: &[u8], out: &mut impl Write) -> Result<(), PortError> {
    let color = match spec.channels {
        Channels::Gray => image_webp::ColorType::L8,
        Channels::GrayAlpha => image_webp::ColorType::La8,
        Channels::Rgb => image_webp::ColorType::Rgb8,
        Channels::Rgba => image_webp::ColorType::Rgba8,
    };
    let mut e = image_webp::WebPEncoder::new(out);
    if let Some(quality) = quality {
        let mut params = image_webp::EncoderParams::default();
        params.use_lossy = true;
        params.lossy_quality = quality;
        e.set_params(params);
    }
    if let Some(icc) = &spec.colour.icc {
        e.set_icc_profile(icc.clone());
    }
    e.encode(bytes, spec.width, spec.height, color).map_err(failed)
}

/// Swaps 16-bit `bytes` to PNG's byte order in place.
fn png(spec: &EncodeSpec, bytes: &mut [u8], out: &mut impl Write) -> Result<(), PortError> {
    let mut info = png::Info::with_size(spec.width, spec.height);
    info.color_type = match spec.channels {
        Channels::Gray => png::ColorType::Grayscale,
        Channels::GrayAlpha => png::ColorType::GrayscaleAlpha,
        Channels::Rgb => png::ColorType::Rgb,
        Channels::Rgba => png::ColorType::Rgba,
    };
    info.bit_depth = png::BitDepth::Eight;
    if spec.depth == Depth::U16 {
        info.bit_depth = png::BitDepth::Sixteen;
        for s in bytes.as_chunks_mut::<2>().0 {
            *s = u16::from_ne_bytes(*s).to_be_bytes();
        }
    }
    let Colour { icc, srgb_intent, gama, chrm, cicp } = &spec.colour;
    info.icc_profile = icc.as_deref().map(Cow::Borrowed);
    let mut w = png::Encoder::with_info(out, info).and_then(|e| e.write_header()).map_err(failed)?;
    // Written here because the encoder leaves cICP out and rewrites gAMA and cHRM next to sRGB.
    let mut chunk = |name: &[u8; 4], data: &[u8]| w.write_chunk(png::chunk::ChunkType(*name), data).map_err(failed);
    if let Some(c) = cicp {
        chunk(b"cICP", c)?;
    }
    if let Some(i) = srgb_intent {
        chunk(b"sRGB", &[*i])?;
    }
    if let Some(g) = gama {
        chunk(b"gAMA", &g.to_be_bytes())?;
    }
    if let Some(c) = chrm {
        chunk(b"cHRM", &c.map(u32::to_be_bytes).concat())?;
    }
    w.write_image_data(bytes).map_err(failed)?;
    w.finish().map_err(failed)
}
