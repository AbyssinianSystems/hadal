// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dirty-tile invalidation on a real GPU: an edit shows only after `invalidate`, and an edit in a
//! tile's first column also refreshes the neighbour's gutter, so bilinear filtering across the
//! seam sees the new pixels from both sides. Missing mips (a fresh image, an edit zoomed out)
//! build off the calling thread while frames keep drawing.
//!
//! With no GPU adapter the test records SKIPPED and passes, unless `HADAL_REQUIRE_GPU=1`
//! (`common/mod.rs`).

use gpu_canvas::render::{CanvasFrame, CanvasId, CanvasRenderer};
use gpu_canvas::{Pyramid, TileKey, View};

/// The one canvas on screen.
const CANVAS: CanvasId = CanvasId(0);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

mod common;

/// The test GPU's device and queue, or `None` when the test skips.
fn gpu(test: &str) -> Option<(wgpu::Device, wgpu::Queue)> {
    common::gpu(test).map(|g| (g.device, g.queue))
}

/// Prepares frames until the cache is clean, then reads back one row of red values.
fn row(device: &wgpu::Device, queue: &wgpu::Queue, r: &mut CanvasRenderer, pyr: &Pyramid, view: &View, y: u32) -> Vec<u8> {
    // Background builds (missing mips, edited mips) finish on their own time: keep preparing
    // frames, a few seconds at most.
    let start = std::time::Instant::now();
    loop {
        r.prepare(device, queue, &CanvasFrame { canvas: CANVAS, pyramid: pyr, image: 1, view: *view, surround: [0.0, 0.0, 0.0, 1.0] });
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
    r.set_origin(queue, CANVAS, [0.0, 0.0]);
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
        r.draw(CANVAS, &mut pass);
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
    let Some((device, queue)) = gpu("edit_shows_after_invalidate_on_both_sides_of_a_seam") else { return };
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

    assert_eq!(r.invalidate(1, &pyr, [256, 0, 257, h]), 3, "tiles 0 and 1 and the level-1 root");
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
    let Some((device, queue)) = gpu("zoomed_out_edit_rebuilds_in_the_background") else { return };
    let (w, h) = (4096u32, 4096u32); // levels 0..=4; at 1/8 zoom level 3 draws, 2x2 tiles
    let mut pyr = Pyramid::from_rgba8(w, h, &[128u8, 128, 128, 255].repeat((w * h) as usize));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let view = View { center: [2048.0, 2048.0], zoom: 0.125, size: [512.0, 512.0] };
    let grey = row(&device, &queue, &mut r, &pyr, &view, 256);
    assert!(grey.iter().all(|&v| v == 128), "{grey:?}");

    let block = |v: u8| [v, v, v, 255].repeat(2048 * 2048);
    pyr.write_rgba8(1024, 1024, 2048, 2048, &block(255));
    r.invalidate(1, &pyr, [1024, 1024, 3072, 3072]);
    r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view, surround: [0.0, 0.0, 0.0, 1.0] });
    assert!(r.last.rebuilding > 0, "mips rebuild in the background: {:?}", r.last);
    assert_eq!(r.last.stale, r.last.rebuilding, "{:?}", r.last);
    let meanwhile = read_row(&device, &queue, &mut r, &view, 256);
    assert_eq!(meanwhile, grey, "old pixels while the rebuild runs");

    // A second edit before the first rebuild lands.
    pyr.write_rgba8(1024, 1024, 2048, 2048, &block(0));
    r.invalidate(1, &pyr, [1024, 1024, 3072, 3072]);
    // Wait for the first rebuild to finish; the next frame then receives its result. It was
    // built before the second edit, so it must not reach the screen even for one frame.
    assert!(r.wait_for_rebuild(std::time::Duration::from_secs(60)), "the first rebuild never finished");
    r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view, surround: [0.0, 0.0, 0.0, 1.0] });
    let dropped = read_row(&device, &queue, &mut r, &view, 256);
    assert!(!dropped.contains(&255), "the first edit's rebuild is dropped, not shown: {dropped:?}");
    let after = row(&device, &queue, &mut r, &pyr, &view, 256);
    // Screen x 128..384 is image x 1024..3072. Away from the block's edges it is the second edit.
    assert!(after[140..372].iter().all(|&v| v == 0), "second edit shows, first is dropped: {after:?}");
    assert!(after[..120].iter().all(|&v| v == 128), "outside the block unchanged: {after:?}");
}

