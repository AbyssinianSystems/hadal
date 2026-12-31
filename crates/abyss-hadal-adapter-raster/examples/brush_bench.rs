// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! How long a frame takes while painting, through the port as an app does it.
//!
//! ```text
//! cargo run --release -p abyss-hadal-adapter-raster --example brush_bench -- \
//!     [--size PX] [--speed PX_PER_SECOND] [--spacing PERCENT] [--frames N] [--gpu N | --auto] [--moves]
//! ```
//!
//! Five layers of 3840 x 2160, the stroke on the middle one. A frame is what comes in during 1/60 s from a
//! pen that reports 120 times a second, then every tile it changed, composited and copied out. An app adds its
//! own upload to the screen.
//!
//! The adapter runs in this process, so a frame leaves out the socket: tiles go through the same shared
//! memory. `--gpu 0` runs on the first GPU, software ones included. `--auto` runs
//! on what Automatic picks, which may paint small strokes on the CPU.
//!
//! `--moves` paints as `hadal --bench-paint` does instead, one move every 1/60 s with a pause between, and
//! keeps the moves apart that reach tiles the stroke has not been on.

use abyss_hadal_adapter_raster::RasterEngine;
use abyss_hadal_port_raster::{
    BlendMode, BrushImage, ColorSpace, Content, Depth, DocSpec, Graph, Layer, LayerId, Plane, RasterClient, RasterDoc, RasterPort, TILE,
    tiles_under,
};
use brush_model::{Brush, Grain, Join, Point, Setting, Setup};
use port_harness::adapter::Handler;
use port_harness::device::DeviceChoice;
use port_harness::supervisor::Launch;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIZE: (u32, u32) = (3840, 2160);
/// 60 Hz.
const BUDGET_MS: f64 = 1000.0 / 60.0;
const PAINTED: LayerId = LayerId(3);

/// Smooth gradients with a little noise; soft alpha on every layer but the first.
fn picture(n: u32, tx: u32, ty: u32) -> Arc<[u8]> {
    let mut out = Vec::with_capacity((TILE * TILE * 4) as usize);
    for i in 0..TILE * TILE {
        let (x, y) = (tx * TILE + i % TILE, ty * TILE + i / TILE);
        let noise = (x * 31 + y * 17 + n * 97) as u8 & 15;
        let shade = (x / 16 + y / 8 * (n + 1)) as u8;
        out.extend([shade ^ noise, shade.wrapping_add(80), 255 - shade, if n == 0 { 255 } else { (x / 12) as u8 }]);
    }
    out.into()
}

/// A large wave over the canvas, there and back.
fn at(i: usize, speed: f32) -> Point {
    let along = i as f32 * speed / 120.0;
    let x = 300.0 + 3200.0 - (along % 6400.0 - 3200.0).abs();
    Point { pressure: 0.8, ..Point::new(x, 1000.0 + 500.0 * (along / 700.0).sin(), i as f32 * 1000.0 / 120.0) }
}

