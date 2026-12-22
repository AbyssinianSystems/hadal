// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The wgpu renderer (wgpu 27, the version iced 0.14 uses).
//!
//! One instanced quad per [`Shape`], one draw call per widget. The fragment shader works out
//! each shape's edge as a distance, so edges are smooth at any scale, and computes gradients per
//! pixel through the same steps as [`Convert`](crate::Convert): stored value, light, matrix,
//! clip, display value. A test holds the two together.
//!
//! The renderer writes premultiplied colour, encoded for the display. When the target format is
//! sRGB, the hardware encodes on write, so the shader undoes that step first.

use crate::shape::{Field, Shape};
use crate::space::{Convert, Space, Transfer};
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt as _;

const SHADER: &str = r#"
struct U {
    m0: vec4<f32>, m1: vec4<f32>, m2: vec4<f32>,
    size: vec2<f32>,
    // 0: the shader encodes. 1: the target does.
    srgb_target: f32,
    _pad: f32,
    // Kind (0 linear, 1 sRGB, 2 power) and exponent.
    axes: vec2<f32>,
    display: vec2<f32>,
};
@group(0) @binding(0) var<uniform> u: U;

struct V {
    @builtin(position) clip: vec4<f32>,
    @location(0) p: vec2<f32>,
    @location(1) @interpolate(flat) a: vec4<f32>,
    @location(2) @interpolate(flat) b: vec4<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) kind: u32,
};

@vertex
fn vs(@builtin(vertex_index) i: u32, @location(0) a: vec4<f32>, @location(1) b: vec4<f32>,
      @location(2) color: vec4<f32>, @location(3) kind: u32) -> V {
    // Room for the smoothed edge, and for a line's width. A bar keeps its exact sides.
    var grow = 1.0;
    if (kind == 2u) { grow = 1.0 + b.y * 0.5; }
    if (kind == 3u) { grow = 0.0; }
    let lo = min(a.xy, a.zw) - grow;
    let hi = max(a.xy, a.zw) + grow;
    let corner = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    let p = select(lo, hi, corner > vec2<f32>(0.5));
    var v: V;
    v.clip = vec4<f32>(p.x / u.size.x * 2.0 - 1.0, 1.0 - p.y / u.size.y * 2.0, 0.0, 1.0);
    v.p = p;
    v.a = a;
    v.b = b;
    v.color = color;
    v.kind = kind;
    return v;
}

fn decode(t: vec2<f32>, v: vec3<f32>) -> vec3<f32> {
    if (t.x == 1.0) {
        return select(pow((v + 0.055) / 1.055, vec3<f32>(2.4)), v / 12.92, v <= vec3<f32>(0.04045));
    }
    if (t.x == 2.0) { return pow(v, vec3<f32>(t.y)); }
    return v;
}

fn encode(t: vec2<f32>, v: vec3<f32>) -> vec3<f32> {
    if (t.x == 1.0) {
        return select(1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - 0.055, v * 12.92, v <= vec3<f32>(0.0031308));
    }
    if (t.x == 2.0) { return pow(v, vec3<f32>(1.0 / t.y)); }
    return v;
}

fn hsv(h: f32, s: f32, v: f32) -> vec3<f32> {
    let n = vec3<f32>(5.0, 3.0, 1.0) + h / 60.0;
    let k = n - 6.0 * floor(n / 6.0);
    return v - v * s * clamp(min(k, 4.0 - k), vec3<f32>(0.0), vec3<f32>(1.0));
}

// A colour of the widget's space, on its axes, as the display shows it.
fn show(c: vec3<f32>) -> vec3<f32> {
    let light = decode(u.axes, c);
    let there = vec3<f32>(dot(u.m0.xyz, light), dot(u.m1.xyz, light), dot(u.m2.xyz, light));
    return encode(u.display, clamp(there, vec3<f32>(0.0), vec3<f32>(1.0)));
}