/// A background rebuild that panics does not take the renderer down or leave its tiles stuck
/// (issue #51): the failure is counted, the tiles stay stale with their old pixels, and a later
/// frame rebuilds them on the same worker.
#[test]
fn a_failed_rebuild_is_counted_and_retried() {
    let Some((device, queue)) = gpu("a_failed_rebuild_is_counted_and_retried") else { return };
    let (w, h) = (4096u32, 4096u32);
    let mut pyr = Pyramid::from_rgba8(w, h, &[128u8, 128, 128, 255].repeat((w * h) as usize));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let view = View { center: [2048.0, 2048.0], zoom: 0.125, size: [512.0, 512.0] };
    let grey = row(&device, &queue, &mut r, &pyr, &view, 256);

    pyr.write_rgba8(1024, 1024, 2048, 2048, &[255u8, 255, 255, 255].repeat(2048 * 2048));
    r.invalidate(1, &pyr, [1024, 1024, 3072, 3072]);
    // No wait before the retry, so the test needs no sleep.
    r.fail_next_rebuild(std::time::Duration::ZERO);
    r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view, surround: [0.0, 0.0, 0.0, 1.0] });
    assert!(r.last.rebuilding > 0, "{:?}", r.last);
    assert!(r.wait_for_rebuild(std::time::Duration::from_secs(60)), "the failed rebuild never reported");

    // The frame that learns of the failure counts it and sends the same tiles again.
    r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view, surround: [0.0, 0.0, 0.0, 1.0] });
    assert_eq!(r.last.rebuild_failures, 1, "{:?}", r.last);
    assert!(r.last.stale > 0 && r.last.rebuilding > 0, "still stale, and rebuilding again: {:?}", r.last);
    assert_eq!(read_row(&device, &queue, &mut r, &view, 256), grey, "old pixels after the failure");

    let after = row(&device, &queue, &mut r, &pyr, &view, 256);
    assert!(after[140..372].iter().all(|&v| v == 255), "the retry shows the edit: {after:?}");
    assert_eq!(r.last.rebuild_failures, 1, "{:?}", r.last);
    assert_eq!(r.last.stale, 0, "{:?}", r.last);
}

/// A fresh image has no mips. Zoomed out, the first frame neither builds them on the calling
/// thread nor waits for them: it draws the surround and hands the build to the background. The
/// image shows once the mips land.
#[test]
fn fresh_image_draws_without_waiting_for_mips() {
    let Some((device, queue)) = gpu("fresh_image_draws_without_waiting_for_mips") else { return };
    let (w, h) = (4096u32, 4096u32);
    let pyr = Pyramid::from_rgba8(w, h, &[200u8, 200, 200, 255].repeat((w * h) as usize));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let view = View { center: [2048.0, 2048.0], zoom: 0.125, size: [512.0, 512.0] };
    r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view, surround: [0.0, 0.0, 0.0, 1.0] });
    assert!(r.last.unbuilt > 0, "visible tiles and the root wait on mips: {:?}", r.last);
    assert_eq!((r.last.uploads, r.last.quads), (0, 0), "no mip built here, nothing to draw yet: {:?}", r.last);
    let first = read_row(&device, &queue, &mut r, &view, 256);
    assert!(first.iter().all(|&v| v == 0), "surround only: {first:?}");
    let settled = row(&device, &queue, &mut r, &pyr, &view, 256);
    assert!(settled.iter().all(|&v| v == 200), "{settled:?}");
}

