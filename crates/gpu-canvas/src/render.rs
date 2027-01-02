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
//! Several canvases draw in one screen frame through one renderer: `prepare` each, then `draw`
//! each, told apart by [`CanvasId`]. They share the pipelines, the atlas and the upload budget.
//! Tiles belong to an image, so two canvases on one image upload them once. Only what `draw`
//! reads (the offscreen texture and the origin) exists per canvas; the rest is written, used and
//! submitted inside one `prepare`.
//!
//! Sampling: bilinear below 100% zoom, nearest at 100% and above ([`sharp_pixels`]), so each
//! image pixel shows as a sharp square when magnified, as in other raster editors.

use crate::cache::{FramePlan, TileCache, UploadBudget};
use crate::lines;
pub use crate::lines::{LineStyle, Lines};
use crate::pyramid::{GUTTER_BYTES, Pyramid, TILE, TileKey};
use crate::view::View;
use bytemuck::{Pod, Zeroable};
use cpu_pool::{Cancel, Pool, Priority};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, mpsc};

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

/// Tells the canvases of one renderer apart: one id per viewport on screen, the same from frame
/// to frame, and used once per screen frame. The caller picks the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CanvasId(pub u64);

/// What one canvas shows this frame, for [`CanvasRenderer::prepare`].
#[derive(Clone, Copy)]
pub struct CanvasFrame<'a> {
    pub canvas: CanvasId,
    pub pyramid: &'a Pyramid,
    /// Identifies the pyramid. Canvases that show the same id share its tiles, and an id that
    /// left the screen finds those still cached when it returns, so never reuse one for another
    /// pyramid. Edits are announced with [`CanvasRenderer::invalidate_changed`].
    pub image: u64,
    /// In physical pixels; its size is the canvas size.
    pub view: View,
    /// The colour outside the image, as linear RGBA.
    pub surround: [f64; 4],
}

/// Per-canvas numbers for benchmarks, from one `prepare`.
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
    /// `max_tiles` when earlier upload frames ran over its time target, or when other canvases
    /// were waiting for tiles too and got their share.
    pub upload_budget: usize,
    /// Background rebuilds that failed (the worker panicked) since this renderer was made.
    /// Their tiles stay stale and are tried again after [`REBUILD_RETRY`].
    pub rebuild_failures: usize,
}

/// How long the renderer waits after a failed background rebuild before it starts another. A
/// rebuild that fails every time then costs one attempt per interval, not one per frame.
pub const REBUILD_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// A background rebuild from `snap`, known to its image's state by `serial`: `warm` are tiles to
/// build mips for (no slot yet), `tiles` are resident tiles to rebuild and premultiply for their slots.
struct Job {
    serial: u64,
    /// Shared with the renderer, which takes finished mips from it on every frame.
    snap: Arc<Pyramid>,
    /// The snapshot of the job this one replaces. That one has ended by the time this one runs,
    /// so everything it built, up to its last unit, carries over.
    before: Option<Arc<Pyramid>>,
    priority: Priority,
    cancel: Cancel,
    warm: Vec<TileKey>,
    tiles: Vec<(u32, TileKey)>,
    /// Makes the worker panic instead of building ([`CanvasRenderer::fail_next_rebuild`]).
    fail: bool,
}

/// A finished rebuild: premultiplied gutter tiles ready for [`CanvasRenderer::stage`].
struct Done {
    tiles: Vec<(u32, TileKey, Vec<u8>)>,
    ms: f64,
}

/// What the worker sends back for each job.
enum Outcome {
    Built(Done),
    /// The job panicked. The panic hook of the program, if any, has reported it.
    Failed,
}

/// One worker thread that rebuilds mips and gutters off the thread calling `prepare`. It takes
/// jobs in the order they were sent, hands each to the process's CPU pool and waits. It stops
/// when the renderer drops its sender. A job that panics is caught and answered with
/// [`Outcome::Failed`], so the worker outlives it.
struct Rebuilder {
    jobs: mpsc::Sender<Job>,
    /// Outcomes with their job's serial. In a mutex only so the renderer is `Sync` (iced requires
    /// it); always reached through `&mut`, so never contended.
    done: Mutex<mpsc::Receiver<(u64, Outcome)>>,
}

