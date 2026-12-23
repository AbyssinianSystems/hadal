// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`Kernels`] on a GPU, the one `raster-engine` has open.
//!
//! Each function only notes down what to do. The work goes to the GPU together when someone asks for
//! finished tiles, which are copied back: the layer engine keeps written tiles in main memory.

use crate::formulas;
use crate::kernels::{At, Kernels, Part, Reload, Sample, Stamp, Style, Tip};
use raster_engine::{Depth, Lost, TILE};
use std::collections::HashMap;
use std::sync::Arc;

/// The entry points of `kernels.wgsl`.
#[derive(Clone, Copy, Debug)]
enum Kernel {
    Start,
    Stamp,
    PickUp,
    Reload,
    Finish,
    FinishMask,
}

const KERNELS: [(Kernel, &str); 6] = [
    (Kernel::Start, "start"),
    (Kernel::Stamp, "stamp"),
    (Kernel::PickUp, "pick_up"),
    (Kernel::Reload, "reload"),
    (Kernel::Finish, "finish"),
    (Kernel::FinishMask, "finish_mask"),
];

/// `Params` in `kernels.wgsl`, padded to the distance a GPU may ask for between two of them.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    rect: [i32; 4],
    tips: [u32; 4],
    style: [u32; 4],
    range: [u32; 4],
    paint: [f32; 4],
    keep: [f32; 4],
    padding: [[u32; 4]; 10],
}

/// `Lane` in `kernels.wgsl`.
const LANE_BYTES: u64 = 64;
/// A tile being painted: four `f32` for each pixel.
const TILE_BYTES: u64 = (TILE * TILE) as u64 * 16;
/// Tiles copied back together.
const TILES_BACK: usize = 32;
/// So that no single piece of work keeps the GPU for long: the screen waits for it too.
const STAMPS_AT_ONCE: usize = 256;
const MAX_NOTED: usize = 2048;

fn source() -> String {
    [include_str!("kernels.wgsl"), formulas::WGSL].concat()
}

/// A GPU with the brush kernels compiled for it: that takes a while, so make one and keep it.
pub struct Gpu {
    gpu: Arc<raster_engine::gpu::Gpu>,
    bindings: wgpu::BindGroupLayout,
    pipelines: [wgpu::ComputePipeline; KERNELS.len()],
}

impl Gpu {
    pub fn new(gpu: Arc<raster_engine::gpu::Gpu>) -> Result<Arc<Gpu>, Lost> {
        let device = gpu.device();
        let most = device.limits().max_storage_buffers_per_shader_stage;
        if most < 4 {
            return Err(Lost(format!("brushes need 4 storage buffers in a kernel, this GPU has {most}")));
        }
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("brush-engine kernels"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let buffer = |binding, ty, sized: Option<u64>| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: sized.is_some(),
                min_binding_size: sized.and_then(wgpu::BufferSize::new),
            },
            count: None,
        };
        let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
        let bindings = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                buffer(0, wgpu::BufferBindingType::Uniform, Some(size_of::<Params>() as u64)),
                buffer(1, storage(false), None),
                buffer(2, storage(true), None),
                buffer(3, storage(true), None),
                buffer(4, storage(false), None),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&bindings],
            push_constant_ranges: &[],
        });
        let pipelines = KERNELS.map(|(_, name)| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        gpu.state()?;
        Ok(Arc::new(Gpu { gpu, bindings, pipelines }))
    }

    /// Whether its kernels are for `gpu`.
    pub fn is_on(&self, gpu: &Arc<raster_engine::gpu::Gpu>) -> bool {
        Arc::ptr_eq(&self.gpu, gpu)
    }

    fn buffer(&self, bytes: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let usage = usage | wgpu::BufferUsages::COPY_DST;
        // A kernel's array needs room for one of what it holds, the largest being a stamp.
        let size = bytes.next_multiple_of(4).max(256);
        self.gpu.device().create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false })
    }

    /// `bytes`, whose length is a multiple of 4.
    fn filled(&self, bytes: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let buffer = self.buffer(bytes.len() as u64, usage);
        self.gpu.queue().write_buffer(&buffer, 0, bytes);
        buffer
    }
}

struct Tile {
    before: wgpu::Buffer,
    px: wgpu::Buffer,
}

/// What is bound as the kernels' second buffer.
enum Reads {
    Nothing,
    Stamps,
    Samples,
    Before(At),
}

fn whole(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource: buffer.as_entire_binding() }
}

struct Dispatch {
    kernel: Kernel,
    tile: Option<At>,
    reads: Reads,
    groups: (u32, u32),
}

/// Work not yet sent.
#[derive(Default)]
struct Noted {
    params: Vec<Params>,
    dispatches: Vec<Dispatch>,
    stamps: Vec<Stamp>,
    samples: Vec<Sample>,
}

pub struct Canvas {
    gpu: Arc<Gpu>,
    style: Style,
    images: wgpu::Buffer,
    lanes: wgpu::Buffer,
    lane_bytes: u64,
    nothing: wgpu::Buffer,
    tiles: HashMap<At, Tile>,
    noted: Noted,
}

