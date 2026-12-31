// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Files to pixels. The result keeps the file's channels and depth (palette and sub-byte
//! samples become 8 bit) and its colour data; nothing is colour converted.

use crate::budget::{Budget, Pixels};
use abyss_hadal_port_image::{Channels, Colour, Depth, Format, ImageInfo, MAX_ICC_BYTES, MAX_PIXEL_BYTES};
use image::codecs::{jpeg::JpegDecoder, tiff::TiffDecoder, webp::WebPDecoder};
use image::error::ImageError;
use image::metadata::Orientation;
use image::{ColorType, ImageDecoder, Limits};
use port_harness::PortError;
use std::io::{BufRead, Cursor, Read, Seek, SeekFrom};

/// The largest input file. The JPEG decoder reads the whole file into memory first.
const MAX_FILE_BYTES: u64 = 1 << 30;

/// A decoded image as the file stores it: rows top to bottom with no padding, native byte
/// order, before `info.orientation`.
pub struct Decoded {
    pub info: ImageInfo,
    /// Size in the file, before orientation. `info` has it after.
    pub stored: (u32, u32),
    pub pixels: Pixels,
}

fn bad(e: impl std::fmt::Display) -> PortError {
    PortError::EngineError(e.to_string())
}

fn from_image(e: ImageError) -> PortError {
    match e {
        ImageError::Limits(e) => PortError::ResourceLimit(e.to_string()),
        ImageError::Unsupported(e) => PortError::Unsupported(e.to_string()),
        e => bad(e),
    }
}

/// A file's header, and its pixels if they were asked for.
struct Contents {
    info: ImageInfo,
    stored: (u32, u32),
    pixels: Option<Pixels>,
}

pub fn decode(src: impl BufRead + Seek, budget: &Budget) -> Result<Decoded, PortError> {
    let Contents { info, stored, pixels } = read(src, Some(budget))?;
    Ok(Decoded { info, stored, pixels: pixels.expect("asked for") })
}

/// What the file is, from its header alone. Refuses a size that [`decode`] never takes.
pub fn probe(src: impl BufRead + Seek) -> Result<ImageInfo, PortError> {
    let info = read(src, None)?.info;
    Budget::check(info.width, info.height, info.depth, info.channels)?;
    Ok(info)
}

/// Reads the pixels too if there is a `budget` for them.
fn read(mut src: impl BufRead + Seek, budget: Option<&Budget>) -> Result<Contents, PortError> {
    let len = src.seek(SeekFrom::End(0)).map_err(bad)?;
    if len > MAX_FILE_BYTES {
        return Err(PortError::ResourceLimit(format!("the file is {} MiB; the limit is {}", len >> 20, MAX_FILE_BYTES >> 20)));
    }
    src.rewind().map_err(bad)?;
    let format = sniff(&mut src)?;
    src.rewind().map_err(bad)?;
    match format {
        Format::Png => png(src, budget),
        Format::Jpeg => {
            let frame = jpeg_frame(&mut src).map_err(bad)?;
            if frame.is_some_and(|f| f.components == 4) {
                return Err(cmyk("JPEG"));
            }
            // The decoder takes in all it is given at once. A height of 0 comes after the first scan.
            if budget.is_none() && frame.is_some_and(|f| f.height > 0) {
                src.rewind().map_err(bad)?;
                let end = jpeg_header_end(&mut src).map_err(bad)?;
                src.rewind().map_err(bad)?;
                let mut header = Vec::new();
                src.take(end.unwrap_or(len)).read_to_end(&mut header).map_err(bad)?;
                return through_image(JpegDecoder::new(Cursor::new(header)).map_err(from_image)?, format, None);
            }
            src.rewind().map_err(bad)?;
            through_image(JpegDecoder::new(src).map_err(from_image)?, format, budget)
        }
        Format::Tiff => tiff(src, budget),
        Format::Webp => through_image(WebPDecoder::new(src).map_err(from_image)?, format, budget),
    }
}