impl Rebuilder {
    fn spawn() -> Rebuilder {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel();
        std::thread::Builder::new()
            .name("gpu-canvas mip rebuild".into())
            .spawn(move || {
                for job in rx {
                    let serial = job.serial;
                    // The job owns everything it touches, so nothing half-built outlives a panic.
                    let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(job))) {
                        Ok(done) => Outcome::Built(done),
                        Err(_) => Outcome::Failed,
                    };
                    if tx.send((serial, outcome)).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn rebuild thread");
        Rebuilder { jobs, done: Mutex::new(done) }
    }
}

/// What the renderer keeps per image, for as long as a canvas shows it or it has cached tiles.
struct ImageState {
    /// The generation whose edits [`CanvasRenderer::invalidate_changed`] has marked.
    marked: u64,
    /// The background job in flight, if any: one at a time per image.
    job: Option<InFlight>,
    /// The slot tiles of that job (it may have only `warm` tiles).
    busy: Vec<(u32, TileKey)>,
    /// The job's outcome, once taken off the worker's channel. It waits here for the next frame
    /// that shows this image, whichever canvas prepares first.
    ready: Option<Outcome>,
    /// Set by a failed job: no new job starts before this time.
    retry_at: Option<std::time::Instant>,
}

/// The renderer's side of a job the worker has or will get. Dropping it cancels the job.
struct InFlight {
    serial: u64,
    priority: Priority,
    /// The tiles it builds mips for, slot tiles aside.
    warm: Vec<TileKey>,
    snap: Arc<Pyramid>,
    cancel: Cancel,
}

impl InFlight {
    /// Whether to replace this job with one for what the canvas on this frame wants: `visible`
    /// tiles without mips, and `edited` if slots on screen wait for a rebuild. True when it lacks
    /// some of those, or still works on tiles that nothing shows any more. `shared` says other
    /// canvases show the image too, so tiles this one does not want may be theirs.
    fn outdated(&self, pyr: &Pyramid, visible: &[TileKey], edited: bool, shared: bool) -> bool {
        let lacks = edited || visible.iter().any(|k| !self.warm.contains(k));
        let off_screen = || self.priority == Priority::High && self.warm.iter().any(|k| !visible.contains(k) && !pyr.gutter_ready(*k));
        lacks || (!shared && off_screen())
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl ImageState {
    fn new(generation: u64) -> ImageState {
        ImageState { marked: generation, job: None, busy: vec![], ready: None, retry_at: None }
    }

    /// No job may start now: the one in flight rebuilds slots on screen, or the last one failed
    /// too recently. A job with slot tiles always runs to its end. Its tiles count as clean in
    /// the cache, and an edit on every frame would otherwise cancel it on every frame.
    fn held(&self) -> bool {
        !self.busy.is_empty() || self.retry_at.is_some_and(|t| std::time::Instant::now() < t)
    }
}

/// Hands an outcome to the image that waits for it. One no image waits for (its image left the
/// screen, or another job replaced it) is dropped.
fn deliver(images: &mut HashMap<u64, ImageState>, serial: u64, outcome: Outcome) {
    if let Some(i) = images.values_mut().find(|i| i.job.as_ref().is_some_and(|j| j.serial == serial)) {
        i.ready = Some(outcome);
    }
}

/// The worker is gone: every job before serial `before` it had not answered is lost, which is a
/// failure.
fn fail_unanswered(images: &mut HashMap<u64, ImageState>, before: u64) {
    for i in images.values_mut().filter(|i| i.job.as_ref().is_some_and(|j| j.serial < before) && i.ready.is_none()) {
        i.ready = Some(Outcome::Failed);
    }
}

/// What the renderer keeps per canvas: what `draw` reads, as it runs after every `prepare`.
struct CanvasState {
    /// Linear-light canvas, rebuilt when the canvas size changes.
    target: wgpu::Texture,
    blit_uniform: wgpu::Buffer,
    blit_bind: wgpu::BindGroup,
    image: u64,
    /// The screen frame it was last prepared in ([`CanvasRenderer::frame`]).
    seen: u64,
    /// It still wanted tiles after its last `prepare`.
    waiting: bool,
    /// Drawn over it ([`CanvasRenderer::set_lines`]). `None` until it gets some.
    lines: Option<lines::State>,
}

/// Runs one job for the worker thread, on the process's CPU pool.
fn build(job: Job) -> Done {
    assert!(!job.fail, "rebuild failure requested (CanvasRenderer::fail_next_rebuild)");
    let t = std::time::Instant::now();
    let (pool, snap) = (Pool::shared(), &job.snap);
    if let Some(before) = &job.before {
        snap.adopt(before);
    }
    let mut keys: Vec<TileKey> = job.tiles.iter().map(|&(_, k)| k).collect();
    keys.extend(&job.warm);
    if !snap.build_gutters(&keys, job.priority, &job.cancel) {
        return Done { tiles: vec![], ms: t.elapsed().as_secs_f64() * 1000.0 };
    }
    let built: Vec<OnceLock<Vec<u8>>> = job.tiles.iter().map(|_| OnceLock::new()).collect();
    pool.run(job.priority, built.len(), |i| {
        let mut px = snap.tile_with_gutter(job.tiles[i].1);
        crate::pyramid::premultiply_srgb(&mut px);
        let _ = built[i].set(px);
    });
    let tiles = job.tiles.iter().zip(built).map(|(&(slot, k), px)| (slot, k, px.into_inner().expect("every tile was built"))).collect();
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    Done { tiles, ms }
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
    lines: lines::Pipeline,
    canvases: HashMap<CanvasId, CanvasState>,
    /// The images those canvases show and those that still have cached tiles, by the caller's id.
    images: HashMap<u64, ImageState>,
    /// Counts screen frames: a new one starts when a canvas is prepared a second time.
    frame: u64,
    /// 1.0 when `draw` must encode to sRGB in the shader (non-sRGB target).
    encode: f32,
    /// Numbers of the last `prepare`, for whichever canvas that was.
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
    /// Serial of the last job sent to it.
    last_job: u64,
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
            lines: lines::Pipeline::new(device, target_format),
            canvases: HashMap::new(),
            images: HashMap::new(),
            frame: 0,
            encode,
            last: FrameInfo::default(),
            sharp: true,
            checker: None,
            checker_pipeline,
            checker_uniform,
            checker_bind,
            rebuilder: None,
            last_job: 0,
            rebuild_failures: 0,
            rebuild_retry: REBUILD_RETRY,
            fail_next_rebuild: false,
        }
    }

