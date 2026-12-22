// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pan and zoom benchmark for the renderer alone (the "100 MP at 60 fps" item), headless.
//!
//! Replays the fixed 900-frame path from `gpu_canvas::bench::path` (the one `hadal --bench`
//! uses) over the 100 MP test image, offscreen, with no window, no toolkit and no vsync. Each
//! run starts cold: a fresh image and an empty tile cache. Frames start on a 60 Hz clock, as a
//! vsynced window would, so background mip builds and detail lag play out in real time. Per frame it measures `prepare` on
//! the calling thread and `prepare` plus a wait for the GPU, then compares both with the frame
//! budget. Because there is no compositor, focus or present in the loop, a slow frame here is
//! the renderer's own; a slow frame that shows in `hadal --bench` but never here comes from
//! outside the renderer.
//!
//! ```text
//! cargo run --release -p gpu-canvas --example pan_bench -- [--runs N] [--size WxH]
//!     [--mips renderer|background|prebuilt] [--budget TILES] [--upload-ms MS] [--frame-ms MS]
//!     [--no-pace]
//! ```
//!
//! - `--runs`: cold runs, default 5.
//! - `--size`: canvas in physical pixels, default 1920x1080. Try 3840x2160 for a 4K panel or a
//!   scale factor of 2.
//! - `--mips`: `renderer` (default) leaves every mip to the renderer's own background worker,
//!   as the shell does; `background` also runs `build_all_levels` on another thread from frame
//!   0 (the shell before 2026-12-19: two builders at once); `prebuilt` builds them first, so
//!   no mip work overlaps the frames (a control).
//! - `--budget`: most tile uploads per frame, default the renderer's (32).
//! - `--upload-ms`: upload CPU the renderer aims for per frame, default the renderer's (4). When
//!   upload frames cost more, it uploads fewer tiles a frame (never under 4). A large value
//!   turns the time limit off, which gives the fixed count used before it existed.
//! - `--frame-ms`: the frame budget and pacing period, default 16.67 (60 Hz).
//! - `--no-pace`: start each frame as soon as the last one ends (the path then plays out in
//!   well under a second on a fast GPU, so mip and detail timings stop meaning anything).
//!
//! Waiting for the GPU after every frame serialises CPU and GPU work, which a real frame loop
//! overlaps, so "prepare + GPU wait" is an upper bound on one frame's cost. Needs a GPU adapter
//! (any wgpu backend). Software rasterisers (llvmpipe, lavapipe, WARP) give numbers for smoke
//! checks only.

use gpu_canvas::bench::{self, stats};
use gpu_canvas::patterns::{LARGE, large};
use gpu_canvas::render::{CanvasFrame, CanvasId, CanvasRenderer, FrameInfo};
use gpu_canvas::{TileCache, View};
use std::sync::Arc;
use std::time::Instant;

/// The one canvas on screen.
const CANVAS: CanvasId = CanvasId(0);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Clone, Copy, PartialEq)]
enum Mips {
    Renderer,
    Background,
    Prebuilt,
}

struct Frame {
    /// When the frame started, from the run's first frame.
    at_ms: f64,
    prepare_ms: f64,
    total_ms: f64,
    info: FrameInfo,
}

fn usage() -> ! {
    eprintln!(
        "usage: pan_bench [--runs N] [--size WxH] [--mips renderer|background|prebuilt] [--budget TILES] [--upload-ms MS] [--frame-ms MS] [--no-pace]"
    );
    std::process::exit(2);
}

