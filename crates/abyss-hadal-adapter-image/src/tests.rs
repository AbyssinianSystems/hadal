// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Codec tests in memory, without the harness. The port's conformance suite covers the same
//! engine through real handles, leases and processes.

use super::*;
use crate::decode::{decode, probe};
use abyss_hadal_port_image::{Channels, Colour, EncodeFormat, EncodeSpec, Format, MAX_ICC_BYTES, tiles as grid};
use image::ImageEncoder;
use std::io::Cursor;

const W: u32 = 300;
const H: u32 = 270;

/// An RGBA sample in 0..=1, different for each pixel and channel.
fn sample(x: u32, y: u32, c: usize) -> f64 {
    [
        f64::from(x) / f64::from(W),
        f64::from(y) / f64::from(H),
        f64::from((x * 7 + y * 13) % 97) / 96.0,
        f64::from(50 + (x + y) % 200) / 255.0,
    ][c]
}

fn put(depth: Depth, v: f64) -> Vec<u8> {
    match depth {
        Depth::U8 => vec![(v * 255.0).round() as u8],
        Depth::U16 => ((v * 65535.0).round() as u16).to_ne_bytes().into(),
        // Past 1 as well: float files are not clamped.
        Depth::F32 => ((v * 4.0) as f32).to_ne_bytes().into(),
    }
}

/// What tile (tx, ty) must hold after a file with `channels` was read back.
fn expected(depth: Depth, channels: Channels, tx: u32, ty: u32) -> Vec<u8> {
    use abyss_hadal_port_image::TILE;
    let mut out = vec![];
    for y in ty * TILE..(ty + 1) * TILE {
        for x in tx * TILE..(tx + 1) * TILE {
            for c in 0..4 {
                let has_alpha = matches!(channels, Channels::GrayAlpha | Channels::Rgba);
                out.extend(if x >= W || y >= H {
                    vec![0; depth.sample_bytes()]
                } else if c == 3 && !has_alpha {
                    if depth == Depth::F32 { 1.0f32.to_ne_bytes().into() } else { put(depth, 1.0) }
                } else if c < 3 && channels.count() < 3 {
                    put(depth, sample(x, y, 0))
                } else {
                    put(depth, sample(x, y, c))
                });
            }
        }
    }
    out
}

fn spec(format: EncodeFormat, depth: Depth, channels: Channels) -> EncodeSpec {
    EncodeSpec { format, width: W, height: H, depth, channels, colour: Colour::default() }
}

fn encode(spec: EncodeSpec) -> Result<Vec<u8>, PortError> {
    let (depth, size) = (spec.depth, (spec.width, spec.height));
    let mut canvas = Canvas::new(spec, &Budget::default())?;
    for (tx, ty) in grid(size.0, size.1) {
        canvas.write_tile(tx, ty, &expected(depth, Channels::Rgba, tx, ty));
    }
    let mut out = Cursor::new(vec![]);
    let n = canvas.finish(&mut out)?;
    assert_eq!(n, out.get_ref().len() as u64);
    Ok(out.into_inner())
}

fn open(bytes: &[u8]) -> Result<Decoded, PortError> {
    let d = decode(Cursor::new(bytes), &Budget::default())?;
    assert_eq!(probe(Cursor::new(bytes)).unwrap(), d.info, "a probe says the same");
    Ok(d)
}

fn tile(d: &Decoded, tx: u32, ty: u32) -> Vec<u8> {
    let mut out = vec![0xAA; d.info.depth.tile_bytes()];
    tiles::read(d, tx, ty, &mut out);
    out
}

#[test]
fn lossless_formats_round_trip_every_depth_and_channel_layout() {
    use Channels::*;
    let png = [Depth::U8, Depth::U16].into_iter().flat_map(|d| [Gray, GrayAlpha, Rgb, Rgba].map(|c| (EncodeFormat::Png, d, c)));
    let tiff = [Depth::U8, Depth::U16].into_iter().flat_map(|d| [Gray, Rgb, Rgba].map(|c| (EncodeFormat::Tiff, d, c)));
    let float = [Rgb, Rgba].map(|c| (EncodeFormat::Tiff, Depth::F32, c));
    let webp = [Rgb, Rgba].map(|c| (EncodeFormat::WebpLossless, Depth::U8, c));
    for (format, depth, channels) in png.chain(tiff).chain(float).chain(webp) {
        let what = format!("{format:?} {depth:?} {channels:?}");
        let d = open(&encode(spec(format, depth, channels)).unwrap()).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!((d.info.width, d.info.height, d.info.depth, d.info.channels), (W, H, depth, channels), "{what}");
        for (tx, ty) in grid(W, H) {
            assert!(tile(&d, tx, ty) == expected(depth, channels, tx, ty), "{what}: tile ({tx}, {ty}) differs");
        }
    }
}

