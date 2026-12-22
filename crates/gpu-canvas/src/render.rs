// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The wgpu renderer (wgpu 27, the version iced 0.14 uses).
//!
//! Two passes:
//! 1. `prepare` draws the tiles into an offscreen linear-light float texture the size of the
//!    canvas, over the surround colour, and submits that work itself. Tiles are premultiplied
//!    in linear light at upload, and the atlas is `Rgba8UnormSrgb`, so sampling decodes to
//!    linear before the bilinear filter. Blending (premultiplied) happens in the float target,
//!    also in linear.
//! 2. `draw` copies that texture 1:1 into the caller's render pass. If the target format is not
//!    sRGB (iced's default surface), the shader encodes to sRGB; if it is, the hardware does.
//!
//! With a [`Checker`] set, `prepare` first fills the image's screen rectangle with a checkerboard,
//! so transparent pixels show the checks and the surround stays outside the image only.
//!
//! Each atlas slot holds a tile plus a one-pixel border from its neighbours, so filtering across
//! tile seams matches filtering inside one texture.
//!
//! Sampling: bilinear below 100% zoom, nearest at 100% and above ([`sharp_pixels`]), so each
//! image pixel shows as a sharp square when magnified, as in other raster editors.

use crate::cache::{FramePlan, TileCache, UploadBudget};
use crate::pyramid::{GUTTER_BYTES, Pyramid, TILE, TileKey};
use crate::view::View;
use bytemuck::{Pod, Zeroable};
use std::sync::{Mutex, mpsc};

const SLOT: u32 = TILE + 2;
/// Bytes per row of a slot's pixels as built.
const ROW: usize = (SLOT * 4) as usize;
/// Bytes per row of a slot in the staging buffer: `ROW` rounded up to what a buffer to texture
/// copy requires, so wgpu copies the rows as they are instead of repacking them.
const STAGED_ROW: usize = ROW.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
/// Bytes of a slot in the staging buffer.
const STAGED_SLOT: usize = STAGED_ROW * SLOT as usize;
// D3D12 wants texture data in a buffer to start at a multiple of 512. Whole slots keep to it.
const _: () = assert!(STAGED_SLOT.is_multiple_of(512));

/// True when the canvas samples with nearest filtering: at `zoom` (screen pixels per image
/// pixel) of 1.0 and above. Below that the pyramid level plus bilinear filtering applies.
pub fn sharp_pixels(zoom: f64) -> bool {
    zoom >= 1.0
}
const INTERMEDIATE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

const TILE_SHADER: &str = r#"
struct U { screen: vec2<f32>, _pad: vec2<f32> };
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
// The atlas is sRGB: this sample is already linear, premultiplied, and was filtered in linear light.
@fragment fn fs(i: VOut) -> @location(0) vec4<f32> { return textureSample(atlas, samp, i.uv); }
"#;

// One quad over the image's screen rectangle. Squares are `size` physical pixels, anchored at the
// image's top-left corner so they move with the image when it pans.
const CHECKER_SHADER: &str = r#"
struct U { rect: vec4<f32>, screen: vec2<f32>, size: f32, _pad: f32, light: vec4<f32>, dark: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;
@vertex fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
  var corners = array<vec2<f32>, 6>(vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, 1.0), vec2(1.0, 0.0), vec2(1.0, 1.0));
  let p = mix(u.rect.xy, u.rect.zw, corners[vi]);
  return vec4(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let cell = vec2<i32>(floor((pos.xy - u.rect.xy) / u.size));
  if (((cell.x + cell.y) & 1) == 0) { return u.light; }
  return u.dark;
}
"#;

const BLIT_SHADER: &str = r#"
struct U { origin: vec2<f32>, encode: f32, _pad: f32 };
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var src: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
  let p = vec2(f32((vi << 1u) & 2u), f32(vi & 2u));
  return vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
fn encode(c: vec3<f32>) -> vec3<f32> {
  let lo = c * 12.92;
  let hi = 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055;
  return select(hi, lo, c <= vec3(0.0031308));
}
@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let size = vec2<i32>(textureDimensions(src));
  let p = clamp(vec2<i32>(floor(pos.xy - u.origin)), vec2(0), size - 1);
  var c = textureLoad(src, p, 0);
  c = clamp(c, vec4(0.0), vec4(1.0));
  if (u.encode > 0.5) { return vec4(encode(c.rgb), 1.0); }
  return vec4(c.rgb, 1.0);
}
"#;

