// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dirty-tile re-upload benchmark (the Phase 0a dirty-tile item), headless.
//!
//! Opens the 100 MP test image offscreen at 1920x1080, lets every visible tile load, then
//! repeats a fixed set of edits. Each edit writes new pixels into the pyramid, calls
//! `CanvasRenderer::invalidate`, and prepares frames until no visible tile is stale. Per edit
//! it reports how many slots were marked and how many frames that took; per frame, the CPU cost
//! of the uploads on the calling thread (gutters, premultiply, copy to staging, and any mip rebuild
//! that cannot go to the background) and the wall time of `prepare` plus waiting for the GPU to
//! finish, which includes the transfer; per background rebuild, its wall time.
//!
//! ```text
//! cargo run --release -p gpu-canvas --example dirty_bench -- [--reps N]
//! ```
//!
//! Needs a GPU adapter (any wgpu backend). Software rasterisers (llvmpipe, lavapipe, WARP) give
//! numbers for smoke checks only.

use gpu_canvas::bench::stats;
use gpu_canvas::patterns::{LARGE, large};
use gpu_canvas::render::{CanvasFrame, CanvasId, CanvasRenderer};
use gpu_canvas::{TILE, View};
use std::time::Instant;

/// The one canvas on screen.
const CANVAS: CanvasId = CanvasId(0);
const SIZE: [f64; 2] = [1920.0, 1080.0];
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

struct Scenario {
    name: &'static str,
    /// `None` is fit to the viewport.
    zoom: Option<f64>,
    /// `[x, y, w, h]` in image pixels.
    rect: [u32; 4],
}

fn main() {
    let mut reps = 30usize;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--reps" => reps = args.next().and_then(|v| v.parse().ok()).expect("--reps N"),
            _ => {
                eprintln!("usage: dirty_bench [--reps N]");
                std::process::exit(2);
            }
        }
    }

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .expect("no GPU adapter");
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    println!("adapter: {} ({:?}, {:?}), driver {} {}", info.name, info.backend, info.device_type, info.driver, info.driver_info);

    let t = Instant::now();
    let mut pyr = large();
    pyr.build_all_levels();
    println!(
        "image: {}x{} built in {:.0} ms, viewport {}x{}, {reps} edits per scenario",
        LARGE[0],
        LARGE[1],
        t.elapsed().as_secs_f64() * 1e3,
        SIZE[0],
        SIZE[1]
    );

    let c = [LARGE[0] / 2, LARGE[1] / 2]; // 5000, 5000: inside tile 19, 136 px from its left edge
    let corner = (c[0] / TILE + 1) * TILE; // the next tile corner, 5120
    let scenarios = [
        Scenario { name: "100%: 32 px dab inside one tile", zoom: Some(1.0), rect: [c[0] + 20, c[1] + 20, 32, 32] },
        Scenario { name: "100%: 32 px dab on a tile corner", zoom: Some(1.0), rect: [corner - 16, corner - 16, 32, 32] },
        Scenario { name: "100%: 1024x16 stroke", zoom: Some(1.0), rect: [c[0] - 512, c[1], 1024, 16] },
        Scenario { name: "100%: fill the visible area", zoom: Some(1.0), rect: [c[0] - 960, c[1] - 540, 1920, 1080] },
        Scenario { name: "fit: 32 px dab", zoom: None, rect: [c[0] + 20, c[1] + 20, 32, 32] },
        Scenario { name: "fit: 2000x2000 fill", zoom: None, rect: [c[0] - 1000, c[1] - 1000, 2000, 2000] },
    ];

    let mut r = CanvasRenderer::new(&device, FORMAT);
    let img = [LARGE[0] as f64, LARGE[1] as f64];
    let wait = || device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
    for s in &scenarios {
        let zoom = s.zoom.unwrap_or_else(|| View::fit_zoom(img, SIZE));
        let view = View { center: [c[0] as f64, c[1] as f64], zoom, size: SIZE };
        // Warm up: load every visible tile.
        for _ in 0..256 {
            r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view, surround: [0.0, 0.0, 0.0, 1.0] });
            wait();
            if r.last.uploads == 0 && r.last.deferred == 0 && r.last.stale == 0 {
                break;
            }
        }
        let [x, y, w, h] = s.rect;
        let (mut marked, mut frames, mut upload_cpu, mut frame_ms, mut to_clean, mut edit_ms, mut rebuild_ms) =
            (vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
        let mut reuploads = 0;
        for rep in 0..reps {
            // Alternate colours so every edit really changes the pixels.
            let px = if rep % 2 == 0 { [250u8, 40, 200, 255] } else { [40, 220, 90, 255] };
            let block = px.repeat((w * h) as usize);
            let t = Instant::now();
            pyr.write_rgba8(x, y, w, h, &block);
            edit_ms.push(t.elapsed().as_secs_f64() * 1e3);
            let started = Instant::now();
            marked.push(r.invalidate(1, &pyr, [x, y, x + w, y + h]) as f64);
            let mut n = 0;
            loop {
                let t = Instant::now();
                r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view, surround: [0.0, 0.0, 0.0, 1.0] });
                wait();
                frame_ms.push(t.elapsed().as_secs_f64() * 1e3);
                upload_cpu.push(r.last.upload_cpu_ms);
                if r.last.rebuild_ms > 0.0 {
                    rebuild_ms.push(r.last.rebuild_ms);
                }
                reuploads += r.last.reuploads;
                n += 1;
                if r.last.stale == 0 {
                    break;
                }
            }
            frames.push(n as f64);
            to_clean.push(started.elapsed().as_secs_f64() * 1e3);
        }
        println!("\n{} (rect {w}x{h} at {x},{y}; zoom {zoom:.3}, level {})", s.name, gpu_canvas::TileCache::level_for(&pyr, zoom));
        let counts = |v: &[f64]| {
            let min = v.iter().copied().fold(f64::MAX, f64::min);
            let max = v.iter().copied().fold(f64::MIN, f64::max);
            format!("{min}..{max}")
        };
        println!("  slots marked per edit: {}; frames to clean: {}; tiles re-uploaded: {reuploads}", counts(&marked), counts(&frames));
        for (label, v) in [
            ("edit (write_rgba8, mips dropped), not part of upload", edit_ms),
            ("upload CPU per frame, calling thread (gutter + premultiply + copy to staging)", upload_cpu),
            ("background mip rebuild, wall time per job", rebuild_ms),
            ("frame: prepare + GPU wait", frame_ms),
            ("invalidate to last stale tile uploaded and drawn", to_clean),
        ] {
            println!("  {label}: {}", stats(v).map(|s| s.to_string()).unwrap_or_else(|| "no samples".into()));
        }
    }
}