/// The engine would convert CMYK to RGB with a formula that ignores the embedded profile, which
/// gives wrong colours, so these files are refused.
fn cmyk(kind: &str) -> PortError {
    PortError::Unsupported(format!("CMYK {kind} files cannot be opened yet; convert the file to RGB"))
}

fn sniff(src: &mut impl Read) -> Result<Format, PortError> {
    let mut head = Vec::new();
    src.take(12).read_to_end(&mut head).map_err(bad)?;
    match head.as_slice() {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', ..] => Ok(Format::Png),
        [0xFF, 0xD8, 0xFF, ..] => Ok(Format::Jpeg),
        [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => Ok(Format::Tiff),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => Ok(Format::Webp),
        _ => Err(bad("not a PNG, JPEG, TIFF or WebP file")),
    }
}

#[derive(Clone, Copy)]
struct JpegFrame {
    height: u16,
    components: u8,
}

/// What a JPEG's frame header says; `None` if there is none (the decoder will say what is wrong). `image`
/// reports CMYK files as RGB, so this looks for itself.
fn jpeg_frame(src: &mut (impl BufRead + Seek)) -> std::io::Result<Option<JpegFrame>> {
    // SOF0 to SOF15, except DHT (C4), JPG (C8) and DAC (CC).
    let sof = |code| matches!(code, 0xC0..=0xCF) && !matches!(code, 0xC4 | 0xC8 | 0xCC);
    if jpeg_segment(src, sof)?.is_none() {
        return Ok(None);
    }
    // Precision, height, width, components.
    let mut head = [0; 6];
    match src.read_exact(&mut head) {
        Ok(()) => Ok(Some(JpegFrame { height: u16::from_be_bytes([head[1], head[2]]), components: head[5] })),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e),
    }
}

/// Where the scan data begins, from the start of the file.
fn jpeg_header_end(src: &mut (impl BufRead + Seek)) -> std::io::Result<Option<u64>> {
    let Some(len) = jpeg_segment(src, |code| code == 0xDA)? else { return Ok(None) };
    Ok(Some(src.stream_position()? + u64::from(len)))
}

/// Goes to the content of the next segment whose marker code is `wanted`, and says how long that is.
/// `None` if there is none before the scan data.
fn jpeg_segment(src: &mut (impl BufRead + Seek), wanted: impl Fn(u8) -> bool) -> std::io::Result<Option<u16>> {
    fn byte(src: &mut impl Read) -> std::io::Result<Option<u8>> {
        let mut b = [0];
        Ok((src.read(&mut b)? == 1).then_some(b[0]))
    }
    loop {
        // To the next marker: 0xFF, any fill 0xFF, then the marker code.
        while byte(src)? != Some(0xFF) {
            if src.fill_buf()?.is_empty() {
                return Ok(None);
            }
        }
        let mut code = byte(src)?;
        while code == Some(0xFF) {
            code = byte(src)?;
        }
        match code {
            None => return Ok(None),
            // No length: stuffed zero, TEM, restart markers, start of image.
            Some(0x00 | 0x01 | 0xD0..=0xD8) => {}
            Some(code) => {
                let is_wanted = wanted(code);
                // Start of scan or end of image.
                if matches!(code, 0xD9 | 0xDA) && !is_wanted {
                    return Ok(None);
                }
                let (Some(hi), Some(lo)) = (byte(src)?, byte(src)?) else { return Ok(None) };
                let len = u16::from_be_bytes([hi, lo]).max(2) - 2;
                if is_wanted {
                    return Ok(Some(len));
                }
                src.seek_relative(i64::from(len))?;
            }
        }
    }
}

fn checked_icc(icc: Option<Vec<u8>>) -> Result<Option<Vec<u8>>, PortError> {
    match icc {
        Some(p) if p.len() > MAX_ICC_BYTES => {
            Err(PortError::ResourceLimit(format!("the ICC profile is {} KiB; the limit is {}", p.len() >> 10, MAX_ICC_BYTES >> 10)))
        }
        icc => Ok(icc.filter(|p| !p.is_empty())),
    }
}