// Distance outside a rounded rectangle.
fn rounded(p: vec2<f32>, a: vec4<f32>, radius: f32) -> f32 {
    let half = (a.zw - a.xy) * 0.5;
    let r = min(radius, min(half.x, half.y));
    let q = abs(p - (a.xy + a.zw) * 0.5) - half + r;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs(v: V) -> @location(0) vec4<f32> {
    var d = -1.0;
    var c = v.color;
    let t = clamp((v.p - v.a.xy) / max(v.a.zw - v.a.xy, vec2<f32>(1e-6)), vec2<f32>(0.0), vec2<f32>(1.0));
    switch v.kind {
        case 0u: { d = rounded(v.p, v.a, v.b.x); }
        case 1u: {
            let outer = rounded(v.p, v.a, v.b.x);
            d = max(outer, -outer - v.b.y);
        }
        case 2u: {
            let along = v.a.zw - v.a.xy;
            let s = clamp(dot(v.p - v.a.xy, along) / max(dot(along, along), 1e-9), 0.0, 1.0);
            d = length(v.p - v.a.xy - along * s) - v.b.y * 0.5;
        }
        case 3u: { d = v.a.y - v.p.y; }
        case 4u: {
            d = rounded(v.p, v.a, v.b.x);
            c = vec4<f32>(show(hsv(v.b.z, t.x, 1.0 - t.y)), 1.0);
        }
        case 5u: {
            d = rounded(v.p, v.a, v.b.x);
            c = vec4<f32>(show(hsv(t.y * 360.0, 1.0, 1.0)), 1.0);
        }
        case 6u: {
            let r = min(v.a.z - v.a.x, v.a.w - v.a.y) * 0.5;
            let q = (v.p - (v.a.xy + v.a.zw) * 0.5) * vec2<f32>(1.0, -1.0);
            let far = length(q);
            d = far - r;
            // atan2 is undefined at 0, 0, where saturation is 0 and the hue does not matter.
            var h = 0.0;
            if (far > 1e-4) { h = degrees(atan2(q.y, q.x)); }
            c = vec4<f32>(show(hsv(h, min(far / r, 1.0), v.b.z)), 1.0);
        }
        case 7u: {
            d = rounded(v.p, v.a, v.b.x);
            c = vec4<f32>(show(hsv(v.b.z, v.b.w, 1.0 - t.y)), 1.0);
        }
        default: {
            d = rounded(v.p, v.a, v.b.x);
            c = vec4<f32>(show(vec3<f32>(t.x)), 1.0);
        }
    }
    // Fully covered half a pixel inside the edge.
    let alpha = c.a * clamp(0.5 - d, 0.0, 1.0);
    var rgb = c.rgb;
    if (u.srgb_target == 1.0) { rgb = decode(vec2<f32>(1.0, 0.0), rgb); }
    return vec4<f32>(rgb * alpha, alpha);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    matrix: [[f32; 4]; 3],
    size: [f32; 2],
    srgb_target: f32,
    _pad: f32,
    axes: [f32; 2],
    display: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    /// Left, top, right, bottom; a line's two ends.
    a: [f32; 4],
    /// Corner radius, line width, then a gradient's own two numbers.
    b: [f32; 4],
    color: [f32; 4],
    kind: u32,
}

fn curve(t: Transfer) -> [f32; 2] {
    match t {
        Transfer::Linear => [0.0, 0.0],
        Transfer::Srgb => [1.0, 0.0],
        Transfer::Gamma(g) => [2.0, g],
    }
}

/// `scale`: physical pixels per logical pixel. `chrome`: sRGB to the display.
fn instance(shape: &Shape, scale: f32, chrome: &Convert) -> Instance {
    let edges = |r: crate::Rect| [r.x, r.y, r.x + r.width, r.y + r.height].map(|v| v * scale);
    let color = |[r, g, b, a]: [f32; 4]| {
        let [r, g, b] = chrome.show([r, g, b]).rgb;
        [r, g, b, a]
    };
    match *shape {
        Shape::Fill { rect, radius, color: c } => Instance { a: edges(rect), b: [radius * scale, 0.0, 0.0, 0.0], color: color(c), kind: 0 },
        Shape::Border { rect, radius, width, color: c } => {
            Instance { a: edges(rect), b: [radius * scale, width * scale, 0.0, 0.0], color: color(c), kind: 1 }
        }
        Shape::Line { from, to, width, color: c } => {
            let a = [from.x, from.y, to.x, to.y].map(|v| v * scale);
            Instance { a, b: [0.0, width * scale, 0.0, 0.0], color: color(c), kind: 2 }
        }
        Shape::Bar { rect, color: c } => Instance { a: edges(rect), b: [0.0; 4], color: color(c), kind: 3 },
        Shape::Field { rect, radius, field } => {
            let (kind, x, y) = match field {
                Field::SatVal { hue } => (4, hue, 0.0),
                Field::Hue => (5, 0.0, 0.0),
                Field::Wheel { value } => (6, value, 0.0),
                Field::Value { hue, sat } => (7, hue, sat),
                Field::Grey => (8, 0.0, 0.0),
            };
            Instance { a: edges(rect), b: [radius * scale, 0.0, x, y], color: [0.0; 4], kind }
        }
    }
}

/// One widget for one frame.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    pub shapes: &'a [Shape],
    /// The widget's size in logical pixels. `draw`'s viewport must be this times `scale`.
    pub size: [f32; 2],
    /// Physical pixels per logical pixel.
    pub scale: f32,
    /// The space the gradients are in: the picker's own.
    pub space: &'a Space,
    /// The space the target is shown in. sRGB unless the window is known to be another.
    pub display: &'a Space,
}