fn main() {
    let (mut runs, mut size, mut mips, mut budget, mut upload_ms, mut frame_ms, mut pace) =
        (5usize, [1920.0, 1080.0], Mips::Renderer, None, None, 1000.0 / 60.0, true);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = || args.next().unwrap_or_else(|| usage());
        match a.as_str() {
            "--runs" => runs = val().parse().unwrap_or_else(|_| usage()),
            "--size" => {
                let v = val();
                let (w, h) = v.split_once('x').unwrap_or_else(|| usage());
                size = [w.parse().unwrap_or_else(|_| usage()), h.parse().unwrap_or_else(|_| usage())];
            }
            "--mips" => {
                mips = match val().as_str() {
                    "renderer" => Mips::Renderer,
                    "background" => Mips::Background,
                    "prebuilt" => Mips::Prebuilt,
                    _ => usage(),
                }
            }
            "--budget" => budget = Some(val().parse::<usize>().unwrap_or_else(|_| usage())),
            "--upload-ms" => upload_ms = Some(val().parse::<f64>().unwrap_or_else(|_| usage())),
            "--frame-ms" => frame_ms = val().parse().unwrap_or_else(|_| usage()),
            "--no-pace" => pace = false,
            _ => usage(),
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
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    println!(
        "adapter: {} ({:?}, {:?}), driver {} {}; {cpus} logical CPUs",
        info.name, info.backend, info.device_type, info.driver, info.driver_info
    );
    let img = [LARGE[0] as f64, LARGE[1] as f64];
    let fit = View::fit_zoom(img, size);
    println!(
        "image {}x{}, canvas {}x{}, {} frames per run on the hadal --bench path, {runs} cold runs, mips {}, frame budget {frame_ms:.2} ms, {}",
        LARGE[0],
        LARGE[1],
        size[0],
        size[1],
        bench::FRAMES,
        match mips {
            Mips::Renderer => "built by the renderer only",
            Mips::Background => "built by the renderer and by another thread from frame 0",
            Mips::Prebuilt => "prebuilt",
        },
        if pace { "frames paced to the budget" } else { "frames back to back" },
    );

    let wait = || device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
    let mut all: Vec<Frame> = vec![];
    for run in 1..=runs {
        let t = Instant::now();
        let pyr = Arc::new(large());
        let level0_ms = t.elapsed().as_secs_f64() * 1e3;
        let builder = match mips {
            Mips::Renderer => {
                println!("\nrun {run}: level 0 {level0_ms:.0} ms");
                None
            }
            Mips::Prebuilt => {
                let t = Instant::now();
                pyr.build_all_levels();
                println!("\nrun {run}: level 0 {level0_ms:.0} ms, mips {:.0} ms (before frame 0)", t.elapsed().as_secs_f64() * 1e3);
                None
            }
            Mips::Background => {
                println!("\nrun {run}: level 0 {level0_ms:.0} ms");
                let p = pyr.clone();
                Some(std::thread::spawn(move || {
                    let t = Instant::now();
                    p.build_all_levels();
                    t.elapsed().as_secs_f64() * 1e3
                }))
            }
        };
        // First use of the pipelines and the atlas costs a one-off 100 ms or more on some
        // drivers; a host pays it when the window opens, so keep it out of frame 0.
        let mut r = CanvasRenderer::new(&device, FORMAT);
        let t = Instant::now();
        let tiny = gpu_canvas::Pyramid::from_rgba8(1, 1, &[0, 0, 0, 255]);
        r.prepare(
            &device,
            &queue,
            &CanvasFrame {
                canvas: CANVAS,
                pyramid: &tiny,
                image: u64::MAX,
                view: View { center: [0.5, 0.5], zoom: 1.0, size },
                surround: [0.0; 4],
            },
        );
        wait();
        println!("  renderer first use (pipelines, atlas), not counted: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
        if budget.is_some() || upload_ms.is_some() {
            let d = gpu_canvas::UploadBudget::DEFAULT;
            r.uploads = gpu_canvas::UploadBudget::new(budget.unwrap_or(d.max_tiles), upload_ms.unwrap_or(d.target_ms));
        }
        if run == 1 {
            println!("  uploads: at most {} tiles a frame, aiming for {:.2} ms of upload CPU", r.uploads.max_tiles, r.uploads.target_ms);
        }
        let started = Instant::now();
        let mut frames = vec![];
        for i in 0..bench::FRAMES {
            if pace {
                let due = started + std::time::Duration::from_secs_f64(i as f64 * frame_ms / 1000.0);
                if let Some(d) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(d);
                }
            }
            let (center, zoom) = bench::path(i, img, fit);
            let view = View { center, zoom, size };
            let t = Instant::now();
            let at_ms = (t - started).as_secs_f64() * 1e3;
            r.prepare(
                &device,
                &queue,
                &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: run as u64, view, surround: [0.02, 0.02, 0.02, 1.0] },
            );
            let prepare_ms = t.elapsed().as_secs_f64() * 1e3;
            wait();
            frames.push(Frame { at_ms, prepare_ms, total_ms: t.elapsed().as_secs_f64() * 1e3, info: r.last });
        }
        let wall = started.elapsed().as_secs_f64();
        if let Some(b) = builder {
            let ms = b.join().expect("mip thread");
            println!("  mips built in the background in {ms:.0} ms");
        }
        report(&frames, frame_ms, &pyr, fit, size);
        println!("  {} frames in {wall:.2} s", frames.len());
        all.extend(frames);
    }
    if runs > 1 {
        println!("\nall runs");
        let pyr = large();
        report(&all, frame_ms, &pyr, fit, size);
    }
}