/// The checkerboard drawn under the image so transparent pixels read as transparent, not as the
/// surround. Colours are opaque linear RGB (the caller converts its tokens); `size` is the side
/// of one square in the view's pixels (physical pixels for the renderer).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Checker {
    pub light: [f32; 3],
    pub dark: [f32; 3],
    pub size: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CheckerUniform {
    rect: [f32; 4],
    screen: [f32; 2],
    size: f32,
    _pad: f32,
    light: [f32; 4],
    dark: [f32; 4],
}

/// Where `checker` lands for an image of `image` pixels in `view`, as the uniform the shader reads.
fn checker_uniform(checker: &Checker, image: [u32; 2], view: &View) -> CheckerUniform {
    let a = view.image_to_screen([0.0, 0.0]);
    let b = view.image_to_screen([image[0] as f64, image[1] as f64]);
    let [lr, lg, lb] = checker.light;
    let [dr, dg, db] = checker.dark;
    CheckerUniform {
        rect: [a[0] as f32, a[1] as f32, b[0] as f32, b[1] as f32],
        screen: [view.size[0] as f32, view.size[1] as f32],
        size: checker.size.max(1.0),
        _pad: 0.0,
        light: [lr, lg, lb, 1.0],
        dark: [dr, dg, db, 1.0],
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    rect: [f32; 4],
    uv: [f32; 4],
}

/// Per-frame numbers for benchmarks.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameInfo {
    pub quads: usize,
    pub uploads: usize,
    pub deferred: usize,
    /// Uploads that refreshed an invalidated tile in place (included in `uploads`).
    pub reuploads: usize,
    /// Visible invalidated tiles still showing old pixels, waiting for budget.
    pub stale: usize,
    /// CPU time on the calling thread to build gutters into staging memory for this frame's
    /// uploads, plus the snapshot handed to the background rebuild. No mips build here: tiles
    /// whose mips are missing build in the background (`unbuilt`, `rebuilding`). Not GPU time.
    pub upload_cpu_ms: f64,
    /// Invalidated tiles whose mips are rebuilding in the background, drawn with their old
    /// pixels meanwhile (included in `stale`).
    pub rebuilding: usize,
    /// Wall time of the background rebuild whose results this frame uploaded, or 0.
    pub rebuild_ms: f64,
    /// Wanted tiles (visible, or the root) whose mips are not built yet. They build in the
    /// background; meanwhile coarser resident tiles stand in, or nothing for a fresh image.
    pub unbuilt: usize,
    /// Tiles this frame was allowed to upload ([`UploadBudget::tiles`]). Below the renderer's
    /// `max_tiles` when earlier upload frames ran over its time target.
    pub upload_budget: usize,
    /// Background rebuilds that failed (the worker panicked) since this renderer was made.
    /// Their tiles stay stale and are tried again after [`REBUILD_RETRY`].
    pub rebuild_failures: usize,
}

/// How long the renderer waits after a failed background rebuild before it starts another. A
/// rebuild that fails every time then costs one attempt per interval, not one per frame.
pub const REBUILD_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// A background rebuild, for the image `image`, from `snap`: `warm` are tiles to build mips for
/// (no slot yet), `tiles` are resident tiles to rebuild and premultiply for their slots.
struct Job {
    image: u64,
    snap: Pyramid,
    warm: Vec<TileKey>,
    tiles: Vec<(u32, TileKey)>,
    /// Makes the worker panic instead of building ([`CanvasRenderer::fail_next_rebuild`]).
    fail: bool,
}

/// A finished rebuild: premultiplied gutter tiles ready for [`CanvasRenderer::stage`].
struct Done {
    image: u64,
    snap: Pyramid,
    tiles: Vec<(u32, TileKey, Vec<u8>)>,
    ms: f64,
}

/// What the worker sends back for each job.
enum Outcome {
    Built(Done),
    /// The job panicked. The panic hook of the program, if any, has reported it.
    Failed,
}

