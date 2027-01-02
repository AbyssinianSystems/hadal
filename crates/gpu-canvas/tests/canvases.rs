// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Several canvases in one screen frame on a real GPU (issue #45): every `prepare` first, then
//! every `draw` in one pass, as iced runs them.
//!
//! With no GPU adapter the tests record SKIPPED and pass, unless `HADAL_REQUIRE_GPU=1`
//! (`common/mod.rs`).

use common::Gpu;
use gpu_canvas::render::{CanvasFrame, CanvasId, CanvasRenderer, FrameInfo, LineStyle, Lines};
use gpu_canvas::{Pyramid, UploadBudget, View};
use std::time::Duration;

mod common;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Side of each canvas in the pixel tests.
const SIDE: u32 = 64;
const LEFT: CanvasId = CanvasId(7);
const RIGHT: CanvasId = CanvasId(8);

/// A renderer with no time limit on uploads, so a busy machine does not spread them over more
/// frames than the tests count.
fn renderer(gpu: &Gpu) -> CanvasRenderer {
    let mut r = CanvasRenderer::new(&gpu.device, FORMAT);
    r.uploads = UploadBudget::new(32, f64::INFINITY);
    r
}

fn grey(size: u32, v: u8) -> Pyramid {
    let p = Pyramid::from_rgba8(size, size, &[v, v, v, 255].repeat((size * size) as usize));
    p.build_all_levels();
    p
}

/// A canvas of `SIDE` pixels on the middle of a square image of `size` pixels.
fn show(canvas: CanvasId, pyramid: &Pyramid, image: u64, zoom: f64) -> CanvasFrame<'_> {
    let c = pyramid.width as f64 / 2.0;
    let view = View { center: [c, c], zoom, size: [SIDE as f64; 2] };
    CanvasFrame { canvas, pyramid, image, view, surround: [0.0, 0.0, 0.0, 1.0] }
}

/// One screen frame: prepares each canvas in order, then draws them side by side in one pass.
/// Returns the red value in the middle of each, and its numbers.
fn frame(gpu: &Gpu, r: &mut CanvasRenderer, canvases: &[CanvasFrame]) -> Vec<(u8, FrameInfo)> {
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut infos = vec![];
    for (i, c) in canvases.iter().enumerate() {
        r.prepare(device, queue, c);
        r.set_origin(queue, c.canvas, [(i as u32 * SIDE) as f32, 0.0]);
        infos.push(r.last);
    }
    let all = draw(gpu, r, canvases);
    let middle = |i: usize| all[(SIDE / 2) as usize][i * SIDE as usize + SIDE as usize / 2][0];
    infos.into_iter().enumerate().map(|(i, info)| (middle(i), info)).collect()
}