    /// Uploads tiles for one canvas and renders it into its linear intermediate. Submits its own
    /// command buffer, so it runs before the caller's pass that later calls `draw`.
    ///
    /// Prepare every canvas on screen once per screen frame, in any order. One left out for two
    /// frames in a row counts as gone: its texture is dropped, and its image's tiles, unless
    /// another canvas shows them, stay only until other images need the slots.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, show: &CanvasFrame) {
        let &CanvasFrame { canvas, pyramid: pyr, image, ref view, surround } = show;
        let w = (view.size[0].round() as u32).max(1);
        let h = (view.size[1].round() as u32).max(1);
        if self.canvases.get(&canvas).is_some_and(|c| c.seen == self.frame) {
            self.next_frame();
        }
        self.images.entry(image).or_insert_with(|| ImageState::new(pyr.generation));
        self.ensure_canvas(device, canvas, image, [w, h]);
        let t = std::time::Instant::now();
        // The copies into the atlas go first in the same command buffer as the pass that samples it.
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas linear pass") });
        let finished = self.finish_rebuild(device, queue, &mut encoder, pyr, image);
        // Canvases waiting for tiles share the budget evenly, so one that pans all the time does
        // not keep the others coarse. One that has all its tiles takes no share.
        let sharing = 1 + self.canvases.iter().filter(|(id, c)| **id != canvas && c.waiting).count();
        self.cache.upload_budget = self.uploads.tiles().div_ceil(sharing);
        self.cache.canvases = self.canvases.len();
        let plan = self.cache.plan(image, pyr, view);
        self.upload(device, queue, &mut encoder, pyr, image, &plan, sharing);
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

