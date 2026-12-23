// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shader shows the colours the CPU maths says: what a user sees under the pointer is what
//! the picker returns.
//!
//! With no GPU adapter the tests record SKIPPED and pass, unless `HADAL_REQUIRE_GPU=1`
//! (`gpu-canvas/tests/common/mod.rs`, shared).

use colour_widgets::render::{Frame, Renderer};
use colour_widgets::*;

#[path = "../../gpu-canvas/tests/common/mod.rs"]
mod common;
use common::{Gpu, gpu};

const FORMATS: [wgpu::TextureFormat; 2] = [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb];

struct Shot {
    width: u32,
    pixels: Vec<[u8; 4]>,
}

impl Shot {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        self.pixels[(y * self.width + x) as usize]
    }
}

/// Draws over nothing and returns the target's bytes.
fn shoot(gpu: &Gpu, format: wgpu::TextureFormat, frame: &Frame) -> Shot {
    let [width, height] = frame.size.map(|v| (v * frame.scale).round() as u32);
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let renderer = Renderer::new(&gpu.device, format);
    let widget = renderer.prepare(&gpu.device, frame);
    let view = target.create_view(&Default::default());
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        renderer.draw(&widget, &mut pass);
    }
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) };
    enc.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &readback, layout }, size);
    gpu.queue.submit([enc.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
    let data = readback.slice(..).get_mapped_range();
    let pixels = data.chunks(row as usize).flat_map(|r| r[..(width * 4) as usize].chunks(4).map(|p| [p[0], p[1], p[2], p[3]])).collect();
    Shot { width, pixels }
}

fn close(got: [u8; 4], want: [f32; 3], by: i32, what: &str) {
    for (g, w) in got.iter().zip(want) {
        assert!((*g as i32 - (w * 255.0).round() as i32).abs() <= by, "{what}: got {got:?}, want {:?}", want.map(|v| v * 255.0));
    }
}

/// Presses at pixels all over both kinds of picker, in four spaces and on two displays, and
/// compares the pixel there with the colour the picker returns.
#[test]
fn the_colour_under_the_pointer_is_the_colour_picked() {
    let Some(gpu) = gpu("colour widgets: pixel under the pointer") else { return };
    let spaces = [Space::srgb(), Space::srgb().linear(), Space::display_p3(), Space::adobe_rgb()];
    for display in [Space::srgb(), Space::display_p3()] {
        for space in &spaces {
            for layout in [PickerLayout::square((150.0, 120.0), 14.0, 8.0), PickerLayout::wheel(120.0, 14.0, 8.0)] {
                let start = Picker::new(space.clone(), [0.2, 0.55, 0.8]);
                let (w, h) = layout.size();
                let look = PickerLook { radius: 0.0, marker: [0.0; 4], marker_edge: [0.0; 4], marker_radius: 5.0 };
                let shapes = start.shapes(&layout, &look);
                let to_display = Convert::new(space, &display);
                for format in FORMATS {
                    let shot = shoot(&gpu, format, &Frame { shapes: &shapes, size: [w, h], scale: 1.0, space, display: &display });
                    for y in (3..h as u32 - 3).step_by(9) {
                        for x in (3..w as u32 - 3).step_by(9) {
                            let mut p = start.clone();
                            if p.input(Input::Press(Point::new(x as f32 + 0.5, y as f32 + 0.5)), &layout).is_none()
                                || shot.at(x, y)[3] != 255
                            {
                                continue;
                            }
                            // The main field is at the start's strip value, and the reverse.
                            let what = format!("{} on {} at {x},{y} {layout:?}", space.name(), display.name());
                            let on_strip = x as f32 > w - 14.0;
                            if on_strip && matches!(layout, PickerLayout::Square { .. }) {
                                // The hue strip shows the pure hue, not the picked colour.
                                let hue = p.hsv().h;
                                p.set_rgb([1.0, 0.0, 0.0]);
                                let pure = Hsv { h: hue, s: 1.0, v: 1.0 }.to_rgb();
                                let axes = if space.transfer() == Transfer::Linear { Transfer::Srgb } else { space.transfer() };
                                let stored = pure.map(|v| space.transfer().encode(axes.decode(v)));
                                close(shot.at(x, y), to_display.show(stored).rgb, 2, &what);
                            } else {
                                close(shot.at(x, y), to_display.show(p.rgb()).rgb, 2, &what);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn chrome_keeps_its_colour_on_both_targets_and_at_any_scale() {
    let Some(gpu) = gpu("colour widgets: chrome") else { return };
    let color = [0.8, 0.4, 0.2, 1.0];
    let shapes = [Shape::Fill { rect: Rect::new(4.0, 4.0, 12.0, 12.0), radius: 3.0, color }];
    let srgb = Space::srgb();
    for format in FORMATS {
        for scale in [1.0, 1.5, 2.0] {
            let shot = shoot(&gpu, format, &Frame { shapes: &shapes, size: [20.0; 2], scale, space: &srgb, display: &srgb });
            let px = |v: f32| (v * scale) as u32;
            close(shot.at(px(10.0), px(10.0)), [0.8, 0.4, 0.2], 1, "inside");
            close(shot.at(px(2.0), px(10.0)), [0.0; 3], 0, "outside");
            close(shot.at(px(4.0), px(4.0)), [0.0; 3], 40, "the corner is cut");
        }
    }
}

/// Bars narrower than a pixel, at a scale that puts their edges between pixels: a seam would
/// show as a dark column.
#[test]
fn histogram_bars_show_no_seams() {
    let Some(gpu) = gpu("colour widgets: histogram") else { return };
    let h = Histogram::from_counts(&[7; 256]);
    let white = [1.0; 4];
    let clear = [0.0; 4];
    let look = GraphLook {
        fill: clear,
        border: clear,
        radius: 0.0,
        grid: clear,
        histogram: [1.0, 1.0, 1.0, 0.5],
        line: clear,
        line_width: 1.0,
        handle: clear,
        handle_active: white,
        handle_edge: clear,
        handle_radius: 4.0,
    };
    let rect = Rect::new(0.0, 0.0, 150.0, 20.0);
    let shapes = CurveEditor::default().shapes(rect, Some(&h), &look);
    let srgb = Space::srgb();
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let shot = shoot(&gpu, FORMATS[0], &Frame { shapes: &shapes, size: [150.0, 20.0], scale, space: &srgb, display: &srgb });
        for x in 0..shot.width {
            close(shot.at(x, 10), [0.5; 3], 1, &format!("column {x} at scale {scale}"));
        }
    }
}