fn info(
    format: Format,
    stored: (u32, u32),
    depth: Depth,
    channels: Channels,
    colour: Colour,
    orientation: Option<Orientation>,
) -> ImageInfo {
    let orientation = orientation.unwrap_or(Orientation::NoTransforms).to_exif();
    // 5 to 8 swap rows and columns.
    let (width, height) = if orientation >= 5 { (stored.1, stored.0) } else { stored };
    ImageInfo { format, width, height, depth, channels, colour, orientation }
}

fn through_image(mut d: impl ImageDecoder, format: Format, budget: Option<&Budget>) -> Result<Contents, PortError> {
    let stored = d.dimensions();
    let (channels, depth) = match d.color_type() {
        ColorType::L8 => (Channels::Gray, Depth::U8),
        ColorType::La8 => (Channels::GrayAlpha, Depth::U8),
        ColorType::Rgb8 => (Channels::Rgb, Depth::U8),
        ColorType::Rgba8 => (Channels::Rgba, Depth::U8),
        ColorType::L16 => (Channels::Gray, Depth::U16),
        ColorType::La16 => (Channels::GrayAlpha, Depth::U16),
        ColorType::Rgb16 => (Channels::Rgb, Depth::U16),
        ColorType::Rgba16 => (Channels::Rgba, Depth::U16),
        ColorType::Rgb32F => (Channels::Rgb, Depth::F32),
        ColorType::Rgba32F => (Channels::Rgba, Depth::F32),
        other => return Err(PortError::Unsupported(format!("pixel type {other:?}"))),
    };
    let mut pixels = budget.map(|b| b.alloc(stored.0, stored.1, depth, channels)).transpose()?;
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(2 * MAX_PIXEL_BYTES);
    d.set_limits(limits).map_err(from_image)?;
    let colour = Colour { icc: checked_icc(d.icc_profile().map_err(from_image)?)?, ..Colour::default() };
    // Broken EXIF must not stop the pixels from opening.
    let orientation = d.orientation().ok();
    if let Some(pixels) = &mut pixels {
        d.read_image(&mut pixels.bytes).map_err(from_image)?;
    }
    Ok(Contents { info: info(format, stored, depth, channels, colour, orientation), stored, pixels })
}

fn tiff(mut src: impl BufRead + Seek, budget: Option<&Budget>) -> Result<Contents, PortError> {
    use tiff::{ColorType, decoder::Decoder, tags::Tag};
    let mut peek = Decoder::new(&mut src).map_err(bad)?;
    if matches!(peek.colortype(), Ok(ColorType::CMYK(_) | ColorType::CMYKA(_))) {
        return Err(cmyk("TIFF"));
    }
    // ExtraSamples 1: colour is premultiplied by alpha. Tiles are straight.
    let premultiplied =
        peek.find_tag(Tag::ExtraSamples).ok().flatten().and_then(|v| v.into_u16_vec().ok()).is_some_and(|v| v.first() == Some(&1));
    // Read here because `image` caps tags at the size of the pixels, which drops the profile of a
    // small image without a word.
    let icc = match peek.find_tag(Tag::IccProfile).map_err(bad)? {
        Some(v) => checked_icc(Some(v.into_u8_vec().map_err(bad)?))?,
        None => None,
    };
    drop(peek);
    src.rewind().map_err(bad)?;
    let mut d = through_image(TiffDecoder::new(src).map_err(from_image)?, Format::Tiff, budget)?;
    d.info.colour.icc = icc;
    if let Some(pixels) = d.pixels.as_mut().filter(|_| premultiplied) {
        unpremultiply(&mut pixels.bytes, d.info.depth, d.info.channels);
    }
    Ok(d)
}

