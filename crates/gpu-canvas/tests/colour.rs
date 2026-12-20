// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The colour gate: the canvas filters and blends in linear light whatever format it writes to.
//!
//! Renders the colour chart offscreen into a non-sRGB and an sRGB target, reads the pixels back
//! and checks them against values computed on the CPU in linear light. Gamma-space filtering
//! fails these checks by a wide margin (128 where 188 is expected).
//!
//! With no GPU adapter the test prints SKIPPED and passes, unless `HADAL_REQUIRE_GPU=1`.

use gpu_canvas::patterns::{chart, chart_pixel, colour_chart};
use gpu_canvas::render::{CanvasRenderer, Checker};
use gpu_canvas::{View, linear_to_srgb, srgb_to_linear};

const SURROUND: u8 = 0x2C;
const FORMATS: [wgpu::TextureFormat; 2] = [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb];

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
}

fn gpu() -> Option<Gpu> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) {
        Ok(a) => a,
        Err(e) => {
            assert!(std::env::var("HADAL_REQUIRE_GPU").as_deref() != Ok("1"), "no GPU adapter: {e}");
            eprintln!("SKIPPED: no GPU adapter ({e}); the colour gate is unverified on this machine");
            return None;
        }
    };
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    Some(Gpu { device, queue, name: format!("{} ({:?})", info.name, info.backend) })
}

/// Renders `view` (physical pixels) into a fresh target of `format` and returns RGBA8 rows.
fn render(gpu: &Gpu, format: wgpu::TextureFormat, view: View) -> Vec<[u8; 4]> {
    render_with(gpu, format, view, false, None)
}