        let shown = self.canvases.get_mut(&canvas).expect("canvas state made above");
        shown.waiting = self.last.stale + plan.deferred > 0;
        let view_tex = shown.target.create_view(&wgpu::TextureViewDescriptor::default());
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
    /// them; until then they draw with their old pixels. `pyr` must be the pyramid of `image`,
    /// already holding the new pixels. Returns how many slots were
    /// marked.
    pub fn invalidate(&mut self, image: u64, pyr: &Pyramid, rect: [u32; 4]) -> usize {
        self.cache.invalidate(image, &pyr.dirty_tiles(rect))
    }

    /// [`CanvasRenderer::invalidate`] for a caller that has the edited pyramid but not the rects:
    /// marks every resident tile written since the last call, by the generation each tile
    /// records. So edits that landed between two frames are all covered. Call it before `prepare`
    /// with the same image; for one that no canvas shows yet it does nothing, as `prepare` starts
    /// that one afresh. Returns how many slots were marked.
    pub fn invalidate_changed(&mut self, image: u64, pyr: &Pyramid) -> usize {
        let Some(state) = self.images.get_mut(&image).filter(|i| i.marked != pyr.generation) else { return 0 };
        let since = std::mem::replace(&mut state.marked, pyr.generation);
        self.cache.invalidate_since(image, pyr, since)
    }

    /// Where `draw` places `canvas` inside the caller's target, in physical pixels. Call it after
    /// the canvas's `prepare`.
    pub fn set_origin(&self, queue: &wgpu::Queue, canvas: CanvasId, origin: [f32; 2]) {
        let Some(c) = self.canvases.get(&canvas) else { return };
        queue.write_buffer(&c.blit_uniform, 0, bytemuck::cast_slice(&[origin[0], origin[1], self.encode, 0.0]));
    }

    /// The lines `draw` puts over `canvas`, one list after the other, until the next call. `view` is the one it was
    /// prepared with. Call it after the canvas's `prepare`, and again when the view changes.
    pub fn set_lines(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        canvas: CanvasId,
        view: &View,
        style: &LineStyle,
        all: &[Lines],
    ) {
        let Some(c) = self.canvases.get_mut(&canvas) else { return };
        let state = c.lines.get_or_insert_with(|| self.lines.state(device));
        self.lines.set(device, queue, state, view, style, all);
    }

    /// Copies `canvas` into the caller's pass, 1:1, encoding to the target format, and draws its lines. The pass's
    /// viewport and scissor should cover the canvas; `set_origin` gives its top-left corner.
    pub fn draw(&self, canvas: CanvasId, pass: &mut wgpu::RenderPass<'_>) {
        let Some(c) = self.canvases.get(&canvas) else { return };
        pass.set_pipeline(&self.blit_pipeline);
        pass.set_bind_group(0, &c.blit_bind, &[]);
        pass.draw(0..3, 0..1);
        if let Some(lines) = &c.lines {
            self.lines.draw(lines, pass);
        }
    }