/// Panning onto tiles that were never resident, right after an edit dropped their mips, builds
/// nothing on the calling thread (issue #40). They draw from the nearest resident ancestor until
/// the background build lands, then show the edit.
#[test]
fn new_tiles_after_an_edit_build_in_the_background() {
    let Some((device, queue)) = gpu("new_tiles_after_an_edit_build_in_the_background") else { return };
    let (w, h) = (8192u32, 2048u32); // levels 0..=5; at 1/4 zoom level 2 draws, 8x2 tiles
    let mut pyr = Pyramid::from_rgba8(w, h, &[128u8, 128, 128, 255].repeat((w * h) as usize));
    pyr.build_all_levels();
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let left = View { center: [1024.0, 1024.0], zoom: 0.25, size: [512.0, 512.0] };
    let right = View { center: [7168.0, 1024.0], ..left };
    let grey = row(&device, &queue, &mut r, &pyr, &left, 256);

    // The right-hand view's tiles have never been on screen. Edit under all of them, then pan.
    pyr.write_rgba8(6144, 0, 2048, 2048, &[255u8; 4].repeat(2048 * 2048));
    r.invalidate(1, &pyr, [6144, 0, 8192, 2048]);
    let new: Vec<TileKey> = (0..2).flat_map(|y| (6..8).map(move |x| TileKey { level: 2, x, y })).collect();
    assert!(new.iter().all(|&k| !pyr.gutter_ready(k)), "the edit dropped their mips");
    r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view: right, surround: [0.0, 0.0, 0.0, 1.0] });
    // Only the calling thread writes mips into `pyr`, by building them or by taking a finished
    // background job at the start of a later frame. So a tile ready now was built in this call.
    assert!(new.iter().all(|&k| !pyr.gutter_ready(k)), "no mip built on the calling thread");
    assert_eq!((r.last.uploads, r.last.unbuilt, r.last.deferred), (0, 4, 4), "all four wait: {:?}", r.last);
    assert_eq!(r.last.quads, 4, "and all four draw from an ancestor: {:?}", r.last);
    assert_eq!(read_row(&device, &queue, &mut r, &right, 256), grey, "the ancestor's old pixels, no holes");

    let after = row(&device, &queue, &mut r, &pyr, &right, 256);
    assert!(after.iter().all(|&v| v == 255), "the edit shows once the mips land: {after:?}");
}

/// The renderer lowers the tile count for the frames after uploads ran over its time target, and
/// still loads everything. A zero target makes every upload frame count as too slow, so the test
/// does not depend on the machine's speed.
///
/// Each frame waits for the GPU, as a presented frame does. Twelve 2048 x 2048 frames submitted
/// with no wait between them are more than a software renderer finishes in the 6.3 s wgpu allows
/// when the queue drops, and wgpu panics there (#108).
#[test]
fn slow_uploads_lower_the_next_frames_tile_count() {
    let Some((device, queue)) = gpu("slow_uploads_lower_the_next_frames_tile_count") else { return };
    // 10 x 10 tiles; 64 of them visible at 100%.
    let pyr = Pyramid::from_rgba8(2560, 2560, &vec![128u8; 2560 * 2560 * 4]);
    pyr.build_all_levels();
    let view = View { center: [1024.0, 1024.0], zoom: 1.0, size: [2048.0, 2048.0] };
    let frame = |r: &mut CanvasRenderer| {
        r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view, surround: [0.0, 0.0, 0.0, 1.0] });
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
    };

    let mut r = CanvasRenderer::new(&device, FORMAT);
    r.uploads = gpu_canvas::UploadBudget::new(32, 0.0);
    frame(&mut r);
    assert_eq!((r.last.upload_budget, r.last.uploads), (32, 32), "nothing measured yet: {:?}", r.last);
    frame(&mut r);
    assert_eq!((r.last.upload_budget, r.last.uploads), (4, 4), "held to the floor: {:?}", r.last);
    assert!(r.last.deferred > 0, "the rest wait on coarser tiles: {:?}", r.last);
    let mut frames = 2;
    while r.last.deferred > 0 {
        frame(&mut r);
        frames += 1;
        assert!(frames < 100, "never loaded: {:?}", r.last);
    }
    // 32 + root is 33 slots used on frame 1 (the root sits in the count), then 4 a frame.
    assert_eq!(frames, 1 + 33_usize.div_ceil(4), "64 tiles at 4 a frame after the first");

    // With no time limit the count stays at the cap.
    let mut r = CanvasRenderer::new(&device, FORMAT);
    r.uploads = gpu_canvas::UploadBudget::new(32, f64::INFINITY);
    frame(&mut r);
    frame(&mut r);
    assert_eq!((r.last.upload_budget, r.last.uploads), (32, 32), "{:?}", r.last);
}