/// One worker thread that rebuilds mips and gutters off the thread calling `prepare`. It splits
/// each job across the other cores. It stops when the renderer drops its sender. A job that
/// panics is caught and answered with [`Outcome::Failed`], so the worker outlives it.
struct Rebuilder {
    jobs: mpsc::Sender<Job>,
    /// In a mutex only so the renderer is `Sync` (iced requires it); always reached through
    /// `&mut`, so never contended.
    done: Mutex<mpsc::Receiver<Outcome>>,
    /// The slot tiles of the job in flight, if any.
    busy: Vec<(u32, TileKey)>,
    /// A job is in flight (it may have only `warm` tiles).
    in_flight: bool,
    /// A finished job taken off the channel by `wait_for_rebuild`, for the next frame.
    ready: Option<Outcome>,
    /// Set by a failed job: no new job starts before this time.
    retry_at: Option<std::time::Instant>,
}

impl Rebuilder {
    fn spawn() -> Rebuilder {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel();
        std::thread::Builder::new()
            .name("gpu-canvas mip rebuild".into())
            .spawn(move || {
                for job in rx {
                    // The job owns everything it touches, so nothing half-built outlives a panic.
                    let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(job))) {
                        Ok(done) => Outcome::Built(done),
                        Err(_) => Outcome::Failed,
                    };
                    if tx.send(outcome).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn rebuild thread");
        Rebuilder { jobs, done: Mutex::new(done), busy: vec![], in_flight: false, ready: None, retry_at: None }
    }

    /// No job may start now: one is in flight, or the last one failed too recently.
    fn held(&self) -> bool {
        self.in_flight || self.retry_at.is_some_and(|t| std::time::Instant::now() < t)
    }
}

/// Runs one job on the worker thread, split across the other cores.
fn build(job: Job) -> Done {
    assert!(!job.fail, "rebuild failure requested (CanvasRenderer::fail_next_rebuild)");
    let t = std::time::Instant::now();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).saturating_sub(1).max(1);
    let snap = &job.snap;
    snap.build_gutters(&job.warm, threads);
    let chunk = job.tiles.len().div_ceil(threads).max(1);
    let tiles: Vec<_> = std::thread::scope(|s| {
        let parts: Vec<_> = job
            .tiles
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|&(slot, k)| {
                            let mut px = snap.tile_with_gutter(k);
                            crate::pyramid::premultiply_srgb(&mut px);
                            (slot, k, px)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts.into_iter().flat_map(|p| p.join().expect("rebuild thread")).collect()
    });
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    Done { image: job.image, snap: job.snap, tiles, ms }
}

// Hosts such as iced keep the renderer in shared state.
const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<CanvasRenderer>();
};

pub struct CanvasRenderer {
    atlas: wgpu::Texture,
    per_row: u32,
    atlas_px: u32,
    pub cache: TileCache,
    /// GPU buffer the uploads pass through on their way to the atlas, sized for a full upload
    /// frame and reused every frame.
    staging: wgpu::Buffer,
    /// Slots of `staging` taken since the last submit.
    staged: usize,
    /// Tile uploads per frame: a count, lowered while uploads cost more than its time target.
    /// `prepare` copies it into `cache.upload_budget` every frame, so set the limits here.
    pub uploads: UploadBudget,
    tile_pipeline: wgpu::RenderPipeline,
    /// Tile bind groups: bilinear sampler, then nearest sampler.
    tile_bind: [wgpu::BindGroup; 2],
    tile_uniform: wgpu::Buffer,
    instances: wgpu::Buffer,
    capacity: usize,
    blit_pipeline: wgpu::RenderPipeline,
    blit_layout: wgpu::BindGroupLayout,
    blit_uniform: wgpu::Buffer,
    /// Linear-light canvas and its bind group, rebuilt when the canvas size changes.
    target: Option<(wgpu::Texture, wgpu::BindGroup)>,
    /// Identity of the image the cache holds tiles for.
    image: Option<u64>,
    /// The generation of that image whose edits [`CanvasRenderer::invalidate_changed`] has marked.
    marked: u64,
    /// 1.0 when `draw` must encode to sRGB in the shader (non-sRGB target).
    encode: f32,
    pub last: FrameInfo,
    /// Nearest sampling at 100% zoom and above ([`sharp_pixels`]). On by default; off forces
    /// bilinear at every zoom (the colour gate uses this to test GPU filtering).
    pub sharp: bool,
    /// Checkerboard under the image. Off by default: transparent pixels then show the surround.
    pub checker: Option<Checker>,
    checker_pipeline: wgpu::RenderPipeline,
    checker_uniform: wgpu::Buffer,
    checker_bind: wgpu::BindGroup,
    /// Started on the first rebuild that needs it.
    rebuilder: Option<Rebuilder>,
    /// Failed background rebuilds so far ([`FrameInfo::rebuild_failures`]).
    rebuild_failures: usize,
    /// The wait after a failed rebuild: [`REBUILD_RETRY`] unless a test shortened it.
    rebuild_retry: std::time::Duration,
    /// The next background job fails on purpose ([`CanvasRenderer::fail_next_rebuild`]).
    fail_next_rebuild: bool,
}

