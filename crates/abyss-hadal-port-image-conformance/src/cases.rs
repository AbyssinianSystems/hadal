// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The port's functional cases. Each starts its own adapter through `ImageClient`. Lossless
//! formats compare exactly; lossy ones by mean error.

use crate::{HEIGHT, ImageFixtures, SLOTS, WIDTH};
use abyss_hadal_port_image::{Channels, Colour, Depth, EncodeFormat, EncodeSpec, Format, ImageClient, ImagePort, MAX_PIXELS, TILE, tiles};
use port_harness::conformance::{Case, CaseKind, Env, Outcome, SHUTDOWN_GRACE};
use port_harness::{BoxFuture, PortError};
use std::sync::Arc;

type Body = for<'a> fn(&'a ImageFixtures, &'a ImageClient) -> BoxFuture<'a, Result<(), String>>;

struct Functional {
    name: &'static str,
    requires: &'static [&'static str],
    fx: Arc<ImageFixtures>,
    body: Body,
}

impl Case<ImagePort> for Functional {
    fn name(&self) -> &str {
        self.name
    }
    fn kind(&self) -> CaseKind {
        CaseKind::Functional
    }
    fn requires(&self) -> &[&str] {
        self.requires
    }
    fn run<'a>(&'a self, env: &'a Env<ImagePort>) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let ic = match ImageClient::start((env.launch)(), SLOTS).await {
                Ok(ic) => ic,
                Err(e) => return Outcome::Fail(format!("start: {e}")),
            };
            let mut r = (self.body)(&self.fx, &ic).await;
            if r.is_ok() && ic.client.restarts() != 0 {
                r = Err(format!("the case cost {} adapter restart(s)", ic.client.restarts()));
            }
            ic.client.shutdown(SHUTDOWN_GRACE).await;
            Outcome::from_result(r)
        })
    }
}

pub(crate) fn functional(fx: Arc<ImageFixtures>) -> Vec<Box<dyn Case<ImagePort>>> {
    let table: [(&'static str, &'static [&'static str], Body); 12] = [
        ("a PNG from another encoder opens exactly", &["image.decode.png"], |fx, ic| Box::pin(open_reference(fx, ic))),
        ("PNG round trip", &["image.decode.png", "image.encode.png"], |fx, ic| Box::pin(round_trip_png(fx, ic))),
        ("PNG 16 bit round trip", &["image.decode.png", "image.encode.png", "image.depth.u16"], |fx, ic| {
            Box::pin(lossless(fx, ic, "deep.png", EncodeFormat::Png, Depth::U16, Channels::Rgba))
        }),
        ("TIFF round trip", &["image.decode.tiff", "image.encode.tiff"], |fx, ic| {
            Box::pin(lossless(fx, ic, "a.tiff", EncodeFormat::Tiff, Depth::U8, Channels::Rgba))
        }),
        ("TIFF float round trip", &["image.decode.tiff", "image.encode.tiff", "image.depth.f32"], |fx, ic| {
            Box::pin(lossless(fx, ic, "float.tiff", EncodeFormat::Tiff, Depth::F32, Channels::Rgb))
        }),
        ("WebP lossless round trip", &["image.decode.webp", "image.encode.webp"], |fx, ic| {
            Box::pin(lossless(fx, ic, "a.webp", EncodeFormat::WebpLossless, Depth::U8, Channels::Rgba))
        }),
        ("JPEG stays close", &["image.decode.jpeg", "image.encode.jpeg"], |fx, ic| {
            Box::pin(lossy(fx, ic, "a.jpg", EncodeFormat::Jpeg { quality: 95 }))
        }),
        ("WebP lossy stays close", &["image.decode.webp", "image.encode.webp"], |fx, ic| {
            Box::pin(lossy(fx, ic, "lossy.webp", EncodeFormat::WebpLossy { quality: 95 }))
        }),
        ("a probe says what an open says", &["image.decode.png"], |fx, ic| Box::pin(probe(fx, ic))),
        ("malformed files are EngineError", &["image.decode.png"], |fx, ic| Box::pin(malformed(fx, ic))),
        ("a huge header is ResourceLimit", &["image.decode.png"], |fx, ic| Box::pin(huge(fx, ic))),
        ("a failed encode leaves the old file", &["image.encode.png"], |fx, ic| Box::pin(failed_encode(fx, ic))),
    ];
    table
        .into_iter()
        .map(|(name, requires, body)| Box::new(Functional { name, requires, fx: fx.clone(), body }) as Box<dyn Case<_>>)
        .collect()
}

/// A smooth pattern (lossy formats would smear noise), opaque only where the layout has no alpha.
fn sample(x: u32, y: u32, c: usize) -> f64 {
    [
        f64::from(x) / f64::from(WIDTH),
        f64::from(y) / f64::from(HEIGHT),
        f64::from(x + y) / f64::from(WIDTH + HEIGHT),
        f64::from(64 + x % 128) / 255.0,
    ][c]
}

/// The RGBA tile a file with `channels` (RGB or RGBA) gives back.
fn tile(depth: Depth, channels: Channels, tx: u32, ty: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(depth.tile_bytes());
    for y in ty * TILE..(ty + 1) * TILE {
        for x in tx * TILE..(tx + 1) * TILE {
            for c in 0..4 {
                let v = match c {
                    _ if x >= WIDTH || y >= HEIGHT => 0.0,
                    3 if channels == Channels::Rgb => 1.0,
                    c => sample(x, y, c),
                };
                match depth {
                    Depth::U8 => out.push((v * 255.0).round() as u8),
                    Depth::U16 => out.extend(((v * 65535.0).round() as u16).to_ne_bytes()),
                    // Colour past 1: float files are not clamped.
                    Depth::F32 => out.extend((if c == 3 { v } else { v * 4.0 } as f32).to_ne_bytes()),
                }
            }
        }
    }
    out
}

/// The test image as an 8-bit RGBA PNG, written here and not by the adapter under test.
pub(crate) fn reference_png() -> Vec<u8> {
    let mut rgba = vec![];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            rgba.extend((0..4).map(|c| (sample(x, y, c) * 255.0).round() as u8));
        }
    }
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, WIDTH, HEIGHT);
    e.set_color(png::ColorType::Rgba);
    e.write_header().and_then(|mut w| w.write_image_data(&rgba)).expect("encode in memory");
    out
}