#[test]
fn lossy_formats_stay_close_and_keep_the_size() {
    for (format, kind, channels) in [
        (EncodeFormat::Jpeg { quality: 95 }, Format::Jpeg, Channels::Rgb),
        (EncodeFormat::Jpeg { quality: 95 }, Format::Jpeg, Channels::Gray),
        (EncodeFormat::WebpLossy { quality: 95 }, Format::Webp, Channels::Rgb),
        (EncodeFormat::WebpLossy { quality: 95 }, Format::Webp, Channels::Rgba),
    ] {
        // Smooth content: the test pattern's blue channel is noise, which lossy coding smears.
        let mut canvas = Canvas::new(spec(format, Depth::U8, channels), &Budget::default()).unwrap();
        let smooth = |tx: u32, ty: u32| {
            let mut t = expected(Depth::U8, Channels::Rgba, tx, ty);
            t.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[2] = p[0]);
            t
        };
        grid(W, H).for_each(|(tx, ty)| canvas.write_tile(tx, ty, &smooth(tx, ty)));
        let mut out = Cursor::new(vec![]);
        canvas.finish(&mut out).unwrap();
        let d = open(out.get_ref()).unwrap();
        assert_eq!((d.info.format, d.info.width, d.info.height, d.info.channels), (kind, W, H, channels));
        let (got, want) = (tile(&d, 0, 0), smooth(0, 0));
        let sum: u64 = got.as_chunks::<4>().0.iter().zip(want.as_chunks::<4>().0).map(|(g, w)| u64::from(g[0].abs_diff(w[0]))).sum();
        let mean = sum as f64 / (256.0 * 256.0);
        assert!(mean < 4.0, "{format:?} {channels:?}: mean red error {mean}");
    }
}

#[test]
fn colour_data_survives_exactly() {
    let png = |colour: Colour| {
        let s = EncodeSpec { colour: colour.clone(), ..spec(EncodeFormat::Png, Depth::U8, Channels::Rgb) };
        assert_eq!(open(&encode(s).unwrap()).unwrap().info.colour, colour);
    };
    // Adobe RGB's gamma and primaries, then the exact sRGB ones next to an intent.
    let (gama, chrm) = (Some(45470), Some([31270, 32900, 64000, 33000, 21000, 71000, 15000, 6000]));
    png(Colour { gama, chrm, ..Colour::default() });
    png(Colour { srgb_intent: Some(1), gama: Some(45455), ..Colour::default() });
    png(Colour { cicp: Some([9, 16, 0, 1]), ..Colour::default() });
    png(Colour { icc: Some(vec![7; 5000]), gama, chrm, ..Colour::default() });
    let icc = Colour { icc: Some((0..100_000u32).map(|i| (i % 251) as u8).collect()), ..Colour::default() };
    for format in
        [EncodeFormat::Jpeg { quality: 80 }, EncodeFormat::Tiff, EncodeFormat::WebpLossless, EncodeFormat::WebpLossy { quality: 80 }]
    {
        let s = EncodeSpec { colour: icc.clone(), ..spec(format, Depth::U8, Channels::Rgb) };
        assert!(open(&encode(s).unwrap()).unwrap().info.colour == icc, "{format:?}");
    }
}