const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE;

impl Canvas {
    pub fn new(gpu: Arc<Gpu>, style: Style, mut images: Vec<u8>, lanes: usize) -> Canvas {
        images.resize(images.len().next_multiple_of(4), 0);
        let lane_bytes = lanes as u64 * LANE_BYTES;
        Canvas {
            images: gpu.filled(&images, STORAGE),
            // New buffers are all zeros.
            lanes: gpu.buffer(lane_bytes, STORAGE),
            lane_bytes,
            nothing: gpu.buffer(0, STORAGE),
            gpu,
            style,
            tiles: HashMap::new(),
            noted: Noted::default(),
        }
    }

    /// The parts of the settings that a stroke does not change.
    fn params(&self, lane: u32) -> Params {
        let s = &self.style;
        let tip = |t: Tip| match t {
            Tip::Round => 1,
            Tip::Image => 2,
        };
        let (second, join) = s.second.map_or((0, 0), |(t, join)| (tip(t), join as u32 + 1));
        let flags = [s.wet, s.pigment, s.mask].iter().rev().fold(0, |all, flag| all << 1 | u32::from(*flag));
        let edge = TILE as i32;
        Params {
            rect: [0, 0, edge, edge],
            tips: [tip(s.tip), second, join, s.grain.map_or(0, |join| join as u32 + 1)],
            style: [s.depth as u32, s.mode as u32, flags, lane],
            ..Params::default()
        }
    }

    fn note(&mut self, kernel: Kernel, tile: Option<At>, reads: Reads, params: Params, groups: (u32, u32)) {
        self.noted.params.push(params);
        self.noted.dispatches.push(Dispatch { kernel, tile, reads, groups });
    }

    fn start(&mut self, at: At) {
        self.note(Kernel::Start, Some(at), Reads::Before(at), self.params(0), (TILE / 8, TILE / 8));
    }

    /// Sends the work if there is much of it.
    fn relieve(&mut self) {
        if self.noted.dispatches.len() >= MAX_NOTED {
            self.send(None);
        }
    }

    /// Sends the work so far, whose results go to the first of `results`, and then to the second.
    fn send(&mut self, results: Option<(&wgpu::Buffer, &wgpu::Buffer)>) -> Option<wgpu::SubmissionIndex> {
        let noted = std::mem::take(&mut self.noted);
        if noted.dispatches.is_empty() {
            return None;
        }
        let (gpu, device) = (&self.gpu, self.gpu.gpu.device());
        let params = gpu.filled(bytemuck::cast_slice(&noted.params), wgpu::BufferUsages::UNIFORM);
        let stamps = gpu.filled(bytemuck::cast_slice(&noted.stamps), STORAGE);
        let samples = gpu.filled(bytemuck::cast_slice(&noted.samples), STORAGE);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            // wgpu has each dispatch wait for the ones it reads from.
            let mut pass = encoder.begin_compute_pass(&Default::default());
            for (i, d) in noted.dispatches.iter().enumerate() {
                let first = wgpu::BufferBinding { buffer: &params, offset: 0, size: wgpu::BufferSize::new(size_of::<Params>() as u64) };
                let reads = match d.reads {
                    // A buffer that a kernel may write cannot be one it reads, so not `nothing`.
                    Reads::Nothing => &self.images,
                    Reads::Stamps => &stamps,
                    Reads::Samples => &samples,
                    Reads::Before(at) => &self.tiles[&at].before,
                };
                let last = match (d.kernel, results) {
                    (Kernel::Finish | Kernel::FinishMask, Some((result, _))) => result,
                    _ => &self.lanes,
                };
                let tile = d.tile.map_or(&self.nothing, |at| &self.tiles[&at].px);
                let entries = [
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(first) },
                    whole(1, tile),
                    whole(2, reads),
                    whole(3, &self.images),
                    whole(4, last),
                ];
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &gpu.bindings, entries: &entries });
                pass.set_pipeline(&gpu.pipelines[d.kernel as usize]);
                pass.set_bind_group(0, &group, &[(i * size_of::<Params>()) as u32]);
                pass.dispatch_workgroups(d.groups.0, d.groups.1, 1);
            }
        }
        if let Some((from, to)) = results {
            encoder.copy_buffer_to_buffer(from, 0, to, 0, to.size());
        }
        Some(gpu.gpu.queue().submit([encoder.finish()]))
    }

    /// Up to [`TILES_BACK`] tiles.
    fn fetch(&mut self, tiles: &[(At, Part)], out: &mut Vec<Vec<u8>>) -> Result<(), Lost> {
        let words = (TILE * TILE) as usize * if self.style.mask { 1 } else { 4 } * self.style.depth.sample_bytes() / 4;
        let bytes = (tiles.len() * words * 4) as u64;
        let result = self.gpu.buffer(bytes, STORAGE | wgpu::BufferUsages::COPY_SRC);
        let back = self.gpu.buffer(bytes, wgpu::BufferUsages::MAP_READ);
        for (i, (at, _)) in tiles.iter().enumerate() {
            let params = Params { range: [0, 0, (i * words) as u32, 0], ..self.params(0) };
            let (kernel, rows) = if self.style.mask { (Kernel::FinishMask, words as u32 / TILE) } else { (Kernel::Finish, TILE) };
            self.note(kernel, Some(*at), Reads::Before(*at), params, (TILE / 8, rows / 8));
        }
        let sent = self.send(Some((&result, &back)));
        let gpu = &self.gpu.gpu;
        gpu.state()?;
        let lost = |e: &dyn std::fmt::Display| gpu.state().err().unwrap_or_else(|| Lost(e.to_string()));
        let part = back.slice(..);
        let (done, wait) = std::sync::mpsc::channel();
        part.map_async(wgpu::MapMode::Read, move |result| drop(done.send(result)));
        gpu.device().poll(wgpu::PollType::Wait { submission_index: sent, timeout: None }).map_err(|e| lost(&e))?;
        // Another thread's poll may be the one that calls back.
        wait.recv().map_err(|e| lost(&e))?.map_err(|e| lost(&e))?;
        out.extend(part.get_mapped_range()[..bytes as usize].chunks_exact(words * 4).map(<[u8]>::to_vec));
        gpu.state()
    }
}