fn brushes(size: f32, spacing: f32) -> Vec<(&'static str, Brush, [Option<BrushImage>; 3])> {
    let base = || Brush {
        color: [0.8, 0.3, 0.1],
        ..Brush::default().with(Setting::Size, size).with(Setting::Flow, 0.5).with(Setting::Spacing, spacing)
    };
    let paper = (0..512 * 512u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let paper = BrushImage { width: 512, height: 512, px: paper };
    let grain = Some(Grain { image: "paper".into(), scale: 1.0, moves: false, join: Join::Multiply });
    vec![
        ("hard round", base().with(Setting::Hardness, 1.0), [None, None, None]),
        ("soft round", base().with(Setting::Hardness, 0.0), [None, None, None]),
        ("paper grain", Brush { grain, ..base() }, [None, None, Some(paper)]),
        ("smudge", base().with(Setting::Smudge, 0.7), [None, None, None]),
        ("pigment", Brush { pigment: true, ..base() }, [None, None, None]),
        ("pigment in the wet", Brush { pigment: true, ..base().with(Setting::Smudge, 0.7) }, [None, None, None]),
    ]
}

#[tokio::main]
async fn main() {
    let (mut size, mut speed, mut spacing, mut frames, mut gpu) = (250.0, 1500.0, 0.1, 60, None);
    let (mut moves, mut auto) = (false, false);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--moves" {
            moves = true;
            continue;
        }
        if arg == "--auto" {
            auto = true;
            continue;
        }
        let value = args.next().and_then(|v| v.parse::<u16>().ok());
        match (arg.as_str(), value) {
            ("--size", Some(n)) if n > 0 => size = f32::from(n),
            ("--speed", Some(n)) if n > 0 => speed = f32::from(n),
            ("--spacing", Some(n)) if n > 0 => spacing = f32::from(n) / 100.0,
            ("--frames", Some(n)) if n > 0 => frames = usize::from(n),
            ("--gpu", Some(n)) => gpu = Some(usize::from(n)),
            _ => {
                eprintln!(
                    "usage: brush_bench [--size PX] [--speed PX_PER_SECOND] [--spacing PERCENT] [--frames N] [--gpu N | --auto] [--moves]"
                );
                std::process::exit(2);
            }
        }
    }
    // Debug operations are on for the software GPUs that come with them.
    let launch = Launch::InProcess(Arc::new(|| Box::new(RasterEngine::new(true, None)) as Box<dyn Handler<RasterPort>>));
    let rc = RasterClient::start(launch).await.expect("the adapter starts");
    let choice = match gpu {
        None if auto => DeviceChoice::Auto,
        None => DeviceChoice::Cpu { id: None, threads: None },
        Some(n) => {
            let gpus: Vec<_> = rc.devices().await.expect("devices").into_iter().filter(|d| d.kind.is_gpu()).collect();
            DeviceChoice::Gpu { id: gpus.get(n).unwrap_or_else(|| panic!("there is no GPU {n} in {gpus:?}")).id.clone() }
        }
    };
    let device = rc.use_device(choice).await.expect("the device works");

    let modes = [BlendMode::Normal, BlendMode::Screen, BlendMode::Overlay];
    let layer = |n: u32| {
        let blend = if n == 0 { BlendMode::Normal } else { modes[(n as usize - 1) % 3] };
        Layer { blend, ..Layer::new(LayerId(u64::from(n) + 1), Content::pixels([0, 0])) }
    };
    let spec = DocSpec { width: SIZE.0, height: SIZE.1, depth: Depth::U8, color_space: ColorSpace::Srgb };
    let mut doc = rc.create(spec, Graph { layers: (0..5).map(layer).collect() }).await.expect("a document");
    let grid: Vec<(u32, u32)> = (0..SIZE.1.div_ceil(TILE)).flat_map(|ty| (0..SIZE.0.div_ceil(TILE)).map(move |tx| (tx, ty))).collect();
    for n in 0..5 {
        let tiles = grid.iter().map(|&(tx, ty)| ((tx as i32, ty as i32), Some(picture(n, tx, ty)))).collect();
        rc.write_tiles(&mut doc, LayerId(u64::from(n) + 1), Plane::Pixels, tiles).await.expect("tiles");
    }
    rc.render(&mut doc, 0, &grid).await.expect("the first render");

    if moves {
        return bench_moves(&rc, &mut doc, &device.name).await;
    }
    println!("{size} px brush, a dab every {} px, {speed} px/s, on layer 3 of 5, 3840 x 2160", size * spacing);
    println!("{} ({} threads), {frames} frames, ms\n", device.name, device.threads);
    println!("| Brush | Painting, p50 | Compositing, p50 | Frame, p50 / p95 / worst | Budget |\n| --- | --- | --- | --- | --- |");
    for (name, brush, images) in brushes(size, spacing) {
        let setup = Setup { brush, ..Setup::default() };
        rc.begin_stroke(&mut doc, PAINTED, Plane::Pixels, setup, images).await.expect("a stroke");
        let (mut paint, mut show, mut all) = (vec![], vec![], vec![]);
        // The first two frames open most of the tiles, as at the start of any stroke: they count too.
        for frame in 0..frames {
            let start = Instant::now();
            let dirty = rc.add_points(&mut doc, &[at(2 * frame, speed), at(2 * frame + 1, speed)]).await.expect("points");
            let painted = start.elapsed();
            let tiles: Vec<_> = tiles_under(SIZE, 0, &dirty).into_iter().collect();
            std::hint::black_box(rc.render(&mut doc, 0, &tiles).await.expect("tiles"));
            let total = start.elapsed();
            paint.push(painted.as_secs_f64() * 1e3);
            show.push((total - painted).as_secs_f64() * 1e3);
            all.push(total.as_secs_f64() * 1e3);
        }
        rc.cancel_stroke(&mut doc).await.expect("cancel");
        [&mut paint, &mut show, &mut all].into_iter().for_each(|v| v.sort_by(f64::total_cmp));
        let at = |v: &[f64], share: f64| v[((v.len() - 1) as f64 * share).round() as usize];
        let verdict = if at(&all, 0.95) <= BUDGET_MS { "within 16.7" } else { "over 16.7" };
        println!(
            "| {name} | {:.1} | {:.1} | {:.1} / {:.1} / {:.1} | {verdict} |",
            at(&paint, 0.5),
            at(&show, 0.5),
            at(&all, 0.5),
            at(&all, 0.95),
            at(&all, 1.0)
        );
    }
}