/// `sharp`: the renderer's nearest sampling at 100% and above. The gate checks GPU bilinear
/// filtering in linear light, so it renders with `sharp` off except where it checks that switch.
/// `checker`: the checkerboard under the image, off for the gate's surround checks.
fn render_with(gpu: &Gpu, format: wgpu::TextureFormat, view: View, sharp: bool, checker: Option<Checker>) -> Vec<[u8; 4]> {
    let pyr = colour_chart();
    // The renderer builds missing mips off the calling thread and draws without them meanwhile;
    // the gate checks pixels, not timing, so build them first.
    pyr.build_all_levels();
    let mut r = CanvasRenderer::new(&gpu.device, format);
    r.sharp = sharp;
    r.checker = checker;
    let s = srgb_to_linear(SURROUND as f32 / 255.0) as f64;
    // Repeat until every wanted tile is resident, as frames would.
    for _ in 0..16 {
        r.prepare(&gpu.device, &gpu.queue, &pyr, 1, &view, [s, s, s, 1.0]);
        if r.last.deferred == 0 && r.last.uploads == 0 && r.last.unbuilt == 0 {
            break;
        }
    }
    assert_eq!((r.last.deferred, r.last.unbuilt), (0, 0));
    let (w, h) = (view.size[0] as u32, view.size[1] as u32);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test target"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let row = (w * 4).div_ceil(256) * 256;
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (row * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    r.set_origin(&gpu.queue, [0.0, 0.0]);
    let tv = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &tv,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::RED), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        r.draw(&mut pass);
    }
    enc.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    gpu.queue.submit([enc.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
    let data = readback.slice(..).get_mapped_range();
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let i = (y * row + x * 4) as usize;
            out.push([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        }
    }
    out
}

/// What a correct renderer shows at image point `p` from level 0: bilinear between texel
/// centres on premultiplied linear values, edge texels clamped, then composited over the
/// surround in linear light.
fn reference(p: [f64; 2]) -> [u8; 3] {
    let [w, h] = chart::SIZE;
    let (fx, fy) = (p[0] - 0.5, p[1] - 0.5);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let at = |x: f64, y: f64| chart_pixel((x as i64).clamp(0, w as i64 - 1) as u32, (y as i64).clamp(0, h as i64 - 1) as u32);
    let taps = [
        (x0, y0, (1.0 - tx) * (1.0 - ty)),
        (x0 + 1.0, y0, tx * (1.0 - ty)),
        (x0, y0 + 1.0, (1.0 - tx) * ty),
        (x0 + 1.0, y0 + 1.0, tx * ty),
    ];
    let alpha: f64 = taps.iter().map(|&(x, y, wt)| at(x, y)[3] as f64 / 255.0 * wt).sum();
    let s = srgb_to_linear(SURROUND as f32 / 255.0) as f64;
    let mut out = [0u8; 3];
    for (c, o) in out.iter_mut().enumerate() {
        let premul: f64 = taps
            .iter()
            .map(|&(x, y, wt)| {
                let px = at(x, y);
                srgb_to_linear(px[c] as f32 / 255.0) as f64 * (px[3] as f64 / 255.0) * wt
            })
            .sum();
        *o = (linear_to_srgb((premul + (1.0 - alpha) * s) as f32) * 255.0).round() as u8;
    }
    out
}

/// sRGB byte of `alpha` white over the surround, mixed in linear light.
fn white_over_surround(alpha: f64) -> u8 {
    let s = srgb_to_linear(SURROUND as f32 / 255.0) as f64;
    (linear_to_srgb((alpha + (1.0 - alpha) * s) as f32) * 255.0).round() as u8
}

fn close(a: [u8; 4], b: [u8; 3], tol: i32) -> bool {
    (0..3).all(|c| (a[c] as i32 - b[c] as i32).abs() <= tol)
}

#[test]
fn colour_gate() {
    let Some(gpu) = gpu() else { return };
    eprintln!("adapter: {}", gpu.name);
    for format in FORMATS {
        // 1. Minified checker. At 50% the planner uses mip level 1, built on the CPU in linear.
        let v = View { center: [128.0, 128.0], zoom: 0.5, size: [128.0, 128.0] };
        let px = render(&gpu, format, v);
        let c = px[64 * 128 + 64];
        assert!(close(c, [188, 188, 188], 1), "{format:?}: checker at 50% reads {c:?}; 188 is linear, 128 would be gamma");

        // 2. GPU filtering: black/white edge at x = 384, sampled exactly between the two texels.
        //    Screen pixel 127 has its centre at 127.5, which maps to image x 384.0.
        let v = View { center: [384.5, 128.0], zoom: 1.0, size: [256.0, 256.0] };
        let px = render(&gpu, format, v);
        let c = px[128 * 256 + 127];
        assert!(close(c, [188, 188, 188], 1), "{format:?}: half-pixel edge reads {c:?}; 188 is linear, 128 would be gamma");

        // 2b. Sharp pixels: the same sample with nearest sampling on is one texel, not a blend.
        let v = View { center: [384.5, 128.0], zoom: 1.0, size: [256.0, 256.0] };
        let c = render_with(&gpu, format, v, true, None)[128 * 256 + 127];
        assert!(close(c, [0; 3], 0) || close(c, [255; 3], 0), "{format:?}: sharp half-pixel edge reads {c:?}, want 0 or 255");

        // 3. Blending. White at alpha 128 over the surround, and a half-pixel sample of an
        //    opaque to transparent edge, both mixed in linear light with no dark fringe.
        // Screen pixel 383 has its centre on image x 896.0 (the edge); pixel 127 on x 640.0.
        let v = View { center: [768.5, 128.0], zoom: 1.0, size: [512.0, 256.0] };
        let px = render(&gpu, format, v);
        let want = white_over_surround(0.5);
        let edge = px[128 * 512 + 383];
        assert!(
            close(edge, [want; 3], 1),
            "{format:?}: transparent edge reads {edge:?}, want {want} (straight-alpha filtering gives about 140)"
        );
        let flat = px[128 * 512 + 127];
        let want = white_over_surround(128.0 / 255.0);
        assert!(close(flat, [want; 3], 1), "{format:?}: alpha 128 white reads {flat:?}, want {want} (a gamma blend gives about 150)");

        // 4. Every pixel at 1x with a sub-pixel offset and at 3x across tile seams (ramp and
        //    patches) against the CPU reference.
        for v in [
            View { center: [512.3, 384.7], zoom: 1.0, size: [1024.0, 768.0] },
            View { center: [256.0, 520.0], zoom: 3.0, size: [600.0, 300.0] },
            View { center: [512.0, 640.0], zoom: 2.5, size: [500.0, 200.0] },
        ] {
            let px = render(&gpu, format, v);
            let (w, h) = (v.size[0] as usize, v.size[1] as usize);
            let mut worst = (0i32, [0usize; 2], [0u8; 4], [0u8; 3]);
            for y in 0..h {
                for x in 0..w {
                    let p = v.screen_to_image([x as f64 + 0.5, y as f64 + 0.5]);
                    // Skip the outermost half pixel of the image, where clamping differs.
                    if p[0] < 0.5 || p[1] < 0.5 || p[0] > chart::SIZE[0] as f64 - 0.5 || p[1] > chart::SIZE[1] as f64 - 0.5 {
                        continue;
                    }
                    let want = reference(p);
                    let got = px[y * w + x];
                    let d = (0..3).map(|c| (got[c] as i32 - want[c] as i32).abs()).max().unwrap();
                    if d > worst.0 {
                        worst = (d, [x, y], got, want);
                    }
                }
            }
            eprintln!("{format:?} zoom {}: worst difference {} at {:?}", v.zoom, worst.0, worst.1);
            assert!(worst.0 <= 2, "{format:?} zoom {}: pixel {:?} reads {:?}, reference {:?}", v.zoom, worst.1, worst.2, worst.3);
        }

        // 5. Surround and flat patches exact.
        let v = View::fit([chart::SIZE[0] as f64, chart::SIZE[1] as f64], [800.0, 700.0]);
        let px = render(&gpu, format, v);
        assert!(close(px[2 * 800 + 2], [SURROUND; 3], 0), "{format:?}: surround reads {:?}", px[2 * 800 + 2]);
        for (i, want) in chart::PATCH_COLOURS.iter().enumerate() {
            let s = v.image_to_screen([i as f64 * 128.0 + 64.0, 384.0]);
            let got = px[s[1] as usize * 800 + s[0] as usize];
            assert!(close(got, *want, 1), "{format:?}: patch {i} reads {got:?}, want {want:?}");
        }
        eprintln!("{format:?}: ok");
    }
}

/// With a checkerboard set, transparent pixels show the checks (anchored at the image's corner,
/// `size` screen pixels a square), translucent ones blend over them in linear light, and the
/// surround outside the image is unchanged.
#[test]
fn checker_behind_transparent_pixels() {
    use chart::*;
    let Some(gpu) = gpu() else { return };
    let (light, dark) = (0x4Au8, 0x3Au8);
    let lin = |v: u8| srgb_to_linear(v as f32 / 255.0);
    let checker = Checker { light: [lin(light); 3], dark: [lin(dark); 3], size: 8.0 };
    // Image x 700..1100 and y -100..300 on screen: the alpha regions, the right and top edges.
    // At 100% with whole-pixel offsets each screen pixel is one texel, so no filtering blends.
    let v = View { center: [900.0, 100.0], zoom: 1.0, size: [400.0, 400.0] };
    let corner = v.image_to_screen([0.0, 0.0]);
    let under = |sx: usize, sy: usize| {
        let cx = ((sx as f64 + 0.5 - corner[0]) / 8.0).floor() as i64;
        let cy = ((sy as f64 + 0.5 - corner[1]) / 8.0).floor() as i64;
        if (cx + cy).rem_euclid(2) == 0 { light } else { dark }
    };
    for format in FORMATS {
        let px = render_with(&gpu, format, v, false, Some(checker));
        let (mut transparent, mut translucent, mut outside) = (0, 0, 0);
        for sy in 0..400 {
            for sx in 0..400 {
                let p = v.screen_to_image([sx as f64 + 0.5, sy as f64 + 0.5]);
                let (x, y) = (p[0], p[1]);
                let got = px[sy * 400 + sx];
                let inside = |r: [u32; 4]| x > r[0] as f64 + 1.0 && x < r[2] as f64 - 1.0 && y > r[1] as f64 + 1.0 && y < r[3] as f64 - 1.0;
                if x > SIZE[0] as f64 || y < 0.0 {
                    assert!(close(got, [SURROUND; 3], 0), "{format:?}: surround at {sx},{sy} reads {got:?}");
                    outside += 1;
                } else if inside(ALPHA_EDGE) && x > ALPHA_EDGE_X as f64 + 1.0 {
                    let want = under(sx, sy);
                    assert!(close(got, [want; 3], 0), "{format:?}: transparent pixel at {sx},{sy} reads {got:?}, want {want}");
                    transparent += 1;
                } else if inside(ALPHA_FLAT) {
                    let a = 128.0 / 255.0;
                    let want = (linear_to_srgb((a + (1.0 - a) * lin(under(sx, sy)) as f64) as f32) * 255.0).round() as u8;
                    assert!(close(got, [want; 3], 1), "{format:?}: alpha 128 white at {sx},{sy} reads {got:?}, want {want}");
                    translucent += 1;
                }
            }
        }
        assert!(transparent > 10_000 && translucent > 10_000 && outside > 10_000, "{transparent} {translucent} {outside}");
        eprintln!("{format:?}: checker ok");
    }
}
