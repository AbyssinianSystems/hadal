// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dashed lines over a canvas, such as the outline of a selection. They are drawn straight into the caller's
//! pass, after the image. Their places are in the image's pixels and stay on the GPU, so a pan or a zoom only
//! writes a uniform, however many lines there are.

use crate::view::View;
use bytemuck::{Pod, Zeroable};

/// Lines that change together.
pub struct Lines<'a> {
    /// The same number means the same lines as in the frame before, and `segments` is not asked. `None`: they are
    /// new in every frame.
    pub key: Option<u64>,
    /// Each from `[x0, y0]` to `[x1, y1]`, in the image's pixels.
    pub segments: &'a dyn Fn() -> Vec<[f32; 4]>,
}

/// How lines look. Dashes of the two colours take turns and stand still on the screen, so the lines show on any
/// image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineStyle {
    /// Opaque linear RGB.
    pub light: [f32; 3],
    pub dark: [f32; 3],
    /// In the view's pixels, as is `dash`, the length of a dash on a level line.
    pub width: f32,
    pub dash: f32,
}

// A dash is where the place on the screen falls, not how far along the line it is: that needs no lengths, and
// lines in pieces get even dashes. The slant keeps the dashes of a line at 45 degrees apart.
const SHADER: &str = r#"
struct U { screen: vec2<f32>, offset: vec2<f32>, zoom: f32, width: f32, dash: f32, _pad: f32, light: vec4<f32>, dark: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;
@vertex fn vs(@builtin(vertex_index) vi: u32, @location(0) line: vec4<f32>) -> @builtin(position) vec4<f32> {
  var corners = array<vec2<f32>, 6>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0), vec2(-1.0, 1.0), vec2(1.0, -1.0), vec2(1.0, 1.0));
  let c = corners[vi];
  let a = line.xy * u.zoom + u.offset;
  let b = line.zw * u.zoom + u.offset;
  let long = distance(a, b);
  var along = vec2(1.0, 0.0);
  if (long > 0.0) { along = (b - a) / long; }
  // Half a width longer at both ends, which closes the corners.
  let p = select(a, b, c.x > 0.0) + (along * c.x + vec2(-along.y, along.x) * c.y) * u.width * 0.5;
  return vec4(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  if (fract((pos.x + pos.y * 0.6) / (2.0 * u.dash)) < 0.5) { return u.light; }
  return u.dark;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    screen: [f32; 2],
    offset: [f32; 2],
    zoom: f32,
    width: f32,
    dash: f32,
    _pad: f32,
    light: [f32; 4],
    dark: [f32; 4],
}

pub(crate) struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// The target does not turn linear colours into sRGB itself.
    encode: bool,
}

/// The lines of one canvas.
pub(crate) struct State {
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    layers: Vec<Layer>,
}

struct Layer {
    key: Option<u64>,
    lines: u32,
    buffer: Option<wgpu::Buffer>,
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Pipeline {
        let label = Some("canvas lines");
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let of_group = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label,
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let segment = wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 0 };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label,
            layout: Some(&of_group),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &[segment],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        Pipeline { pipeline, layout, encode: !format.is_srgb() }
    }

    pub fn state(&self, device: &wgpu::Device) -> State {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas lines uniform"),
            size: size_of::<Uniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas lines bind"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        State { uniform, bind, layers: vec![] }
    }

    fn color(&self, c: [f32; 3]) -> [f32; 4] {
        let encoded = |v: f32| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        let [r, g, b] = if self.encode { c.map(encoded) } else { c };
        [r, g, b, 1.0]
    }

    pub fn set(&self, device: &wgpu::Device, queue: &wgpu::Queue, state: &mut State, view: &View, style: &LineStyle, all: &[Lines]) {
        state.layers.resize_with(all.len(), || Layer { key: None, lines: 0, buffer: None });
        for (layer, new) in state.layers.iter_mut().zip(all) {
            if new.key.is_some() && new.key == layer.key {
                continue;
            }
            let segments = (new.segments)();
            let bytes: &[u8] = bytemuck::cast_slice(&segments);
            (layer.key, layer.lines) = (new.key, segments.len() as u32);
            if layer.buffer.as_ref().is_none_or(|b| b.size() < bytes.len() as u64) {
                layer.buffer = (!bytes.is_empty()).then(|| {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("canvas lines"),
                        size: bytes.len().next_power_of_two() as u64,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                });
            }
            if let Some(b) = layer.buffer.as_ref().filter(|_| !bytes.is_empty()) {
                queue.write_buffer(b, 0, bytes);
            }
        }
        let uniform = Uniform {
            screen: view.size.map(|v| v as f32),
            offset: view.image_to_screen([0.0; 2]).map(|v| v as f32),
            zoom: view.zoom as f32,
            width: style.width.max(1.0),
            dash: style.dash.max(1.0),
            _pad: 0.0,
            light: self.color(style.light),
            dark: self.color(style.dark),
        };
        queue.write_buffer(&state.uniform, 0, bytemuck::bytes_of(&uniform));
    }

    pub fn draw(&self, state: &State, pass: &mut wgpu::RenderPass<'_>) {
        for (layer, buffer) in state.layers.iter().filter(|l| l.lines > 0).filter_map(|l| Some((l, l.buffer.as_ref()?))) {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &state.bind, &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..6, 0..layer.lines);
        }
    }
}