impl CanvasRenderer {
    /// `target_format` is the format `draw` will write to.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> CanvasRenderer {
        let max = device.limits().max_texture_dimension_2d.min(8192);
        let per_row = max / SLOT;
        let atlas_px = per_row * SLOT;
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas tile atlas"),
            size: wgpu::Extent3d { width: atlas_px, height: atlas_px, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let sampler = |label, filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        let samplers =
            [sampler("canvas sampler linear", wgpu::FilterMode::Linear), sampler("canvas sampler nearest", wgpu::FilterMode::Nearest)];
        let uniform = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let tile_uniform = uniform("canvas tile uniform");
        let checker_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas checker uniform"),
            size: size_of::<CheckerUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blit_uniform = uniform("canvas blit uniform");

        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let uniform_ty =
            wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
        let tex_ty = |filterable| wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let tile_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("canvas tile layout"),
            entries: &[
                entry(0, wgpu::ShaderStages::VERTEX, uniform_ty),
                entry(1, wgpu::ShaderStages::FRAGMENT, tex_ty(true)),
                entry(2, wgpu::ShaderStages::FRAGMENT, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("canvas blit layout"),
            entries: &[entry(0, wgpu::ShaderStages::FRAGMENT, uniform_ty), entry(1, wgpu::ShaderStages::FRAGMENT, tex_ty(false))],
        });
        let checker_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("canvas checker layout"),
            entries: &[entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, uniform_ty)],
        });
        let checker_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas checker bind"),
            layout: &checker_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: checker_uniform.as_entire_binding() }],
        });
        let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let tile_bind = samplers.map(|sampler| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("canvas tile bind"),
                layout: &tile_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: tile_uniform.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&atlas_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
                ],
            })
        });

        let pipeline = |label, src: &str, layout: &wgpu::BindGroupLayout, buffers: &[wgpu::VertexBufferLayout], format, blend| {
            let module = device
                .create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(src.into()) });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[layout],
                push_constant_ranges: &[],
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let attrs = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 16, shader_location: 1 },
        ];
        let tile_pipeline = pipeline(
            "canvas tiles",
            TILE_SHADER,
            &tile_layout,
            &[wgpu::VertexBufferLayout { array_stride: 32, step_mode: wgpu::VertexStepMode::Instance, attributes: &attrs }],
            INTERMEDIATE,
            // Premultiplied (see `upload`), blended in the linear float target.
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        // Opaque, so it replaces the surround under the image; tiles then blend over it.
        let checker_pipeline = pipeline("canvas checker", CHECKER_SHADER, &checker_layout, &[], INTERMEDIATE, None);
        let blit_pipeline = pipeline("canvas blit", BLIT_SHADER, &blit_layout, &[], target_format, None);

        let capacity = 1024;
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas instances"),
            size: (capacity * size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // A sRGB target encodes in hardware; anything else needs the shader to encode.
        let encode = if target_format.is_srgb() { 0.0 } else { 1.0 };
        CanvasRenderer {
            atlas,
            per_row,
            atlas_px,
            cache: TileCache::new(per_row * per_row, UploadBudget::DEFAULT.max_tiles),
            staging: staging_buffer(device, UploadBudget::DEFAULT.max_tiles),
            staged: 0,
            uploads: UploadBudget::DEFAULT,
            tile_pipeline,
            tile_bind,
            tile_uniform,
            instances,
            capacity,
            blit_pipeline,
            blit_layout,
            blit_uniform,
            target: None,
            image: None,
            marked: 0,
            encode,
            last: FrameInfo::default(),
            sharp: true,
            checker: None,
            checker_pipeline,
            checker_uniform,
            checker_bind,
            rebuilder: None,
            rebuild_failures: 0,
            rebuild_retry: REBUILD_RETRY,
            fail_next_rebuild: false,
        }
    }

    /// Uploads tiles for `view` and renders the canvas into the linear intermediate. Submits its
    /// own command buffer, so it runs before the caller's pass that later calls `draw`.
    ///
    /// - `image_id` identifies the pyramid; a new id drops every cached tile.
    /// - `view` is in physical pixels; its size is the canvas size.
    /// - `surround` is the colour outside the image, as linear RGBA.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pyr: &Pyramid, image_id: u64, view: &View, surround: [f64; 4]) {
        let w = (view.size[0].round() as u32).max(1);
        let h = (view.size[1].round() as u32).max(1);
        if self.image != Some(image_id) {
            self.cache.clear();
            self.image = Some(image_id);
            self.marked = pyr.generation;
        }
        self.ensure_target(device, w, h);
        let t = std::time::Instant::now();
        // The copies into the atlas go first in the same command buffer as the pass that samples it.
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas linear pass") });
        let finished = self.finish_rebuild(device, queue, &mut encoder, pyr, image_id);
        self.cache.upload_budget = self.uploads.tiles();
        let plan = self.cache.plan(pyr, view);
        self.upload(device, queue, &mut encoder, pyr, image_id, &plan);
        self.last.upload_budget = self.cache.upload_budget;
        self.last.uploads += finished.0;
        self.last.reuploads += finished.0;
        self.last.rebuild_ms = finished.1;
        self.last.upload_cpu_ms = t.elapsed().as_secs_f64() * 1000.0;

        let instances: Vec<Instance> = plan
            .quads
            .iter()
            .map(|q| {
                // Slot origin in atlas texels, past the one-pixel gutter.
                let ox = (q.slot % self.per_row * SLOT + 1) as f32;
                let oy = (q.slot / self.per_row * SLOT + 1) as f32;
                let a = self.atlas_px as f32;
                Instance { rect: q.rect, uv: [(ox + q.uv[0]) / a, (oy + q.uv[1]) / a, (ox + q.uv[2]) / a, (oy + q.uv[3]) / a] }
            })
            .collect();
        if instances.len() > self.capacity {
            self.capacity = instances.len().next_power_of_two();
            self.instances = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("canvas instances"),
                size: (self.capacity * size_of::<Instance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !instances.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
        }
        queue.write_buffer(&self.tile_uniform, 0, bytemuck::cast_slice(&[w as f32, h as f32, 0.0, 0.0]));
        let checker = self.checker.map(|c| checker_uniform(&c, [pyr.width, pyr.height], view));
        if let Some(c) = &checker {
            queue.write_buffer(&self.checker_uniform, 0, bytemuck::bytes_of(c));
        }

        let (target, _) = self.target.as_ref().expect("target built above");
        let view_tex = target.create_view(&wgpu::TextureViewDescriptor::default());
        {
            let [r, g, b, a] = surround;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("canvas linear pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_tex,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if checker.is_some() {
                pass.set_pipeline(&self.checker_pipeline);
                pass.set_bind_group(0, &self.checker_bind, &[]);
                pass.draw(0..6, 0..1);
            }
            if !instances.is_empty() {
                pass.set_pipeline(&self.tile_pipeline);
                pass.set_bind_group(0, &self.tile_bind[usize::from(self.sharp && sharp_pixels(view.zoom))], &[]);
                pass.set_vertex_buffer(0, self.instances.slice(..));
                pass.draw(0..6, 0..instances.len() as u32);
            }
        }
        queue.submit([encoder.finish()]);
        self.staged = 0;
        self.last.quads = instances.len();
        self.last.deferred = plan.deferred;
    }

    /// Marks every resident tile whose pixels change when level-0 pixels in `rect` change
    /// (`[x0, y0, x1, y1]`, end exclusive): the tiles under it at every level, plus neighbours
    /// whose one-pixel gutter it reaches. The next `prepare` calls re-upload the visible ones
    /// into their own slots, within the same per-frame upload budget as new tiles and ahead of
    /// them; until then they draw with their old pixels. `pyr` must be the pyramid of the image
    /// last passed to `prepare`, already holding the new pixels. Returns how many slots were
    /// marked.
    pub fn invalidate(&mut self, pyr: &Pyramid, rect: [u32; 4]) -> usize {
        self.cache.invalidate(&pyr.dirty_tiles(rect))
    }

    /// [`CanvasRenderer::invalidate`] for a caller that has the edited pyramid but not the rects:
    /// marks every resident tile written since the last call, by the generation each tile
    /// records. So edits that landed between two frames are all covered. Call it before `prepare`
    /// with the same arguments; for an image other than the last prepared it does nothing, as
    /// `prepare` starts that one afresh. Returns how many slots were marked.
    pub fn invalidate_changed(&mut self, pyr: &Pyramid, image_id: u64) -> usize {
        if self.image != Some(image_id) || self.marked == pyr.generation {
            return 0;
        }
        let since = std::mem::replace(&mut self.marked, pyr.generation);
        self.cache.invalidate_since(pyr, since)
    }

    /// Where `draw` places the canvas inside the caller's target, in physical pixels.
    pub fn set_origin(&self, queue: &wgpu::Queue, origin: [f32; 2]) {
        queue.write_buffer(&self.blit_uniform, 0, bytemuck::cast_slice(&[origin[0], origin[1], self.encode, 0.0]));
    }

    /// Copies the canvas into the caller's pass, 1:1, encoding to the target format. The pass's
    /// viewport and scissor should cover the canvas; `set_origin` gives its top-left corner.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some((_, bind)) = &self.target else { return };
        pass.set_pipeline(&self.blit_pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }

    fn ensure_target(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        if let Some((t, _)) = &self.target
            && t.width() == w
            && t.height() == h
        {
            return;
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas linear target"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: INTERMEDIATE,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas blit bind"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.blit_uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
            ],
        });
        self.target = Some((tex, bind));
    }

    /// Blocks until the background rebuild in flight (if any) has finished, or `timeout` passes.
    /// The result is still uploaded by the next [`CanvasRenderer::prepare`]. Returns false on a
    /// timeout. For tests and headless captures that need a settled frame without sleeping.
    #[doc(hidden)]
    pub fn wait_for_rebuild(&mut self, timeout: std::time::Duration) -> bool {
        let Some(rb) = &mut self.rebuilder else { return true };
        if !rb.in_flight || rb.ready.is_some() {
            return true;
        }
        rb.ready = match rb.done.get_mut().expect("not poisoned").recv_timeout(timeout) {
            Ok(outcome) => Some(outcome),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            // The worker is gone without answering: the job is lost, which is a failure.
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Outcome::Failed),
        };
        rb.ready.is_some()
    }

    /// Makes the next background rebuild panic in the worker, and failed rebuilds retry after
    /// `retry` instead of [`REBUILD_RETRY`]. For tests of the failure path.
    #[doc(hidden)]
    pub fn fail_next_rebuild(&mut self, retry: std::time::Duration) {
        self.fail_next_rebuild = true;
        self.rebuild_retry = retry;
    }

    /// Uploads a finished background rebuild, if one is ready. A tile whose slot changed hands or
    /// whose pixels were written again since the snapshot is marked dirty again instead. Returns
    /// the tiles uploaded and the rebuild's wall time.
    fn finish_rebuild(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pyr: &Pyramid,
        image_id: u64,
    ) -> (usize, f64) {
        let Some(rb) = &mut self.rebuilder else { return (0, 0.0) };
        let outcome = match rb.ready.take() {
            Some(o) => o,
            None => match rb.done.get_mut().expect("not poisoned").try_recv() {
                Ok(o) => o,
                Err(mpsc::TryRecvError::Empty) => return (0, 0.0),
                Err(mpsc::TryRecvError::Disconnected) if rb.in_flight => Outcome::Failed,
                Err(mpsc::TryRecvError::Disconnected) => return (0, 0.0),
            },
        };
        let busy = std::mem::take(&mut rb.busy);
        rb.in_flight = false;
        let done = match outcome {
            Outcome::Built(d) => d,
            Outcome::Failed => {
                // The tiles keep their old pixels and count as stale again, so a later frame
                // retries them, but not before the wait is over: a job that always fails must
                // not run, and report a panic, every frame.
                rb.retry_at = Some(std::time::Instant::now() + self.rebuild_retry);
                self.rebuild_failures += 1;
                let keys: Vec<TileKey> = busy.iter().map(|&(_, k)| k).collect();
                self.cache.invalidate(&keys);
                return (0, 0.0);
            }
        };
        if done.image != image_id {
            return (0, 0.0);
        }
        pyr.adopt(&done.snap);
        let mut current = vec![];
        for (slot, k, px) in done.tiles {
            if !self.cache.holds(slot, k) {
                continue;
            }
            if pyr.unchanged_since(k, done.snap.generation) {
                current.push((slot, px));
            } else {
                self.cache.invalidate(&[k]);
            }
        }
        let slots: Vec<u32> = current.iter().map(|&(slot, _)| slot).collect();
        if let Some(mut view) = self.stage(device, queue, encoder, &slots) {
            for ((_, px), staged) in current.iter().zip(view.as_chunks_mut::<STAGED_SLOT>().0) {
                copy_rows(px, staged);
            }
        }
        (current.len(), done.ms)
    }

    /// Copies a planned frame's tiles into their slots. An in-place refresh whose mips are not
    /// built goes to the background rebuild instead, and its slot keeps drawing the old pixels.
    /// New tiles are planned only once their mips exist; the plan's `unbuilt` tiles join the
    /// background job, so nothing here builds a mip.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pyr: &Pyramid,
        image_id: u64,
        plan: &FramePlan,
    ) {
        let mut background = vec![];
        let mut waiting = 0;
        let mut ready = vec![];
        for (&(slot, key), &in_place) in plan.uploads.iter().zip(&plan.in_place) {
            if in_place && !pyr.gutter_ready(key) {
                let rb = self.rebuilder.get_or_insert_with(Rebuilder::spawn);
                if !rb.held() {
                    background.push((slot, key));
                } else {
                    // One rebuild at a time: try again next frame.
                    self.cache.invalidate(&[key]);
                    waiting += 1;
                }
                continue;
            }
            ready.push((slot, key));
        }
        let uploaded = ready.len();
        let t = std::time::Instant::now();
        let slots: Vec<u32> = ready.iter().map(|&(slot, _)| slot).collect();
        if let Some(mut view) = self.stage(device, queue, encoder, &slots) {
            build_staged(pyr, ready.iter().map(|&(_, k)| k).zip(view.as_chunks_mut::<STAGED_SLOT>().0).collect());
        }
        // Only this part scales with the tile count, so only it sizes the next frames' budget.
        self.uploads.record(uploaded, t.elapsed().as_secs_f64() * 1000.0);
        // Wanted tiles with no mips yet build in the same job, so no frame waits on a mip chain.
        let warm = if self.rebuilder.as_ref().is_some_and(Rebuilder::held) { vec![] } else { plan.unbuilt.clone() };
        if !background.is_empty() || !warm.is_empty() {
            let fail = std::mem::take(&mut self.fail_next_rebuild);
            let job = Job { image: image_id, snap: pyr.snapshot(), warm, tiles: background.clone(), fail };
            let rb = self.rebuilder.get_or_insert_with(Rebuilder::spawn);
            // A send fails only when the worker thread is gone: start another and hand it the job.
            if let Err(mpsc::SendError(job)) = rb.jobs.send(job) {
                *rb = Rebuilder::spawn();
                rb.jobs.send(job).expect("a rebuild worker that has just started");
            }
            rb.busy = background;
            rb.in_flight = true;
            rb.retry_at = None;
        }
        self.last.unbuilt = plan.unbuilt.len();
        let rebuilding = self.rebuilder.as_ref().map_or(0, |rb| rb.busy.len());
        self.last.uploads = uploaded;
        self.last.reuploads = plan.reuploads.saturating_sub(plan.uploads.len() - uploaded);
        self.last.rebuilding = rebuilding;
        self.last.stale = plan.stale + waiting + rebuilding;
        self.last.rebuild_failures = self.rebuild_failures;
    }

    /// Staging memory for `slots`, `STAGED_SLOT` bytes each in that order, and the copies from it
    /// into the atlas. The caller fills the view and drops it before the submit. `None` for no
    /// slots, or when the device is lost: then the uploads are skipped, as nothing can
    /// draw them either.
    fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        slots: &[u32],
    ) -> Option<wgpu::QueueWriteBufferView> {
        let size = wgpu::BufferSize::new((slots.len() * STAGED_SLOT) as u64)?;
        let start = (self.staged * STAGED_SLOT) as u64;
        // A large background rebuild lands in one frame, past the upload budget. It gets a buffer
        // for that frame only, rather than keep that much memory for good.
        let extra = (start + size.get() > self.staging.size()).then(|| staging_buffer(device, slots.len()));
        let (buffer, start) = match &extra {
            Some(b) => (b, 0),
            None => {
                self.staged += slots.len();
                (&self.staging, start)
            }
        };
        let view = queue.write_buffer_with(buffer, start, size)?;
        for (i, slot) in slots.iter().enumerate() {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: start + (i * STAGED_SLOT) as u64,
                        bytes_per_row: Some(STAGED_ROW as u32),
                        rows_per_image: Some(SLOT),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: slot % self.per_row * SLOT, y: slot / self.per_row * SLOT, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d { width: SLOT, height: SLOT, depth_or_array_layers: 1 },
            );
        }
        Some(view)
    }
}

