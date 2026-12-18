// Shared wgpu renderer for the canvas. This one file is compiled by each slice against that
// toolkit's wgpu major (included with #[path]). Every version difference is a marked cfg,
// so the cost of supporting several wgpu majors is visible: search for `WGPU-DIFF`.

use canvas_core::{FramePlan, Pyramid, TILE};

pub const ATLAS: u32 = 8192;
pub const SLOTS_PER_ROW: u32 = ATLAS / TILE;
pub const SLOTS: u32 = SLOTS_PER_ROW * SLOTS_PER_ROW;

const SHADER: &str = r#"
struct U { screen: vec2<f32>, pad: vec2<f32> };
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
struct VOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) vi: u32, @location(0) rect: vec4<f32>, @location(1) uv: vec4<f32>) -> VOut {
  var corners = array<vec2<f32>, 6>(vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, 1.0), vec2(1.0, 0.0), vec2(1.0, 1.0));
  let c = corners[vi];
  let p = mix(rect.xy, rect.zw, c);
  var o: VOut;
  o.pos = vec4(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
  o.uv = mix(uv.xy, uv.zw, c);
  return o;
}
@fragment fn fs(i: VOut) -> @location(0) vec4<f32> { return textureSample(atlas, samp, i.uv); }
"#;

pub struct TileRenderer {
    atlas: wgpu::Texture,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    instances: wgpu::Buffer,
    capacity: usize,
    count: u32,
    /// Bytes uploaded and time spent in write_texture during the last prepare.
    pub last_upload_bytes: usize,
    pub last_upload_ms: f64,
}

impl TileRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> TileRenderer {
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tile atlas"),
            size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Tile bytes are sRGB-encoded. Decode on sample only if the target re-encodes on
            // write; otherwise pass the bytes through untouched. Mixing the two darkens the image.
            format: if format != format.remove_srgb_suffix() { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            // WGPU-DIFF: new required field (wgpu 31 only).
            #[cfg(feature = "wgpu31")]
            texture_binding_view_dimension: None,
        });
        let view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("canvas"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        // WGPU-DIFF: bind_group_layouts became &[Option<&BindGroupLayout>] and push constants
        // became `immediate_size` (wgpu 30+).
        #[cfg(any(feature = "wgpu30", feature = "wgpu31"))]
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        #[cfg(not(any(feature = "wgpu30", feature = "wgpu31")))]
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });

        let attrs = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 16, shader_location: 1 },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("canvas"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                // WGPU-DIFF: vertex buffer layouts became Option<..> (wgpu 30+).
                #[cfg(any(feature = "wgpu30", feature = "wgpu31"))]
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 32, step_mode: wgpu::VertexStepMode::Instance, attributes: &attrs })],
                #[cfg(not(any(feature = "wgpu30", feature = "wgpu31")))]
                buffers: &[wgpu::VertexBufferLayout { array_stride: 32, step_mode: wgpu::VertexStepMode::Instance, attributes: &attrs }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            // WGPU-DIFF: `multiview` (Option<NonZeroU32>) was renamed `multiview_mask` (wgpu 30+).
            #[cfg(any(feature = "wgpu30", feature = "wgpu31"))]
            multiview_mask: None,
            #[cfg(not(any(feature = "wgpu30", feature = "wgpu31")))]
            multiview: None,
            cache: None,
        });
        let capacity = 4096;
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas instances"),
            size: (capacity * 32) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        TileRenderer { atlas, pipeline, bind_group, uniform, instances, capacity, count: 0, last_upload_bytes: 0, last_upload_ms: 0.0 }
    }

    /// Upload tiles named in the plan and write the instance buffer.
    /// `size` is the canvas size in physical pixels.
    pub fn prepare(&mut self, queue: &wgpu::Queue, pyr: &Pyramid, plan: &FramePlan, size: [f32; 2]) {
        let t = std::time::Instant::now();
        for &(slot, key) in &plan.uploads {
            let data = pyr.tile(key);
            let (sx, sy) = (slot % SLOTS_PER_ROW, slot / SLOTS_PER_ROW);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: sx * TILE, y: sy * TILE, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(TILE * 4), rows_per_image: Some(TILE) },
                wgpu::Extent3d { width: TILE, height: TILE, depth_or_array_layers: 1 },
            );
        }
        self.last_upload_bytes = plan.uploads.len() * (TILE * TILE * 4) as usize;
        self.last_upload_ms = t.elapsed().as_secs_f64() * 1000.0;

        let mut data: Vec<f32> = Vec::with_capacity(plan.quads.len() * 8);
        let texel = 1.0 / ATLAS as f32;
        let tile_uv = TILE as f32 / ATLAS as f32;
        for q in plan.quads.iter().take(self.capacity) {
            let (sx, sy) = ((q.slot % SLOTS_PER_ROW) as f32 * tile_uv, (q.slot / SLOTS_PER_ROW) as f32 * tile_uv);
            // Half-texel inset keeps linear filtering from bleeding in neighbouring slots.
            let u0 = sx + q.uv[0] * tile_uv + texel * 0.5;
            let v0 = sy + q.uv[1] * tile_uv + texel * 0.5;
            let u1 = sx + q.uv[2] * tile_uv - texel * 0.5;
            let v1 = sy + q.uv[3] * tile_uv - texel * 0.5;
            data.extend_from_slice(&q.rect);
            data.extend_from_slice(&[u0, v0, u1, v1]);
        }
        self.count = (data.len() / 8) as u32;
        queue.write_buffer(&self.instances, 0, bytemuck_cast(&data));
        queue.write_buffer(&self.uniform, 0, bytemuck_cast(&[size[0], size[1], 0.0, 0.0]));
    }

    /// Record the draw into a render pass whose viewport covers the canvas area.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..6, 0..self.count);
    }
}

fn bytemuck_cast(v: &[f32]) -> &[u8] {
    // f32 has no padding or invalid bit patterns; viewing it as bytes is sound.
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}