/// The stroke of `hadal --bench-paint`.
async fn bench_moves(rc: &RasterClient, doc: &mut RasterDoc, device: &str) {
    const MOVES: usize = 300;
    let every = Duration::from_micros(16_667);
    let place = |i: usize| {
        let (w, h) = (SIZE.0 as f32, SIZE.1 as f32);
        let along = 25.0 * i as f32 % (2.0 * (w - 400.0));
        Point::new(200.0 + along.min(2.0 * (w - 400.0) - along), h / 2.0 + (i as f32 / 20.0).sin() * 300.0, i as f32 * 16.667)
    };
    let brush = Brush { color: [0.9, 0.3, 0.1], ..Brush::default().with(Setting::Size, 250.0).with(Setting::Hardness, 0.5) };
    let mut took: [[Vec<f64>; 3]; 2] = Default::default();
    // The first stroke warms everything up.
    for round in 0..2 {
        let setup = Setup { brush: brush.clone(), ..Setup::default() };
        rc.begin_stroke(doc, PAINTED, Plane::Pixels, setup, [None, None, None]).await.expect("a stroke");
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..MOVES {
            let start = Instant::now();
            let dirty = rc.add_points(doc, &[place(i)]).await.expect("points");
            let painted = start.elapsed();
            let tiles: Vec<_> = tiles_under(SIZE, 0, &dirty).into_iter().collect();
            std::hint::black_box(rc.render(doc, 0, &tiles).await.expect("tiles"));
            let total = start.elapsed();
            let new = tiles.iter().filter(|t| seen.insert(**t)).count() > 0;
            if round == 1 {
                let ms = [painted, total - painted, total].map(|t| t.as_secs_f64() * 1e3);
                took[usize::from(new)].iter_mut().zip(ms).for_each(|(v, ms)| v.push(ms));
            }
            tokio::time::sleep(every.saturating_sub(start.elapsed())).await;
        }
        rc.cancel_stroke(doc).await.expect("cancel");
    }
    println!("250 px brush, {MOVES} moves at 60 a second, on layer 3 of 5, 3840 x 2160, {device}, ms, p50 / p95 / worst\n");
    println!("| Moves | How many | Painting | Compositing | Both |\n| --- | --- | --- | --- | --- |");
    let [old, new] = &took;
    let all = [0, 1, 2].map(|i| [&old[i][..], &new[i][..]].concat());
    for (name, v) in [("on tiles it was on before", old), ("onto new tiles", new), ("all", &all)] {
        let text = |v: &Vec<f64>| {
            let mut v = v.clone();
            v.sort_by(f64::total_cmp);
            let at = |share: f64| v.get(((v.len().max(1) - 1) as f64 * share).round() as usize).copied().unwrap_or(f64::NAN);
            format!("{:.2} / {:.2} / {:.2}", at(0.5), at(0.95), at(1.0))
        };
        println!("| {name} | {} | {} | {} | {} |", v[0].len(), text(&v[0]), text(&v[1]), text(&v[2]));
    }
}