/// The pixels of these canvases side by side, by row, after each was prepared.
fn draw(gpu: &Gpu, r: &CanvasRenderer, canvases: &[CanvasFrame]) -> Vec<Vec<[u8; 4]>> {
    let (device, queue) = (&gpu.device, &gpu.queue);
    let size = wgpu::Extent3d { width: SIDE * canvases.len() as u32, height: SIDE, depth_or_array_layers: 1 };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test target"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let stride = (size.width * 4).next_multiple_of(256);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (stride * SIDE) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::RED), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        for (i, c) in canvases.iter().enumerate() {
            pass.set_viewport((i as u32 * SIDE) as f32, 0.0, SIDE as f32, SIDE as f32, 0.0, 1.0);
            r.draw(c.canvas, &mut pass);
        }
    }
    enc.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(SIDE) },
        },
        size,
    );
    queue.submit([enc.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
    let data = readback.slice(..).get_mapped_range();
    data.chunks_exact(stride as usize).map(|row| row.as_chunks().0[..size.width as usize].to_vec()).collect()
}

/// Lines go along the edges of the image's pixels, one pixel wide at any zoom, with dashes in both colours. They
/// stay when nothing but the view changes, and each canvas has its own.
#[test]
fn lines_go_over_the_image_they_belong_to() {
    let Some(gpu) = common::gpu("lines_go_over_the_image_they_belong_to") else { return };
    let (a, mut r) = (grey(64, 100), renderer(&gpu));
    let both = [show(LEFT, &a, 1, 1.0), show(RIGHT, &a, 1, 2.0)];
    frame(&gpu, &mut r, &both);
    let style = LineStyle { light: [1.0; 3], dark: [0.0, 0.0, 0.2158605], width: 1.0, dash: 4.0 };
    let on = |r: &CanvasRenderer| {
        let all = draw(&gpu, r, &both);
        let on: Vec<_> = (0..64).flat_map(|y| (0..128).map(move |x| (x, y))).filter(|&(x, y)| all[y][x] != [100, 100, 100, 255]).collect();
        let light = on.iter().filter(|&&(x, y)| all[y][x] == [255; 4]).count();
        let dark = on.iter().filter(|&&(x, y)| all[y][x] == [0, 0, 128, 255]).count();
        assert!(
            light + dark == on.len() && (on.is_empty() || light.min(dark) * 3 > on.len()),
            "{light} light and {dark} dark of {}",
            on.len()
        );
        on
    };
    assert!(on(&r).is_empty());
    let box_of = |x: f32, y: f32, to: f32| vec![[x, y, to, y], [to, y, to, to], [to, to, x, to], [x, to, x, y]];
    let asked = std::cell::Cell::new(0);
    let set = |r: &mut CanvasRenderer, c: &CanvasFrame, key: Option<u64>, lines: Vec<[f32; 4]>| {
        let segments = || {
            asked.set(asked.get() + 1);
            lines.clone()
        };
        let all = [Lines { key, segments: &segments }, Lines { key: Some(0), segments: &Vec::new }];
        r.set_lines(&gpu.device, &gpu.queue, c.canvas, &c.view, &style, &all);
    };
    set(&mut r, &both[0], Some(1), box_of(20.0, 20.0, 40.0));
    let round = |left: usize, top: usize, to: usize| {
        let edge = move |v: usize, from: usize| v.abs_diff(from) <= 1 || v.abs_diff(to) <= 1;
        move |&(x, y): &(usize, usize)| (left - 1..=to).contains(&x) && (top - 1..=to).contains(&y) && (edge(x, left) || edge(y, top))
    };
    let first = on(&r);
    assert!((80..=84).contains(&first.len()) && first.iter().all(round(20, 20, 40)), "{first:?}");
    // The same key: what it has stays.
    set(&mut r, &both[0], Some(1), vec![]);
    assert_eq!((on(&r), asked.get()), (first.clone(), 1));
    // At 200%, 32 is in the middle of the canvas.
    set(&mut r, &both[1], None, box_of(22.0, 22.0, 42.0));
    let more = on(&r);
    let right: Vec<_> = more.iter().filter(|(x, _)| *x >= 64).map(|(x, y)| (x - 64, *y)).collect();
    assert!((160..=164).contains(&right.len()) && right.iter().all(round(12, 12, 52)), "{right:?}");
    set(&mut r, &both[1], None, vec![]);
    set(&mut r, &both[0], Some(2), vec![[0.0, 0.0, 64.0, 64.0], [64.0, 0.0, 0.0, 64.0]]);
    let cross = on(&r);
    assert!(cross.len() > 110 && cross.iter().all(|&(x, y)| x.abs_diff(y) <= 1 || (x + y).abs_diff(63) <= 1), "{cross:?}");
}

/// Each canvas keeps its own pixels and place, and neither pushes the other's tiles out.
#[test]
fn two_canvases_with_different_images_draw_in_one_frame() {
    let Some(gpu) = common::gpu("two_canvases_with_different_images_draw_in_one_frame") else { return };
    let (a, b) = (grey(1024, 200), grey(1024, 50));
    let mut r = renderer(&gpu);
    let both = [show(LEFT, &a, 1, 1.0), show(RIGHT, &b, 2, 2.0)];
    let first = frame(&gpu, &mut r, &both);
    assert_eq!((first[0].0, first[1].0), (200, 50));
    assert!(first.iter().all(|(_, i)| i.uploads > 0), "{first:?}");
    let second = frame(&gpu, &mut r, &both);
    assert_eq!((second[0].0, second[1].0), (200, 50));
    assert!(second.iter().all(|(_, i)| i.uploads == 0 && i.deferred == 0), "nothing uploads twice: {second:?}");
}

/// Split view of one document: the second canvas draws the tiles the first one uploaded, and an
/// edit reaches both.
#[test]
fn two_canvases_on_one_image_share_its_tiles() {
    let Some(gpu) = common::gpu("two_canvases_on_one_image_share_its_tiles") else { return };
    let mut a = grey(1024, 200);
    let mut r = renderer(&gpu);
    let first = frame(&gpu, &mut r, &[show(LEFT, &a, 1, 1.0), show(RIGHT, &a, 1, 4.0)]);
    assert_eq!((first[0].0, first[1].0), (200, 200));
    assert!(first[0].1.uploads > 0 && first[1].1.uploads == 0, "{first:?}");
    a.write_rgba8(0, 0, 1024, 1024, &[90, 90, 90, 255].repeat(1024 * 1024));
    assert!(r.invalidate_changed(1, &a) > 0);
    let after = frame(&gpu, &mut r, &[show(LEFT, &a, 1, 1.0), show(RIGHT, &a, 1, 4.0)]);
    assert_eq!((after[0].0, after[1].0), (90, 90));
}

/// Edits of two images rebuild their mips in the background at the same time. Each result waits
/// for its own image, whichever canvas prepares first.
#[test]
fn background_rebuilds_of_two_images_both_land() {
    let Some(gpu) = common::gpu("background_rebuilds_of_two_images_both_land") else { return };
    let (mut a, mut b) = (grey(2048, 200), grey(2048, 50));
    let mut r = renderer(&gpu);
    frame(&gpu, &mut r, &[show(LEFT, &a, 1, 0.125), show(RIGHT, &b, 2, 0.125)]);
    for (p, image, v) in [(&mut a, 1, 90u8), (&mut b, 2, 130)] {
        p.write_rgba8(0, 0, 2048, 2048, &[v, v, v, 255].repeat(2048 * 2048));
        assert!(r.invalidate_changed(image, p) > 0);
    }
    let left = show(LEFT, &a, 1, 0.125);
    let right = show(RIGHT, &b, 2, 0.125);
    let during = frame(&gpu, &mut r, &[left, right]);
    assert!(during.iter().all(|(_, i)| i.rebuilding > 0), "both in flight: {during:?}");
    assert!(r.wait_for_rebuild(Duration::from_secs(60)), "the rebuilds never finished");
    let after = frame(&gpu, &mut r, &[right, left]);
    assert_eq!((after[0].0, after[1].0), (130, 90));
    assert!(after.iter().all(|(_, i)| i.stale == 0 && i.rebuild_ms > 0.0), "neither result was lost: {after:?}");
}

/// Two canvases that both want many tiles take half the upload budget each; one that has all its
/// tiles leaves the whole budget to the other.
#[test]
fn waiting_canvases_share_the_upload_budget() {
    let Some(gpu) = common::gpu("waiting_canvases_share_the_upload_budget") else { return };
    let (a, b) = (grey(2048, 200), grey(2048, 50));
    let mut r = renderer(&gpu);
    // The whole image just above 50%, where level 0 still draws: 8x8 tiles in few pixels, as the
    // software GPUs in CI are slow to fill large canvases.
    let large = |c, p, image| {
        let mut s = show(c, p, image, 0.55);
        s.view.size = [1127.0; 2];
        s
    };
    let mut budgets = |shown: &[CanvasFrame]| -> Vec<usize> {
        let budgets = shown
            .iter()
            .map(|c| {
                r.prepare(&gpu.device, &gpu.queue, c);
                r.last.upload_budget
            })
            .collect();
        gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
        budgets
    };
    budgets(&[large(LEFT, &a, 1), large(RIGHT, &b, 2)]);
    assert_eq!(budgets(&[large(LEFT, &a, 1), large(RIGHT, &b, 2)]), [16, 16]);
    // The left one now needs a few tiles only, and has them after one frame.
    budgets(&[show(LEFT, &a, 1, 1.0), large(RIGHT, &b, 2)]);
    assert_eq!(budgets(&[show(LEFT, &a, 1, 1.0), large(RIGHT, &b, 2)])[1], 32);
}

/// An image that left the screen (a document tab in the background) comes back without uploading
/// again, except for what was edited or still rebuilding while it was away.
#[test]
fn a_hidden_image_comes_back_with_its_tiles() {
    let Some(gpu) = common::gpu("a_hidden_image_comes_back_with_its_tiles") else { return };
    let (mut a, b) = (grey(2048, 200), grey(2048, 50));
    let mut r = renderer(&gpu);
    let hide = |r: &mut CanvasRenderer| (0..5).for_each(|_| assert_eq!(frame(&gpu, r, &[show(LEFT, &b, 2, 0.125)])[0].0, 50));
    frame(&gpu, &mut r, &[show(LEFT, &a, 1, 0.125)]);
    hide(&mut r);
    let back = frame(&gpu, &mut r, &[show(LEFT, &a, 1, 0.125)]);
    assert_eq!((back[0].0, back[0].1.uploads), (200, 0));

    // Edited, and hidden while the rebuild runs: the edit must not get lost.
    a.write_rgba8(0, 0, 2048, 2048, &[90, 90, 90, 255].repeat(2048 * 2048));
    assert!(r.invalidate_changed(1, &a) > 0);
    assert!(frame(&gpu, &mut r, &[show(LEFT, &a, 1, 0.125)])[0].1.rebuilding > 0);
    hide(&mut r);
    assert_eq!(r.invalidate_changed(1, &a), 0, "already announced");
    for _ in 0..2 {
        frame(&gpu, &mut r, &[show(LEFT, &a, 1, 0.125)]);
        assert!(r.wait_for_rebuild(Duration::from_secs(60)), "the rebuild never finished");
    }
    let edited = frame(&gpu, &mut r, &[show(LEFT, &a, 1, 0.125)]);
    assert_eq!((edited[0].0, edited[0].1.stale), (90, 0));
}
