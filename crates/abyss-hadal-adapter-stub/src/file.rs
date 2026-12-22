// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `HSTB` stub file: magic, u32 LE width, u32 LE height, then width*height RGBA8 rows.

use abyss_hadal_port_stub::FILE_MAGIC;

pub const HEADER_LEN: usize = 12;

/// Largest pixel payload the stub accepts. The adapter holds one copy per document, against the
/// 512 MB its manifest grants.
pub const MAX_PIXEL_BYTES: u64 = 128 << 20;

/// A decoded stub image: straight-alpha sRGB RGBA8 rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Wrong magic, truncated, trailing bytes, zero size.
    Malformed(String),
    /// Well formed but bigger than the stub accepts.
    TooLarge(String),
}

/// RGBA8 bytes for `width` x `height`; u128 so no size overflows.
pub fn pixel_bytes(width: u32, height: u32) -> u128 {
    width as u128 * height as u128 * 4
}

/// Takes the file's bytes and keeps them as the pixels, so a large file is never held twice.
pub fn parse(mut bytes: Vec<u8>) -> Result<Image, ParseError> {
    let bad = |m: &str| ParseError::Malformed(m.to_string());
    if bytes.len() < HEADER_LEN {
        return Err(bad("shorter than the 12-byte header"));
    }
    if bytes[..4] != FILE_MAGIC {
        return Err(bad("not a stub file (magic is not HSTB)"));
    }
    let width = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
    let height = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
    if width == 0 || height == 0 {
        return Err(ParseError::Malformed(format!("empty image ({width}x{height})")));
    }
    let want = pixel_bytes(width, height);
    let got = (bytes.len() - HEADER_LEN) as u128;
    if got < want {
        return Err(ParseError::Malformed(format!("truncated: {width}x{height} needs {want} pixel bytes, file has {got}")));
    }
    if got > want {
        return Err(ParseError::Malformed(format!("{} trailing bytes after the pixels", got - want)));
    }
    // After the length checks: a header that lies about its size is malformed, not too large.
    if want > MAX_PIXEL_BYTES as u128 {
        return Err(ParseError::TooLarge(format!("{width}x{height} is over the stub's {MAX_PIXEL_BYTES} byte limit")));
    }
    bytes.drain(..HEADER_LEN);
    Ok(Image { width, height, rgba: bytes })
}

/// Header plus pixels. Panics if `rgba` is not `width*height*4` bytes (a caller bug).
pub fn encode(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len() as u128, pixel_bytes(width, height), "stub file pixel length does not match its size");
    let mut out = Vec::with_capacity(HEADER_LEN + rgba.len());
    out.extend_from_slice(&header(width, height));
    out.extend_from_slice(rgba);
    out
}

pub fn header(width: u32, height: u32) -> [u8; HEADER_LEN] {
    let mut h = [0; HEADER_LEN];
    h[..4].copy_from_slice(&FILE_MAGIC);
    h[4..8].copy_from_slice(&width.to_le_bytes());
    h[8..].copy_from_slice(&height.to_le_bytes());
    h
}