/// An engine edit arrives as a new pyramid that shares the untouched tiles, under the same image
/// id: `invalidate_changed` finds the changed tiles from the pyramid itself, once, also when two
/// edits land between frames.
#[test]
fn edits_under_the_same_id_show_after_invalidate_changed() {
    let Some((device, queue)) = gpu("edits_under_the_same_id_show_after_invalidate_changed") else { return };
    let grey = |v: u8| -> std::sync::Arc<[u8]> { [v, v, v, 255].repeat(gpu_canvas::TILE_BYTES / 4).into() };
    let mut host = Pyramid::from_shared_tiles(1024, 256, (0..4).map(|_| grey(128)));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let view = View { center: [512.0, 128.0], zoom: 1.0, size: [1024.0, 64.0] };
    let first = host.snapshot();
    assert_eq!(r.invalidate_changed(1, &first), 0, "nothing resident yet");
    assert!(row(&device, &queue, &mut r, &first, &view, 32).iter().all(|&v| v == 128));
    assert_eq!(r.invalidate_changed(1, &first), 0, "no edit");

    host.replace_tiles([((0, 0), grey(10))]);
    host.replace_tiles([((3, 0), grey(200))]);
    let shown = host.snapshot();
    // Tiles 0 and 3, 1 and 2 for their gutters, and the root mip.
    assert_eq!(r.invalidate_changed(1, &shown), 5);
    assert_eq!(r.invalidate_changed(1, &shown), 0, "marked once");
    let after = row(&device, &queue, &mut r, &shown, &view, 32);
    assert_eq!((after[100], after[300], after[700], after[900]), (10, 128, 128, 200));
}

/// Tiles reach the atlas byte for byte through the staging buffers: whole tiles, tiles cut off by
/// the right and bottom edges, more tiles than one staging buffer holds, and again once those
/// buffers are reused for new pixels.
#[test]
fn staged_uploads_show_the_exact_pixels() {
    let Some((device, queue)) = gpu("staged_uploads_show_the_exact_pixels") else { return };
    let (w, h) = (1101u32, 997u32); // 5x4 tiles at level 0
    let image = |seed: u32| -> Vec<u8> {
        (0..w * h)
            .flat_map(|i| {
                let v = (i ^ seed).wrapping_mul(2_654_435_761) >> 24;
                [v as u8, 0, 0, 255]
            })
            .collect()
    };
    let mut pyr = Pyramid::from_rgba8(w, h, &image(0));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let view = View { center: [w as f64 / 2.0, h as f64 / 2.0], zoom: 1.0, size: [w as f64, h as f64] };
    for seed in 0..4 {
        let want = image(seed);
        pyr.write_rgba8(0, 0, w, h, &want);
        r.invalidate(1, &pyr, [0, 0, w, h]);
        row(&device, &queue, &mut r, &pyr, &view, 0);
        for y in [0, 1, 255, 256, 500, 767, 768, h - 1] {
            let got = read_row(&device, &queue, &mut r, &view, y);
            let want: Vec<u8> = (0..w).map(|x| want[((y * w + x) * 4) as usize]).collect();
            assert!(got == want, "image {seed}, row {y}");
        }
    }
}

/// After the device is lost, `prepare` uploads nothing and does not panic; reacting to the
/// loss is up to the host. The second budget is over what the renderer's own
/// staging buffer holds, so those frames ask the lost device for another one.
#[test]
fn a_lost_device_does_not_panic_in_uploads() {
    let Some((device, queue)) = gpu("a_lost_device_does_not_panic_in_uploads") else { return };
    let (w, h) = (4096u32, 2048u32);
    let pyr = Pyramid::from_rgba8(w, h, &[128u8, 128, 128, 255].repeat((w * h) as usize));
    pyr.build_all_levels();
    let mut r = CanvasRenderer::new(&device, FORMAT);
    let view = |x: f64| View { center: [x, 1024.0], zoom: 1.0, size: [1024.0, 2048.0] };
    r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view: view(512.0), surround: [0.0; 4] });
    device.destroy();
    for (tiles, x) in [(32, 1536.0), (64, 3000.0)] {
        r.uploads = gpu_canvas::UploadBudget::new(tiles, 1e9);
        r.prepare(&device, &queue, &CanvasFrame { canvas: CANVAS, pyramid: &pyr, image: 1, view: view(x), surround: [0.0; 4] });
        assert!(r.last.uploads > tiles / 2, "the frame did try to upload: {:?}", r.last);
    }
}

/// One frame of image 1.
fn prepare(device: &wgpu::Device, queue: &wgpu::Queue, r: &mut CanvasRenderer, pyr: &Pyramid, view: &View) {
    r.prepare(device, queue, &CanvasFrame { canvas: CANVAS, pyramid: pyr, image: 1, view: *view, surround: [0.0, 0.0, 0.0, 1.0] });
}