/// A widget's buffers, ready to draw. It belongs to the caller, so nothing here needs evicting.
#[derive(Debug)]
pub struct Prepared {
    instances: wgpu::Buffer,
    count: u32,
    bind: wgpu::BindGroup,
}

pub struct Renderer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    srgb_target: bool,
}

impl Renderer {
    /// `target` is the format `draw` will write to.
    pub fn new(device: &wgpu::Device, target: wgpu::TextureFormat) -> Renderer {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("colour widgets"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("colour widgets"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("colour widgets"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Uint32];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("colour widgets"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        Renderer { pipeline, layout, srgb_target: target.is_srgb() }
    }

    pub fn prepare(&self, device: &wgpu::Device, frame: &Frame) -> Prepared {
        let chrome = Convert::new(&Space::srgb(), frame.display);
        let instances: Vec<Instance> = frame.shapes.iter().map(|s| instance(s, frame.scale, &chrome)).collect();
        let uniform = Uniform {
            matrix: Convert::new(frame.space, frame.display).matrix.map(|[a, b, c]| [a, b, c, 0.0]),
            size: frame.size.map(|v| v * frame.scale),
            srgb_target: if self.srgb_target { 1.0 } else { 0.0 },
            _pad: 0.0,
            axes: curve(frame.space.axes()),
            display: curve(frame.display.transfer()),
        };
        let buffer = |label, contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage })
        };
        let uniform = buffer("colour widgets uniform", bytemuck::bytes_of(&uniform), wgpu::BufferUsages::UNIFORM);
        Prepared {
            instances: buffer("colour widgets instances", bytemuck::cast_slice(&instances), wgpu::BufferUsages::VERTEX),
            count: instances.len() as u32,
            bind: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("colour widgets"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
            }),
        }
    }

    /// Draws into the pass's current viewport, which the caller sets to the widget's rectangle.
    pub fn draw(&self, widget: &Prepared, pass: &mut wgpu::RenderPass<'_>) {
        if widget.count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &widget.bind, &[]);
        pass.set_vertex_buffer(0, widget.instances.slice(..));
        pass.draw(0..4, 0..widget.count);
    }
}