fn staging_buffer(device: &wgpu::Device, slots: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("canvas tile staging"),
        size: (slots * STAGED_SLOT) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

/// Copies a slot's rows into staging memory at its wider stride. The bytes between rows are
/// never read.
fn copy_rows(px: &[u8], staged: &mut [u8; STAGED_SLOT]) {
    for (src, dst) in px.as_chunks::<ROW>().0.iter().zip(staged.as_chunks_mut::<STAGED_ROW>().0) {
        dst[..ROW].copy_from_slice(src);
    }
}

/// Writes gutter pixels, premultiplied, into staging memory for tiles whose mips are built,
/// split across the cores when there are enough tiles to pay for the threads. Full 32-tile
/// upload frames were the slowest frames of a cold pan once mips stopped blocking (`pan_bench`).
///
/// Each thread builds in one ordinary buffer of its own and copies the result over: staging
/// memory can be uncached, where the reads that premultiplying and edge rows need are very slow.
fn build_staged(pyr: &Pyramid, mut tiles: Vec<(TileKey, &mut [u8; STAGED_SLOT])>) {
    let build = |part: &mut [(TileKey, &mut [u8; STAGED_SLOT])]| {
        let mut px = vec![0u8; GUTTER_BYTES];
        for (k, staged) in part {
            pyr.write_tile_with_gutter(*k, &mut px);
            crate::pyramid::premultiply_srgb(&mut px);
            copy_rows(&px, staged);
        }
    };
    if tiles.is_empty() {
        return;
    }
    // Under 0.1 ms a tile: below 4 tiles a thread costs more than it saves.
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(tiles.len() / 4).max(1);
    if threads == 1 {
        return build(&mut tiles);
    }
    let chunk = tiles.len().div_ceil(threads);
    std::thread::scope(|s| {
        for part in tiles.chunks_mut(chunk) {
            s.spawn(move || build(part));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Checker, View, checker_uniform, sharp_pixels};

    #[test]
    fn checker_covers_the_image_rect_and_anchors_at_its_corner() {
        let c = Checker { light: [0.1; 3], dark: [0.05; 3], size: 16.0 };
        let v = View { center: [50.0, 25.0], zoom: 2.0, size: [400.0, 300.0] };
        let u = checker_uniform(&c, [100, 50], &v);
        assert_eq!(u.rect, [100.0, 100.0, 300.0, 200.0]);
        assert_eq!(u.screen, [400.0, 300.0]);
        assert_eq!((u.light[3], u.dark[3]), (1.0, 1.0));
        // A zero size would divide by zero in the shader.
        assert_eq!(checker_uniform(&Checker { size: 0.0, ..c }, [100, 50], &v).size, 1.0);
    }

    #[test]
    fn nearest_from_100_percent_up() {
        assert!(!sharp_pixels(0.5));
        assert!(!sharp_pixels(0.999));
        assert!(sharp_pixels(1.0));
        assert!(sharp_pixels(8.0));
    }
}
