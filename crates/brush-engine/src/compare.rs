// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whole strokes on the GPU against the same strokes on the CPU, with every setting in use.
//!
//! With no GPU the tests record SKIPPED and pass, unless `HADAL_REQUIRE_GPU=1` (CI sets it).

use crate::choices::{Case, every_pair};
use crate::gpu::Gpu;
use crate::tests::{SIZE, Sheet, everything, scenery, scribble};
use crate::{Device, Error, Target};
use brush_model::Setting;
use raster_engine::Depth;
use raster_engine::gpu::adapters;
use std::sync::Arc;

/// The first GPU, a software one if there is no other.
fn gpu(test: &str) -> Option<Arc<Gpu>> {
    let found = adapters().into_iter().next();
    let line = match &found {
        Some(a) => format!("ran `brush-engine {test}` on {} ({:?}, {})", a.name, a.kind, a.driver),
        None => format!("SKIPPED `brush-engine {test}`: no GPU; unverified on this machine"),
    };
    eprintln!("{line}");
    // Where a green run on GitHub shows what it ran on.
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY")
        && let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(path)
    {
        let _ = std::io::Write::write_all(&mut f, format!("- GPU: {line}\n").as_bytes());
    }
    assert!(found.is_some() || std::env::var("HADAL_REQUIRE_GPU").as_deref() != Ok("1"), "no GPU");
    let raster = raster_engine::gpu::Gpu::open(&found?).unwrap();
    Some(Gpu::new(raster).unwrap())
}

/// How far apart two straight pixels are in each channel, colours by how much they cover. Alpha counts
/// once, not again in the colours: a colour and its alpha are rounded apart from each other, so either or
/// both can land one step away.
fn apart(p: [f32; 4], q: [f32; 4]) -> [f32; 4] {
    let cover = p[3].max(q[3]);
    std::array::from_fn(|c| (p[c] - q[c]).abs() * if c < 3 { cover } else { 1.0 })
}

/// The largest difference of any channel, and the mean.
fn off(a: &Sheet, b: &Sheet) -> (f32, f64) {
    let (mut most, mut sum) = (0.0f32, 0.0);
    for y in 0..SIZE.1 as i32 {
        for x in 0..SIZE.0 as i32 {
            for d in apart(a.at(x, y), b.at(x, y)) {
                assert!(!d.is_nan());
                most = most.max(d);
                sum += f64::from(d);
            }
        }
    }
    (most, sum / f64::from(SIZE.0 * SIZE.1 * 4))
}

/// The tolerances of `docs/raster-engine.md`, "The brush engine": what a pixel may be off, and what all of
/// them may be on average.
fn tolerance(pigment: bool, step: f32) -> (f32, f64) {
    let most = if pigment { 2.0 / 255.0 } else { 1.0 / 255.0 };
    (f32::max(most, step) + 1e-5, 2e-4)
}

/// As on Metal, 2026-12-23: 0.0042753 apart when alpha was counted in the colours too.
#[test]
fn a_step_in_colour_and_in_alpha_is_one_step() {
    let step = 1.0 / 255.0;
    let (p, q) = ([0.6, 0.0, 1.0, 0.8], [0.6 + step, 0.0, 1.0 - step, 0.8 + step]);
    let most = apart(p, q).into_iter().fold(0.0, f32::max);
    assert!((most - step).abs() < 1e-6, "{most}");
    assert!(apart(p, [0.6 + 2.0 * step, 0.0, 1.0, 0.8])[0] > 1.5 * step);
}