fn unpremultiply(bytes: &mut [u8], depth: Depth, channels: Channels) {
    if !matches!(channels, Channels::GrayAlpha | Channels::Rgba) {
        return;
    }
    let n = channels.count();
    match depth {
        Depth::U8 => {
            for px in bytes.chunks_exact_mut(n) {
                let a = u32::from(px[n - 1]);
                for c in &mut px[..n - 1] {
                    *c = (u32::from(*c) * 255 + a / 2).checked_div(a).unwrap_or(0).min(255) as u8;
                }
            }
        }
        Depth::U16 => {
            for px in bytes.as_chunks_mut::<2>().0.chunks_exact_mut(n) {
                let a = u64::from(u16::from_ne_bytes(px[n - 1]));
                for c in &mut px[..n - 1] {
                    let v = (u64::from(u16::from_ne_bytes(*c)) * 65535 + a / 2).checked_div(a).unwrap_or(0).min(65535);
                    *c = (v as u16).to_ne_bytes();
                }
            }
        }
        Depth::F32 => {
            for px in bytes.as_chunks_mut::<4>().0.chunks_exact_mut(n) {
                let a = f32::from_ne_bytes(px[n - 1]);
                for c in &mut px[..n - 1] {
                    // No clamp: float files may hold values over 1.
                    *c = if a > 0.0 { f32::from_ne_bytes(*c) / a } else { 0.0 }.to_ne_bytes();
                }
            }
        }
    }
}

fn png(src: impl BufRead + Seek, budget: Option<&Budget>) -> Result<Contents, PortError> {
    let from_png = |e: png::DecodingError| match e {
        png::DecodingError::LimitsExceeded => PortError::ResourceLimit("the PNG needs too much memory".into()),
        e => bad(e),
    };
    let mut decoder = png::Decoder::new_with_limits(src, png::Limits { bytes: MAX_PIXEL_BYTES as usize });
    // Palette to RGB, sub-byte grey to 8 bit, tRNS to alpha.
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(from_png)?;
    let (color, bits) = reader.output_color_type();
    let depth = if bits == png::BitDepth::Sixteen { Depth::U16 } else { Depth::U8 };
    let channels = match color {
        png::ColorType::Grayscale => Channels::Gray,
        png::ColorType::GrayscaleAlpha => Channels::GrayAlpha,
        png::ColorType::Rgb => Channels::Rgb,
        png::ColorType::Rgba => Channels::Rgba,
        png::ColorType::Indexed => return Err(bad("the palette was not expanded")),
    };
    let i = reader.info();
    let stored = (i.width, i.height);
    let icc = checked_icc(i.icc_profile.as_ref().map(|p| p.to_vec()))?;
    let colour = Colour {
        srgb_intent: i.srgb.filter(|_| icc.is_none()).map(|s| s as u8),
        icc,
        gama: i.gama_chunk.map(|g| g.into_scaled()),
        chrm: i.chrm_chunk.map(|c| [c.white, c.red, c.green, c.blue].map(|(x, y)| [x.into_scaled(), y.into_scaled()])).map(|c| {
            let [[a, b], [c, d], [e, f], [g, h]] = c;
            [a, b, c, d, e, f, g, h]
        }),
        cicp: i
            .coding_independent_code_points
            .map(|c| [c.color_primaries, c.transfer_function, c.matrix_coefficients, u8::from(c.is_video_full_range_image)]),
    };
    let orientation = i.exif_metadata.as_ref().and_then(|e| Orientation::from_exif_chunk(e));
    let info = info(Format::Png, stored, depth, channels, colour, orientation);
    let Some(budget) = budget else { return Ok(Contents { info, stored, pixels: None }) };
    let mut pixels = budget.alloc(stored.0, stored.1, depth, channels)?;
    if reader.output_buffer_size() != Some(pixels.bytes.len()) {
        return Err(bad("the PNG's rows do not match its header"));
    }
    reader.next_frame(&mut pixels.bytes).map_err(from_png)?;
    if depth == Depth::U16 {
        for s in pixels.bytes.as_chunks_mut::<2>().0 {
            *s = u16::from_be_bytes(*s).to_ne_bytes();
        }
    }
    Ok(Contents { info, stored, pixels: Some(pixels) })
}