impl Kernels for Canvas {
    fn open(&mut self, at: At, before: Box<[u8]>) {
        let tile = Tile { before: self.gpu.filled(&before, STORAGE), px: self.gpu.buffer(TILE_BYTES, STORAGE) };
        self.tiles.insert(at, tile);
        self.start(at);
        self.relieve();
    }

    fn restart(&mut self) {
        // What was noted was for the old start.
        self.send(None);
        self.lanes = self.gpu.buffer(self.lane_bytes, STORAGE);
        for at in self.tiles.keys().copied().collect::<Vec<_>>() {
            self.start(at);
        }
    }

    fn stamp(&mut self, work: &[(At, Vec<Stamp>)], lane: u32) {
        for (at, stamps) in work {
            for some in stamps.chunks(STAMPS_AT_ONCE) {
                let Some(part) = some.iter().map(Stamp::part).reduce(Part::hull) else { continue };
                let range = [self.noted.stamps.len() as u32, some.len() as u32, 0, 0];
                self.noted.stamps.extend(some);
                let rect = [part.x0, part.y0, part.x1, part.y1].map(|v| v as i32);
                let params = Params { rect, range, ..self.params(lane) };
                let groups = ((part.x1 - part.x0).div_ceil(8), (part.y1 - part.y0).div_ceil(8));
                self.note(Kernel::Stamp, Some(*at), Reads::Stamps, params, groups);
                self.relieve();
            }
        }
    }

    fn pick_up(&mut self, lane: u32, from: &[(At, Vec<Sample>)]) {
        for (at, samples) in from {
            let range = [self.noted.samples.len() as u32, samples.len() as u32, 0, 0];
            self.noted.samples.extend(samples);
            let params = Params { range, ..self.params(lane) };
            self.note(Kernel::PickUp, Some(*at), Reads::Samples, params, (1, 1));
        }
    }

    fn reload(&mut self, with: Reload) {
        let [r, g, b] = with.color;
        let params = Params { paint: [r, g, b, with.own], keep: [with.keep, 0.0, 0.0, 0.0], ..self.params(with.lane) };
        self.note(Kernel::Reload, None, Reads::Nothing, params, (1, 1));
        self.relieve();
    }

    fn finish(&mut self, tiles: &[(At, Part)]) -> Result<Vec<Vec<u8>>, Lost> {
        let mut out = Vec::with_capacity(tiles.len());
        for some in tiles.chunks(TILES_BACK) {
            self.fetch(some, &mut out)?;
        }
        self.gpu.gpu.state()?;
        Ok(out)
    }
}

const _: () = assert!(Depth::U8 as u32 == 0 && Depth::U16 as u32 == 1);

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs no GPU: the compiler that wgpu uses reads and checks the whole text.
    #[test]
    fn the_kernels_are_valid_wgsl() {
        let source = source();
        let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        let (flags, capabilities) = (wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::empty());
        let checked = wgpu::naga::valid::Validator::new(flags, capabilities).validate(&module);
        checked.unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        let mut entries: Vec<&str> = module.entry_points.iter().map(|e| &e.name[..]).collect();
        let mut kernels = KERNELS.map(|(_, name)| name);
        entries.sort_unstable();
        kernels.sort_unstable();
        assert_eq!(entries, kernels);
        assert!(KERNELS.iter().enumerate().all(|(i, (k, _))| *k as usize == i));
        let stamp = module.types.iter().find(|(_, t)| t.name.as_deref() == Some("Stamp")).unwrap().1;
        assert!(matches!(stamp.inner, wgpu::naga::TypeInner::Struct { span, .. } if span as usize == size_of::<Stamp>()));
    }
}