#[test]
fn the_gpu_paints_as_the_cpu_does() {
    let Some(gpu) = gpu("the_gpu_paints_as_the_cpu_does") else { return };
    let mut wrong = vec![];
    for (n, (name, setup, images)) in everything().into_iter().enumerate() {
        // Each with one kind of plane, in turn.
        let depth = [Depth::U8, Depth::U16, Depth::F32][n % 3];
        let step = if depth == Depth::U8 { 1.0 / 255.0 } else { 0.0 };
        let layer = Sheet { target: Target { offset: [-70, 33], ..Sheet::empty(depth).target }, ..Sheet::empty(depth) }.filled(scenery);
        let paint = |device: &Device, many| {
            let mut s = layer.clone();
            s.paint(device, &setup, images.clone(), &scribble(), many).unwrap();
            s
        };
        let on_gpu = Device::Gpu(gpu.clone());
        let (cpu, first) = (paint(&Device::Cpu { threads: 4 }, 9), paint(&on_gpu, 9));
        let ((most, mean), (may, may_mean)) = (off(&cpu, &first), tolerance(setup.brush.pigment, step));
        println!("{name}, {depth:?}: at most {most}, on average {mean}");
        if most > may || mean > may_mean {
            wrong.push(format!("{name}, {depth:?}: {most} and {mean}"));
        }
        assert!(first == paint(&on_gpu, usize::MAX), "{name}: replays bit for bit, however its points come");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Every two choices of a brush meet in one of these.
#[test]
fn the_gpu_paints_every_pair_of_choices() {
    let Some(gpu) = gpu("the_gpu_paints_every_pair_of_choices") else { return };
    let mut wrong = vec![];
    for Case { name, setup, images, layer } in every_pair() {
        let paint = |device: &Device| {
            let mut s = layer.clone();
            s.paint(device, &setup, images.clone(), &scribble(), 9).unwrap();
            s
        };
        let step = if layer.target.depth == Depth::U8 { 1.0 / 255.0 } else { 0.0 };
        let (most, mean) = off(&paint(&Device::Cpu { threads: 4 }), &paint(&Device::Gpu(gpu.clone())));
        let (may, may_mean) = tolerance(setup.brush.pigment, step);
        println!("{name}: at most {most}, on average {mean}");
        if most > may || mean > may_mean {
            wrong.push(format!("{name}: {most} and {mean}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn masks_on_the_gpu() {
    let Some(gpu) = gpu("masks_on_the_gpu") else { return };
    for depth in [Depth::U8, Depth::U16, Depth::F32] {
        for (name, setup, images) in everything().into_iter().filter(|e| ["round", "erase", "wet mix"].contains(&e.0)) {
            let layer = Sheet { target: Target { size: SIZE, offset: [9, -40], depth, outside: Some(0.7) }, ..Sheet::empty(depth) };
            let paint = |device: &Device| {
                let mut s = layer.clone();
                s.paint(device, &setup, images.clone(), &scribble(), 9).unwrap();
                s
            };
            let (cpu, on_gpu) = (paint(&Device::Cpu { threads: 4 }), paint(&Device::Gpu(gpu.clone())));
            assert!(cpu != layer);
            let worst = (0..SIZE.1 as i32)
                .flat_map(|y| (0..SIZE.0 as i32).map(move |x| (x, y)))
                .map(|(x, y)| (cpu.at(x, y)[0] - on_gpu.at(x, y)[0]).abs());
            let worst = worst.fold(0.0, f32::max);
            assert!(worst <= 1.0 / 255.0 + 1e-5, "{name}, {depth:?}: {worst}");
        }
    }
}

#[test]
fn a_lost_gpu_says_so() {
    let Some(adapter) = adapters().into_iter().next() else { return };
    let raster = raster_engine::gpu::Gpu::open(&adapter).unwrap();
    let gpu = Gpu::new(raster.clone()).unwrap();
    let (_, mut setup, images) = everything().remove(0);
    setup.brush.set(Setting::Size, 30.0);
    raster.lose();
    let done = Sheet::empty(Depth::U8).paint(&Device::Gpu(gpu), &setup, images, &scribble(), 5);
    assert!(matches!(done.err(), Some(Error::Lost(_))));
    assert!(Gpu::new(raster).is_err());
}