fn report(frames: &[Frame], budget: f64, pyr: &gpu_canvas::Pyramid, fit: f64, size: [f64; 2]) {
    let p = |label: &str, v: Vec<f64>| println!("  {label}: {}", stats(v).map(|s| s.to_string()).unwrap_or_else(|| "no samples".into()));
    p("prepare, calling thread", frames.iter().map(|f| f.prepare_ms).collect());
    p("prepare + GPU wait", frames.iter().map(|f| f.total_ms).collect());
    p("upload CPU per uploading frame", frames.iter().filter(|f| f.info.uploads > 0).map(|f| f.info.upload_cpu_ms).collect());
    // Upload frames where earlier slow uploads had lowered the tile count below the cap.
    let full = frames.iter().map(|f| f.info.upload_budget).max().unwrap_or(0);
    let held = frames.iter().filter(|f| f.info.uploads > 0 && f.info.upload_budget < full).count();
    println!(
        "  upload budget: {full} tiles; lowered by the time limit on {held} uploading frames, lowest {}",
        frames.iter().map(|f| f.info.upload_budget).min().unwrap_or(0)
    );
    let over = |lim: f64| frames.iter().filter(|f| f.total_ms > lim).count();
    println!(
        "  frames over budget: {} over {budget:.2} ms, {} over half ({:.2} ms), {} over 2x ({:.2} ms)",
        over(budget),
        over(budget / 2.0),
        budget / 2.0,
        over(budget * 2.0),
        budget * 2.0
    );
    let slow: Vec<String> = frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.total_ms > budget / 2.0)
        .take(20)
        .map(|(i, f)| {
            let n = i % bench::FRAMES as usize;
            let (_, z) = bench::path(n as u32, [pyr.width as f64, pyr.height as f64], fit);
            format!("{n}:{:.1}ms/prep {:.1}/{}up/L{}", f.total_ms, f.prepare_ms, f.info.uploads, TileCache::level_for(pyr, z))
        })
        .collect();
    if !slow.is_empty() {
        println!("  frames over half budget (frame:total/prepare/uploads/level, first 20): {}", slow.join(" "));
    }
    // A fresh image draws nothing until its root's mips exist, rather than stall a frame on them.
    let first = frames.iter().position(|f| f.info.quads > 0);
    let unbuilt = frames.iter().filter(|f| f.info.unbuilt > 0).count();
    println!(
        "  first frame with pixels: {}; frames with tiles waiting on mips: {unbuilt}",
        first.map(|i| format!("frame {i}, {:.0} ms after frame 0", frames[i].at_ms)).unwrap_or_else(|| "none".into())
    );
    // Detail lag: frames drawn partly from coarser tiles because uploads were deferred.
    // The longest stretch is timed from its first lagging frame to the next frame that drew
    // everything at full detail, on the frames' own clock (so it means something only when paced).
    let lagging = frames.iter().filter(|f| f.info.deferred > 0).count();
    let (mut longest, mut longest_ms, mut start) = (0, 0.0f64, None::<usize>);
    for (i, f) in frames.iter().enumerate() {
        match (f.info.deferred > 0, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                if i - s > longest {
                    longest = i - s;
                    longest_ms = (f.at_ms - frames[s].at_ms).max(0.0);
                }
                start = None;
            }
            _ => {}
        }
    }
    println!(
        "  detail lag: {lagging} frames drew coarser fallbacks (longest stretch {longest} frames, {longest_ms:.0} ms); uploads {} tiles, at most {} in a frame; quads at most {} (canvas {}x{})",
        frames.iter().map(|f| f.info.uploads).sum::<usize>(),
        frames.iter().map(|f| f.info.uploads).max().unwrap_or(0),
        frames.iter().map(|f| f.info.quads).max().unwrap_or(0),
        size[0],
        size[1]
    );
}