#[test]
fn specs_a_format_cannot_hold_are_refused() {
    use Channels::*;
    let jpeg = EncodeFormat::Jpeg { quality: 90 };
    let unsupported = [
        spec(EncodeFormat::Png, Depth::F32, Rgb),
        spec(jpeg, Depth::U16, Rgb),
        spec(jpeg, Depth::U8, Rgba),
        spec(EncodeFormat::WebpLossless, Depth::U16, Rgb),
        spec(EncodeFormat::Tiff, Depth::U8, GrayAlpha),
        spec(EncodeFormat::Tiff, Depth::F32, Gray),
        EncodeSpec { width: 70_000, height: 1, ..spec(jpeg, Depth::U8, Rgb) },
        EncodeSpec { width: 16_385, height: 1, ..spec(EncodeFormat::WebpLossless, Depth::U8, Rgb) },
        EncodeSpec { colour: Colour { gama: Some(45455), ..Colour::default() }, ..spec(jpeg, Depth::U8, Rgb) },
        EncodeSpec { colour: Colour { cicp: Some([9, 16, 0, 1]), ..Colour::default() }, ..spec(EncodeFormat::Tiff, Depth::U8, Rgb) },
    ];
    for s in unsupported {
        assert!(matches!(encode(s.clone()), Err(PortError::Unsupported(_))), "{s:?}");
    }
    let invalid = [
        spec(EncodeFormat::Jpeg { quality: 0 }, Depth::U8, Rgb),
        spec(EncodeFormat::WebpLossy { quality: 101 }, Depth::U8, Rgb),
        EncodeSpec { colour: Colour { srgb_intent: Some(4), ..Colour::default() }, ..spec(EncodeFormat::Png, Depth::U8, Rgb) },
        EncodeSpec {
            colour: Colour { icc: Some(vec![1]), srgb_intent: Some(0), ..Colour::default() },
            ..spec(EncodeFormat::Png, Depth::U8, Rgb)
        },
        EncodeSpec {
            colour: Colour { icc: Some(vec![1; MAX_ICC_BYTES + 1]), ..Colour::default() },
            ..spec(EncodeFormat::Png, Depth::U8, Rgb)
        },
    ];
    for s in invalid {
        assert!(matches!(encode(s), Err(PortError::InvalidRequest(_))));
    }
    // An sRGB intent is what an untagged file means, so JPEG takes it.
    let srgb = Colour { srgb_intent: Some(0), gama: Some(45455), ..Colour::default() };
    encode(EncodeSpec { colour: srgb, ..spec(jpeg, Depth::U8, Rgb) }).unwrap();
}

#[test]
fn an_encode_with_missing_tiles_is_refused() {
    let mut canvas = Canvas::new(spec(EncodeFormat::Png, Depth::U8, Channels::Rgb), &Budget::default()).unwrap();
    canvas.write_tile(0, 0, &expected(Depth::U8, Channels::Rgba, 0, 0));
    let Err(PortError::InvalidRequest(why)) = canvas.finish(Cursor::new(vec![])) else { panic!("accepted") };
    assert!(why.contains("1 of 4"), "{why}");
}

/// A minimal EXIF block holding only the orientation tag.
fn exif(orientation: u8) -> Vec<u8> {
    let mut e = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
    e.extend([orientation, 0, 0, 0, 0, 0, 0, 0]);
    e
}

#[test]
fn exif_orientation_is_applied() {
    let (w, h) = (5u32, 3u32);
    let src = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8 * 40, y as u8 * 80, 9]));
    for o in 1..=8 {
        let mut file = vec![];
        let mut e = image::codecs::webp::WebPEncoder::new_lossless(&mut file);
        e.set_exif_metadata(exif(o)).unwrap();
        e.write_image(&src, w, h, image::ExtendedColorType::Rgb8).unwrap();
        let d = open(&file).unwrap();
        // The `image` crate's own rotation is the reference.
        let mut want = image::DynamicImage::ImageRgb8(src.clone());
        want.apply_orientation(image::metadata::Orientation::from_exif(o).unwrap());
        let want = want.into_rgba8();
        assert_eq!((d.info.orientation, d.info.width, d.info.height), (o, want.width(), want.height()));
        let t = tile(&d, 0, 0);
        for (x, y, p) in want.enumerate_pixels() {
            let i = ((y * 256 + x) * 4) as usize;
            assert_eq!(t[i..i + 4], p.0, "orientation {o} at ({x}, {y})");
        }
    }
}

#[test]
fn palette_and_low_bit_pngs_expand() {
    let mut file = vec![];
    let mut e = png::Encoder::new(&mut file, 2, 1);
    e.set_color(png::ColorType::Indexed);
    e.set_depth(png::BitDepth::One);
    e.set_palette(vec![1, 2, 3, 200, 100, 50]);
    e.set_trns(vec![255, 128]);
    e.write_header().unwrap().write_image_data(&[0b0100_0000]).unwrap();
    let d = open(&file).unwrap();
    assert_eq!((d.info.depth, d.info.channels), (Depth::U8, Channels::Rgba));
    assert_eq!(tile(&d, 0, 0)[..8], [1, 2, 3, 255, 200, 100, 50, 128]);
}

#[test]
fn premultiplied_tiff_alpha_becomes_straight() {
    use tiff::{encoder::TiffEncoder, encoder::colortype, tags::Tag};
    let mut file = Cursor::new(vec![]);
    let mut e = TiffEncoder::new(&mut file).unwrap();
    let mut img = e.new_image::<colortype::RGBA8>(2, 1).unwrap();
    img.encoder().write_tag(Tag::ExtraSamples, &[1u16][..]).unwrap();
    img.write_data(&[100, 50, 0, 128, 0, 0, 0, 0]).unwrap();
    let d = open(file.get_ref()).unwrap();
    assert_eq!(tile(&d, 0, 0)[..8], [199, 100, 0, 128, 0, 0, 0, 0]);
}