pub(crate) fn malformed_files() -> Vec<(&'static str, Vec<u8>)> {
    let png = reference_png();
    vec![
        ("empty.png", vec![]),
        ("text.png", b"this is not an image".to_vec()),
        ("signature-only.png", png[..8].to_vec()),
        ("truncated.png", png[..png.len() / 2].to_vec()),
    ]
}

fn err(what: &str) -> impl Fn(PortError) -> String + '_ {
    move |e| format!("{what}: {e}")
}

async fn read_all(
    ic: &ImageClient,
    name: &str,
    path: &std::path::Path,
) -> Result<(abyss_hadal_port_image::ImageInfo, Vec<Vec<u8>>), String> {
    let image = ic.open(path).await.map_err(err(name))?;
    let info = image.info.clone();
    let mut out = vec![];
    for (tx, ty) in tiles(info.width, info.height) {
        let lease = ic.read_tile(&image, tx, ty).await.map_err(err("read tile"))?;
        out.push(ic.take(lease, info.depth).map_err(err("take tile"))?);
    }
    ic.close(image).await.map_err(err("close"))?;
    Ok((info, out))
}

fn same_tiles(got: &[Vec<u8>], depth: Depth, channels: Channels) -> Result<(), String> {
    for ((tx, ty), got) in tiles(WIDTH, HEIGHT).zip(got) {
        let want = tile(depth, channels, tx, ty);
        if let Some(i) = got.iter().zip(&want).position(|(a, b)| a != b) {
            let px = i / (4 * depth.sample_bytes());
            let (x, y) = (px % TILE as usize, px / TILE as usize);
            return Err(format!("tile ({tx}, {ty}) differs from pixel ({x}, {y})"));
        }
    }
    Ok(())
}

async fn open_reference(fx: &ImageFixtures, ic: &ImageClient) -> Result<(), String> {
    let (info, got) = read_all(ic, "image.png", &fx.path("image.png")).await?;
    if (info.format, info.width, info.height, info.depth, info.channels) != (Format::Png, WIDTH, HEIGHT, Depth::U8, Channels::Rgba) {
        return Err(format!("wrong info: {info:?}"));
    }
    same_tiles(&got, Depth::U8, Channels::Rgba)
}

async fn write(
    fx: &ImageFixtures,
    ic: &ImageClient,
    name: &str,
    spec: EncodeSpec,
) -> Result<(abyss_hadal_port_image::ImageInfo, Vec<Vec<u8>>), String> {
    let path = fx.path(name);
    let depth = spec.depth;
    let fill = |tx, ty, out: &mut [u8]| {
        out.copy_from_slice(&tile(depth, Channels::Rgba, tx, ty));
        Ok(())
    };
    let bytes = ic.encode(&path, spec.clone(), fill).await.map_err(err("encode"))?;
    let on_disk = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    if bytes != on_disk {
        return Err(format!("encode reported {bytes} bytes, the file has {on_disk}"));
    }
    let (info, got) = read_all(ic, name, &path).await?;
    if (info.width, info.height, info.depth, info.channels) != (WIDTH, HEIGHT, spec.depth, spec.channels) {
        return Err(format!("wrong info: {info:?}"));
    }
    if info.colour != spec.colour {
        return Err("the colour data changed".into());
    }
    Ok((info, got))
}

/// Not a real profile: the port carries profiles without reading them.
fn icc() -> Colour {
    Colour { icc: Some((0..20_000u32).map(|i| (i % 253) as u8).collect()), ..Colour::default() }
}