    /// Starts a new screen frame and drops what is no longer shown. A canvas goes after missing
    /// two frames, not one: when canvases come and go or change order, a frame counted here can
    /// start partway through a real one and look one canvas short.
    fn next_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.canvases.retain(|_, c| c.seen + 2 >= frame);
        let canvases = &self.canvases;
        let cache = &mut self.cache;
        self.images.retain(|&id, state| {
            if canvases.values().any(|c| c.image == id) {
                return true;
            }
            cache.unpin(id);
            // A finished job holds a copy of the pyramid: do not keep that for an image that may
            // never return. Its tiles are still old, so they are marked again.
            if state.job.take().is_some() {
                let keys: Vec<TileKey> = std::mem::take(&mut state.busy).into_iter().map(|(_, k)| k).collect();
                cache.invalidate(id, &keys);
                state.ready = None;
            }
            cache.has_image(id)
        });
    }

    /// The state of `canvas`, with a target of `size`, showing `image` in this frame.
    fn ensure_canvas(&mut self, device: &wgpu::Device, canvas: CanvasId, image: u64, size: [u32; 2]) {
        if let Some(c) = self.canvases.get_mut(&canvas)
            && [c.target.width(), c.target.height()] == size
        {
            c.image = image;
            c.seen = self.frame;
            return;
        }
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas linear target"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: INTERMEDIATE,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let old = self.canvases.remove(&canvas);
        let waiting = old.as_ref().is_some_and(|c| c.waiting);
        // The uniform outlives a resize, and with it the origin. So do the lines.
        let (uniform, lines) = old.map_or((None, None), |c| (Some(c.blit_uniform), c.lines));
        let blit_uniform = uniform.unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("canvas blit uniform"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let blit_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas blit bind"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: blit_uniform.as_entire_binding() },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&target.create_view(&wgpu::TextureViewDescriptor::default())),
                },
            ],
        });
        let state = CanvasState { target, blit_uniform, blit_bind, image, seen: self.frame, waiting, lines };
        self.canvases.insert(canvas, state);
    }

    /// Blocks until every background rebuild in flight has finished, or `timeout` passes. Each
    /// result is still uploaded by the next [`CanvasRenderer::prepare`] that shows its image.
    /// Returns false on a timeout. For tests and headless captures that need a settled frame
    /// without sleeping.
    #[doc(hidden)]
    pub fn wait_for_rebuild(&mut self, timeout: std::time::Duration) -> bool {
        let Some(rb) = &mut self.rebuilder else { return true };
        let done = rb.done.get_mut().expect("not poisoned");
        let start = std::time::Instant::now();
        while self.images.values().any(|i| i.job.is_some() && i.ready.is_none()) {
            match done.recv_timeout(timeout.saturating_sub(start.elapsed())) {
                Ok((serial, outcome)) => deliver(&mut self.images, serial, outcome),
                Err(mpsc::RecvTimeoutError::Timeout) => return false,
                Err(mpsc::RecvTimeoutError::Disconnected) => fail_unanswered(&mut self.images, u64::MAX),
            }
        }
        true
    }

    /// Makes the next background rebuild panic in the worker, and failed rebuilds retry after
    /// `retry` instead of [`REBUILD_RETRY`]. For tests of the failure path.
    #[doc(hidden)]
    pub fn fail_next_rebuild(&mut self, retry: std::time::Duration) {
        self.fail_next_rebuild = true;
        self.rebuild_retry = retry;
    }

    /// Uploads the finished background rebuild of `image`, if one is ready. A tile whose slot
    /// changed hands or whose pixels were written again since the snapshot is marked dirty again instead. Returns
    /// the tiles uploaded and the rebuild's wall time.
    fn finish_rebuild(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pyr: &Pyramid,
        image: u64,
    ) -> (usize, f64) {
        let Some(rb) = &mut self.rebuilder else { return (0, 0.0) };
        // Take everything the worker has finished: another image's outcome waits in its state.
        loop {
            match rb.done.get_mut().expect("not poisoned").try_recv() {
                Ok((serial, outcome)) => deliver(&mut self.images, serial, outcome),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    fail_unanswered(&mut self.images, u64::MAX);
                    break;
                }
            }
        }
        let state = self.images.get_mut(&image).expect("prepare made the image's state");
        // Mips show as they are built, not only once the whole job is done.
        if let Some(job) = &state.job {
            pyr.adopt(&job.snap);
        }
        let Some(outcome) = state.ready.take() else { return (0, 0.0) };
        let Some(job) = state.job.take() else { return (0, 0.0) };
        let busy = std::mem::take(&mut state.busy);
        let done = match outcome {
            Outcome::Built(d) => d,
            Outcome::Failed => {
                // The tiles keep their old pixels and count as stale again, so a later frame
                // retries them, but not before the wait is over: a job that always fails must
                // not run, and report a panic, every frame.
                state.retry_at = Some(std::time::Instant::now() + self.rebuild_retry);
                self.rebuild_failures += 1;
                let keys: Vec<TileKey> = busy.iter().map(|&(_, k)| k).collect();
                self.cache.invalidate(image, &keys);
                return (0, 0.0);
            }
        };
        let mut current = vec![];
        for (slot, k, px) in done.tiles {
            if !self.cache.holds(slot, image, k) {
                continue;
            }
            if pyr.unchanged_since(k, job.snap.generation) {
                current.push((slot, px));
            } else {
                self.cache.invalidate(image, &[k]);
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
    /// New tiles are planned only once their mips exist, so nothing here builds a mip. `sharing` is how many canvases split the
    /// upload budget this frame.
    #[allow(clippy::too_many_arguments)]
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pyr: &Pyramid,
        image: u64,
        plan: &FramePlan,
        sharing: usize,
    ) {
        let state = self.images.get_mut(&image).expect("prepare made the image's state");
        let mut background = vec![];
        let mut waiting = 0;
        let mut ready = vec![];
        for (&(slot, key), &in_place) in plan.uploads.iter().zip(&plan.in_place) {
            if in_place && !pyr.gutter_ready(key) {
                if !state.held() {
                    background.push((slot, key));
                } else {
                    // One rebuild at a time: try again next frame.
                    self.cache.invalidate(image, &[key]);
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
        // Only this part scales with the tile count, so only it sizes the next frames' budget. The
        // time target is for the whole screen frame: a share of the tiles gets a share of the time.
        self.uploads.record(uploaded * sharing, t.elapsed().as_secs_f64() * 1000.0 * sharing as f64);
        self.build_in_background(pyr, image, plan, background);
        self.last.unbuilt = plan.unbuilt.len();
        let rebuilding = self.images.get(&image).map_or(0, |i| i.busy.len());
        self.last.uploads = uploaded;
        self.last.reuploads = plan.reuploads.saturating_sub(plan.uploads.len() - uploaded);
        self.last.rebuilding = rebuilding;
        self.last.stale = plan.stale + waiting + rebuilding;
        self.last.rebuild_failures = self.rebuild_failures;
    }

    /// Sends the worker what this frame found missing, most urgent first: `edited` slots and
    /// visible tiles, else the root, else the ring around the view. A job in flight that no
    /// longer fits is replaced; what it built is kept. So no frame waits on a mip chain, and
    /// tiles that come on screen do not wait for ones that left it.
    fn build_in_background(&mut self, pyr: &Pyramid, image: u64, plan: &FramePlan, edited: Vec<(u32, TileKey)>) {
        let shared = self.canvases.values().filter(|c| c.image == image).count() > 1;
        let state = self.images.get_mut(&image).expect("prepare made the image's state");
        if state.held() {
            return;
        }
        let (visible, rest) = plan.unbuilt.split_at(plan.unbuilt_visible);
        if state.job.as_ref().is_some_and(|j| !j.outdated(pyr, visible, !edited.is_empty(), shared)) {
            return;
        }
        // Dropped at the end of this function, which cancels it.
        let old = state.job.take();
        let mut warm = visible.to_vec();
        if shared && let Some(old) = old.as_ref().filter(|j| j.priority == Priority::High) {
            // Another canvas may be waiting for these.
            warm.extend(old.warm.iter().filter(|k| !visible.contains(k) && !pyr.gutter_ready(**k)));
        }
        let priority = if !warm.is_empty() || !edited.is_empty() {
            Priority::High
        } else if !rest.is_empty() {
            warm = rest.to_vec();
            Priority::Normal
        } else if !plan.prefetch.is_empty() {
            warm = plan.prefetch.clone();
            Priority::Low
        } else {
            return;
        };
        self.last_job += 1;
        let (serial, snap, cancel) = (self.last_job, Arc::new(pyr.snapshot()), Pool::shared().cancel_token());
        let before = old.as_ref().map(|j| j.snap.clone());
        state.busy = edited.clone();
        state.retry_at = None;
        state.job = Some(InFlight { serial, priority, warm: warm.clone(), snap: snap.clone(), cancel: cancel.clone() });
        // The worker takes one job at a time, so other images' less urgent ones make way too.
        // Each ends early and is sent again by the next frame that shows its image.
        for (_, other) in self.images.iter().filter(|(id, _)| **id != image) {
            if let Some(job) = other.job.as_ref().filter(|j| j.priority > priority) {
                job.cancel.cancel();
            }
        }
        let fail = std::mem::take(&mut self.fail_next_rebuild);
        let job = Job { serial, snap, before, priority, cancel, warm, tiles: edited, fail };
        let rb = self.rebuilder.get_or_insert_with(Rebuilder::spawn);
        // A send fails only when the worker thread is gone: start another and hand it the job.
        // Other images' jobs went with the old one.
        if let Err(mpsc::SendError(job)) = rb.jobs.send(job) {
            *rb = Rebuilder::spawn();
            rb.jobs.send(job).expect("a rebuild worker that has just started");
            fail_unanswered(&mut self.images, serial);
        }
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
/// shared with the CPU pool when there are enough tiles to pay for waking it. The calling thread
/// works too, so a frame never waits for a worker that is busy elsewhere. Full 32-tile upload
/// frames were the slowest frames of a cold pan once mips stopped blocking (`pan_bench`).
///
/// Each part builds in one ordinary buffer of its own and copies the result over: staging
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
    // Under 0.1 ms a tile: below 8 tiles waking a worker costs more than it saves.
    const PART: usize = 4;
    if tiles.len() < 2 * PART {
        return build(&mut tiles);
    }
    Pool::shared().for_each(Priority::Frame, tiles.chunks_mut(PART), build);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_replaced_when_it_no_longer_fits_the_view() {
        let pyr = Pyramid::from_rgba8(4096, 4096, &vec![128u8; 4096 * 4096 * 4]);
        let key = |x| TileKey { level: 1, x, y: 0 };
        let job = |priority, warm: &[TileKey]| InFlight {
            serial: 1,
            priority,
            warm: warm.to_vec(),
            snap: Arc::new(pyr.snapshot()),
            cancel: Pool::shared().cancel_token(),
        };
        let visible = job(Priority::High, &[key(0), key(4)]);
        assert!(!visible.outdated(&pyr, &[key(0), key(4)], false, false), "still what is wanted");
        assert!(visible.outdated(&pyr, &[key(0), key(4), key(7)], false, false), "a new tile came into view");
        assert!(visible.outdated(&pyr, &[key(0)], false, false), "a tile it works on left the view");
        assert!(!visible.outdated(&pyr, &[key(0)], false, true), "it may be another canvas's");
        assert!(visible.outdated(&pyr, &[key(0), key(4)], true, false), "slots on screen were edited");
        pyr.build_gutters(&[key(4)], Priority::High, &Pool::shared().cancel_token());
        assert!(!visible.outdated(&pyr, &[key(0)], false, false), "a tile it has finished does not count");

        let ring = job(Priority::Low, &[key(6)]);
        assert!(!ring.outdated(&pyr, &[], false, false), "nothing on screen waits");
        assert!(ring.outdated(&pyr, &[key(0)], false, false));
        let cancel = ring.cancel.clone();
        drop(ring);
        assert!(cancel.cancelled(), "a job nobody waits for stops");
    }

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