/// Visible tiles come before the rest of the image: on a fresh one they are complete, and on
/// screen, before the build of the root (which needs every mip) has even begun (issue #50).
#[test]
fn visible_tiles_build_before_the_root() {
    let Some((device, queue)) = gpu("visible_tiles_build_before_the_root") else { return };
    let (w, h) = (4096u32, 4096u32);
    let pyr = Pyramid::from_rgba8(w, h, &[200u8, 200, 200, 255].repeat((w * h) as usize));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    r.uploads = gpu_canvas::UploadBudget::new(32, f64::INFINITY);
    let view = View { center: [512.0, 512.0], zoom: 0.5, size: [256.0, 256.0] };
    prepare(&device, &queue, &mut r, &pyr, &view);
    assert!(r.last.deferred > 0, "{:?}", r.last);
    assert!(r.wait_for_rebuild(std::time::Duration::from_secs(60)));
    prepare(&device, &queue, &mut r, &pyr, &view);
    assert_eq!((r.last.deferred, r.last.unbuilt), (0, 1), "only the root is missing: {:?}", r.last);
    assert!(read_row(&device, &queue, &mut r, &view, 128).iter().all(|&v| v == 200));
    row(&device, &queue, &mut r, &pyr, &view, 128);
    assert!(pyr.gutter_ready(TileKey { level: pyr.coarsest(), x: 0, y: 0 }), "and the root follows");
}

/// A view that moves on while its tiles build does not leave the new ones waiting for a second
/// job: the first is replaced at once.
#[test]
fn tiles_that_come_into_view_replace_the_job_in_flight() {
    let Some((device, queue)) = gpu("tiles_that_come_into_view_replace_the_job_in_flight") else { return };
    let (w, h) = (4096u32, 4096u32);
    let pyr = Pyramid::from_rgba8(w, h, &[200u8, 200, 200, 255].repeat((w * h) as usize));
    let mut r = CanvasRenderer::new(&device, FORMAT);
    r.uploads = gpu_canvas::UploadBudget::new(32, f64::INFINITY);
    let view = |x: f64| View { center: [x, 2048.0], zoom: 0.25, size: [256.0, 1024.0] };
    prepare(&device, &queue, &mut r, &pyr, &view(512.0));
    prepare(&device, &queue, &mut r, &pyr, &view(3584.0));
    assert!(r.last.deferred > 0, "{:?}", r.last);
    assert!(r.wait_for_rebuild(std::time::Duration::from_secs(60)));
    prepare(&device, &queue, &mut r, &pyr, &view(3584.0));
    assert_eq!(r.last.deferred, 0, "one job later the new view is complete: {:?}", r.last);
}

/// With nothing on screen missing, the tiles just outside the view get their mips back after an
/// edit, so a pan finds them ready.
#[test]
fn tiles_around_the_view_build_ahead() {
    let Some((device, queue)) = gpu("tiles_around_the_view_build_ahead") else { return };
    let (w, h) = (4096u32, 4096u32);
    let mut pyr = Pyramid::from_rgba8(w, h, &[200u8, 200, 200, 255].repeat((w * h) as usize));
    pyr.build_all_levels();
    let mut r = CanvasRenderer::new(&device, FORMAT);
    // Exactly tile (3,3) of level 1.
    let view = View { center: [1792.0, 1792.0], zoom: 0.5, size: [256.0, 256.0] };
    row(&device, &queue, &mut r, &pyr, &view, 128);
    let edit = [2700, 1700, 2800, 1800]; // inside tile (5,3), which borders the ring
    pyr.write_rgba8(edit[0], edit[1], 100, 100, &[0u8; 40_000]);
    r.invalidate(1, &pyr, edit);
    let ring = TileKey { level: 1, x: 4, y: 3 };
    assert!(!pyr.gutter_ready(ring));
    prepare(&device, &queue, &mut r, &pyr, &view);
    assert_eq!((r.last.unbuilt, r.last.stale), (0, 0), "nothing visible waits: {:?}", r.last);
    assert!(r.wait_for_rebuild(std::time::Duration::from_secs(60)));
    prepare(&device, &queue, &mut r, &pyr, &view);
    assert!(pyr.gutter_ready(ring));
}