async fn lossless(
    fx: &ImageFixtures,
    ic: &ImageClient,
    name: &str,
    format: EncodeFormat,
    depth: Depth,
    channels: Channels,
) -> Result<(), String> {
    let spec = EncodeSpec { format, width: WIDTH, height: HEIGHT, depth, channels, colour: icc() };
    let (_, got) = write(fx, ic, name, spec).await?;
    same_tiles(&got, depth, channels)
}

async fn round_trip_png(fx: &ImageFixtures, ic: &ImageClient) -> Result<(), String> {
    lossless(fx, ic, "icc.png", EncodeFormat::Png, Depth::U8, Channels::Rgb).await?;
    // Adobe RGB as gamma and primaries, which only PNG has.
    let colour = Colour { gama: Some(45470), chrm: Some([31270, 32900, 64000, 33000, 21000, 71000, 15000, 6000]), ..Colour::default() };
    let spec = EncodeSpec { format: EncodeFormat::Png, width: WIDTH, height: HEIGHT, depth: Depth::U8, channels: Channels::Rgba, colour };
    let (_, got) = write(fx, ic, "gama.png", spec).await?;
    same_tiles(&got, Depth::U8, Channels::Rgba)
}

async fn lossy(fx: &ImageFixtures, ic: &ImageClient, name: &str, format: EncodeFormat) -> Result<(), String> {
    let spec = EncodeSpec { format, width: WIDTH, height: HEIGHT, depth: Depth::U8, channels: Channels::Rgb, colour: icc() };
    let (_, got) = write(fx, ic, name, spec).await?;
    let want = tile(Depth::U8, Channels::Rgb, 0, 0);
    let sum: u64 = got[0].iter().zip(&want).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
    let mean = sum as f64 / want.len() as f64;
    if mean > 3.0 { Err(format!("mean error {mean:.1} of 255")) } else { Ok(()) }
}

async fn probe(fx: &ImageFixtures, ic: &ImageClient) -> Result<(), String> {
    let path = fx.path("image.png");
    let said = ic.probe(&path).await.map_err(err("probe"))?;
    let (info, _) = read_all(ic, "image.png", &path).await?;
    if said != info {
        return Err(format!("a probe says {said:?}, and an open {info:?}"));
    }
    match ic.probe(&fx.path("text.png")).await {
        Err(PortError::EngineError(_)) => Ok(()),
        other => Err(format!("text.png: probe returned {other:?}, expected EngineError")),
    }
}

async fn malformed(fx: &ImageFixtures, ic: &ImageClient) -> Result<(), String> {
    for (name, _) in malformed_files() {
        match ic.open(&fx.path(name)).await {
            Err(PortError::EngineError(_)) => {}
            other => return Err(format!("{name}: open returned {other:?}, expected EngineError")),
        }
    }
    // Still serving.
    open_reference(fx, ic).await
}

async fn huge(fx: &ImageFixtures, ic: &ImageClient) -> Result<(), String> {
    let side = 20_000;
    assert!(u64::from(side) * u64::from(side) > MAX_PIXELS);
    let mut bytes = vec![];
    let mut e = png::Encoder::new(&mut bytes, side, side);
    e.set_color(png::ColorType::Rgba);
    e.write_header().and_then(|mut w| w.write_chunk(png::chunk::IDAT, &[])).map_err(|e| e.to_string())?;
    let path = fx.path("huge.png");
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    match ic.open(&path).await {
        Err(PortError::ResourceLimit(_)) => {}
        other => return Err(format!("open returned {other:?}, expected ResourceLimit")),
    }
    match ic.probe(&path).await {
        Err(PortError::ResourceLimit(_)) => Ok(()),
        other => Err(format!("probe returned {other:?}, expected ResourceLimit")),
    }
}

async fn failed_encode(fx: &ImageFixtures, ic: &ImageClient) -> Result<(), String> {
    let path = fx.path("kept.png");
    std::fs::write(&path, b"old").map_err(|e| e.to_string())?;
    let spec = |depth| EncodeSpec {
        format: EncodeFormat::Png,
        width: WIDTH,
        height: HEIGHT,
        depth,
        channels: Channels::Rgb,
        colour: Colour::default(),
    };
    // PNG has no float samples.
    match ic.encode(&path, spec(Depth::F32), |_, _, _| Ok(())).await {
        Err(PortError::Unsupported(_)) => {}
        other => return Err(format!("a float PNG returned {other:?}, expected Unsupported")),
    }
    let stop = |tx, _, _: &mut [u8]| if tx == 1 { Err(PortError::EngineError("stopped".into())) } else { Ok(()) };
    if ic.encode(&path, spec(Depth::U8), stop).await.is_ok() {
        return Err("an encode whose source failed succeeded".into());
    }
    match std::fs::read(&path) {
        Ok(b) if b == b"old" => Ok(()),
        other => Err(format!("the old file is now {:?} bytes", other.map(|b| b.len()))),
    }
}
