// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dirty-tile invalidation on a real GPU: an edit shows only after `invalidate`, and an edit in a
//! tile's first column also refreshes the neighbour's gutter, so bilinear filtering across the
//! seam sees the new pixels from both sides. Missing mips (a fresh image, an edit zoomed out)
//! build off the calling thread while frames keep drawing.
//!
//! With no GPU adapter the test prints SKIPPED and passes, unless `HADAL_REQUIRE_GPU=1`.

use gpu_canvas::render::CanvasRenderer;
use gpu_canvas::{Pyramid, View};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) {
        Ok(a) => Some(pollster::block_on(a.request_device(&wgpu::DeviceDescriptor::default())).expect("device")),
        Err(e) => {
            assert!(std::env::var("HADAL_REQUIRE_GPU").as_deref() != Ok("1"), "no GPU adapter: {e}");
            eprintln!("SKIPPED: no GPU adapter ({e}); dirty-tile upload is unverified on this machine");
            None
        }
    }
}

/// Prepares frames until the cache is clean, then reads back one row of red values.
fn row(device: &wgpu::Device, queue: &wgpu::Queue, r: &mut CanvasRenderer, pyr: &Pyramid, view: &View, y: u32) -> Vec<u8> {
    // Background builds (missing mips, edited mips) finish on their own time: keep preparing
    // frames, a few seconds at most.
    let start = std::time::Instant::now();
    loop {
        r.prepare(device, queue, pyr, 1, view, [0.0, 0.0, 0.0, 1.0]);
        if r.last.uploads == 0 && r.last.deferred == 0 && r.last.stale == 0 && r.last.unbuilt == 0 {
            break;
        }
        assert!(start.elapsed().as_secs() < 10, "never settled: {:?}", r.last);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    read_row(device, queue, r, view, y)
}

/// Draws the last prepared frame and reads back one row of red values, without preparing.
fn read_row(device: &wgpu::Device, queue: &wgpu::Queue, r: &mut CanvasRenderer, view: &View, y: u32) -> Vec<u8> {
    let (w, h) = (view.size[0] as u32, view.size[1] as u32);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test target"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let stride = (w * 4).div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (stride * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    r.set_origin(queue, [0.0, 0.0]);
    let tv = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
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
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit([enc.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
    let data = readback.slice(..).get_mapped_range();
    (0..w).map(|x| data[(y * stride + x * 4) as usize]).collect()
}

#[test]
fn edit_shows_after_invalidate_on_both_sides_of_a_seam() {
    let Some((device, queue)) = gpu() else { return };
    let (w, h) = (512u32, 256u32); // two tiles side by side
    let mut pyr = Pyramid::from_rgba8(w, h, &[128u8, 128, 128, 255].repeat((w * h) as usize));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    r.sharp = false; // bilinear at every zoom, so the gutter is sampled
    // 4x zoom on the seam at x = 256: screen x 0..64 is image x 248..264.
    let view = View { center: [256.0, 128.0], zoom: 4.0, size: [64.0, 64.0] };
    let before = row(&device, &queue, &mut r, &pyr, &view, 32);
    assert!(before.iter().all(|&v| v == 128), "flat grey to start: {before:?}");

    // Paint image column 256 white: tile 1's first column and tile 0's right gutter.
    pyr.write_rgba8(256, 0, 1, h, &[255u8; 4].repeat(h as usize));
    let unseen = row(&device, &queue, &mut r, &pyr, &view, 32);
    assert_eq!(unseen, before, "without invalidate the resident tiles keep their old pixels");

    assert_eq!(r.invalidate(&pyr, [256, 0, 257, h]), 3, "tiles 0 and 1 and the level-1 root");
    let after = row(&device, &queue, &mut r, &pyr, &view, 32);
    // Screen x 31 is image x 255.875, the last half-texel of tile 0: bilinear takes 0.375 of the
    // gutter texel (image x 256). If tile 0's gutter were stale this would stay 128.
    assert!(after[31] > 150, "tile 0 sees the edit through its gutter: {after:?}");
    // Screen x 33 (image x 256.375) is inside tile 1, mostly the white column.
    assert!(after[33] > 200, "tile 1 shows the edit: {after:?}");
    // Two texels away on either side the image is untouched.
    assert_eq!((after[20], after[44]), (128, 128), "{after:?}");
}

/// Zoomed out, an edit's mips rebuild off the calling thread. Until they are ready the slots keep
/// drawing the old pixels (not garbage, not a hole), and a second edit during the rebuild wins
/// over the first: the rebuild's stale result is dropped, not uploaded.
#[test]
fn zoomed_out_edit_rebuilds_in_the_background() {
    let Some((device, queue)) = gpu() else { return };
    let (w, h) = (4096u32, 4096u32); // levels 0..=4; at 1/8 zoom level 3 draws, 2x2 tiles
    let mut pyr = Pyramid::from_rgba8(w, h, &[128u8, 128, 128, 255].repeat((w * h) as usize));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let view = View { center: [2048.0, 2048.0], zoom: 0.125, size: [512.0, 512.0] };
    let grey = row(&device, &queue, &mut r, &pyr, &view, 256);
    assert!(grey.iter().all(|&v| v == 128), "{grey:?}");

    let block = |v: u8| [v, v, v, 255].repeat(2048 * 2048);
    pyr.write_rgba8(1024, 1024, 2048, 2048, &block(255));
    r.invalidate(&pyr, [1024, 1024, 3072, 3072]);
    r.prepare(&device, &queue, &pyr, 1, &view, [0.0, 0.0, 0.0, 1.0]);
    assert!(r.last.rebuilding > 0, "mips rebuild in the background: {:?}", r.last);
    assert_eq!(r.last.stale, r.last.rebuilding, "{:?}", r.last);
    let meanwhile = read_row(&device, &queue, &mut r, &view, 256);
    assert_eq!(meanwhile, grey, "old pixels while the rebuild runs");

    // A second edit before the first rebuild lands.
    pyr.write_rgba8(1024, 1024, 2048, 2048, &block(0));
    r.invalidate(&pyr, [1024, 1024, 3072, 3072]);
    // Give the first rebuild time to finish; the next frame then receives its result. It was
    // built before the second edit, so it must not reach the screen even for one frame. (If the
    // rebuild were slower than this, the check passes without testing anything; it cannot fail
    // spuriously.)
    std::thread::sleep(std::time::Duration::from_secs(2));
    r.prepare(&device, &queue, &pyr, 1, &view, [0.0, 0.0, 0.0, 1.0]);
    let dropped = read_row(&device, &queue, &mut r, &view, 256);
    assert!(!dropped.contains(&255), "the first edit's rebuild is dropped, not shown: {dropped:?}");
    let after = row(&device, &queue, &mut r, &pyr, &view, 256);
    // Screen x 128..384 is image x 1024..3072. Away from the block's edges it is the second edit.
    assert!(after[140..372].iter().all(|&v| v == 0), "second edit shows, first is dropped: {after:?}");
    assert!(after[..120].iter().all(|&v| v == 128), "outside the block unchanged: {after:?}");
}

/// A fresh image has no mips. Zoomed out, the first frame neither builds them on the calling
/// thread nor waits for them: it draws the surround and hands the build to the background. The
/// image shows once the mips land.
#[test]
fn fresh_image_draws_without_waiting_for_mips() {
    let Some((device, queue)) = gpu() else { return };
    let (w, h) = (4096u32, 4096u32);
    let pyr = Pyramid::from_rgba8(w, h, &[200u8, 200, 200, 255].repeat((w * h) as usize));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let view = View { center: [2048.0, 2048.0], zoom: 0.125, size: [512.0, 512.0] };
    r.prepare(&device, &queue, &pyr, 1, &view, [0.0, 0.0, 0.0, 1.0]);
    assert!(r.last.unbuilt > 0, "visible tiles and the root wait on mips: {:?}", r.last);
    assert_eq!((r.last.uploads, r.last.quads), (0, 0), "no mip built here, nothing to draw yet: {:?}", r.last);
    let first = read_row(&device, &queue, &mut r, &view, 256);
    assert!(first.iter().all(|&v| v == 0), "surround only: {first:?}");
    let settled = row(&device, &queue, &mut r, &pyr, &view, 256);
    assert!(settled.iter().all(|&v| v == 200), "{settled:?}");
}