#[test]
fn cmyk_files_are_refused_not_converted() {
    let mut file = Cursor::new(vec![]);
    let mut e = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
    e.write_image::<tiff::encoder::colortype::CMYK8>(1, 1, &[1, 2, 3, 4]).unwrap();
    // Start of image, a comment, then a four-component frame header.
    let jpeg = b"\xFF\xD8\xFF\xFE\x00\x04hi\xFF\xC0\x00\x14\x08\x00\x01\x00\x01\x04\x01\x11\0\x02\x11\0\x03\x11\0\x04\x11\0";
    for bytes in [file.get_ref().as_slice(), jpeg] {
        let Err(PortError::Unsupported(why)) = open(bytes) else { panic!("a CMYK file was not refused") };
        assert!(why.contains("CMYK"), "{why}");
    }
}

#[test]
fn broken_files_are_errors_not_panics() {
    let refused = |b: &[u8]| matches!(open(b), Err(PortError::EngineError(_)));
    for garbage in
        [&b""[..], b"GIF89a", b"\x89PNG\r\n\x1a\n", b"\xFF\xD8\xFF", b"\xFF\xD8\xFF\xFF\xFF", b"II*\0\xFF\xFF\xFF\xFF", b"RIFF\0\0\0\0WEBP"]
    {
        assert!(refused(garbage), "{garbage:?}");
    }
    for format in [EncodeFormat::Png, EncodeFormat::Tiff, EncodeFormat::WebpLossless] {
        let file = encode(spec(format, Depth::U8, Channels::Rgb)).unwrap();
        assert!(refused(&file[..file.len() / 2]), "{format:?} cut in half");
    }
    // Any single damaged byte in the headers: refused or opened, never a panic.
    for format in [EncodeFormat::Png, EncodeFormat::Tiff, EncodeFormat::WebpLossless, EncodeFormat::Jpeg { quality: 50 }] {
        let s = EncodeSpec { width: 9, height: 7, ..spec(format, Depth::U8, Channels::Rgb) };
        let file = encode(s).unwrap();
        for i in 0..file.len().min(400) {
            let mut f = file.clone();
            f[i] ^= 0xFF;
            let _ = open(&f);
        }
    }
}

#[test]
fn a_huge_header_is_refused_before_allocating() {
    let mut file = vec![];
    let mut e = png::Encoder::new(&mut file, 20_000, 20_000);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_chunk(png::chunk::IDAT, &[]).unwrap();
    assert!(file.len() < 100);
    let Err(PortError::ResourceLimit(why)) = open(&file) else { panic!("a 400 MP header was accepted") };
    assert!(why.contains("too large") && why.contains("20000 x 20000"), "{why}");
    let Err(PortError::ResourceLimit(probed)) = probe(Cursor::new(&file)) else { panic!("a probe accepted it") };
    assert_eq!(probed, why);
}

/// Counts what is read of a file.
struct Counting<'a>(Cursor<&'a [u8]>, &'a std::cell::Cell<usize>);

impl std::io::Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.set(self.1.get() + n);
        Ok(n)
    }
}

impl std::io::Seek for Counting<'_> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

#[test]
fn a_probe_reads_only_the_header() {
    let all = [EncodeFormat::Png, EncodeFormat::Jpeg { quality: 90 }, EncodeFormat::Tiff, EncodeFormat::WebpLossless];
    for format in all {
        let mut file = encode(spec(format, Depth::U8, Channels::Rgb)).unwrap();
        let info = open(&file).unwrap().info;
        // More of it than any reader's buffers hold.
        file.resize(file.len() + (1 << 20), 0);
        let read = std::cell::Cell::new(0);
        let src = std::io::BufReader::new(Counting(Cursor::new(&file), &read));
        assert_eq!(probe(src).unwrap(), info);
        assert!(read.get() < 100_000, "{format:?}: {} bytes", read.get());
    }
}

#[test]
fn arguments_must_match_a_bundled_manifest() {
    let args = |extra: &[&str]| AdapterArgs {
        extra: extra.iter().map(|s| s.to_string()).collect(),
        ..AdapterArgs::parse(["--socket", "x", "--parent", "1"].map(String::from)).unwrap()
    };
    for (extra, file) in
        [(&[][..], "image.toml"), (&["--debug-ops"], "image-debug.toml"), (&["--fake-major", "2"], "image-fake-major.toml")]
    {
        let bytes = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap();
        assert_eq!(ImageEngine::from_args(&args(extra)).unwrap().hello().manifest_hash, fnv1a64(&bytes), "{file}");
    }
    assert!(ImageEngine::from_args(&args(&["--nope"])).is_err());
}
