// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Documents on a GPU, through wgpu.
//!
//! The same steps run as on the CPU (`render.rs`), but each kernel here only notes down what to do. A
//! tile's work goes to the GPU together, and the finished tile is copied back.

mod kernels;
mod memory;

pub use kernels::Recorder;

use crate::{BlendMode, Content, Depth, Document, Layer, Lost, Op, PlaneId, TILE, blend, formulas};
use kernels::Kernel;
use memory::Pool;
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Discrete,
    Integrated,
    /// Virtual or unknown.
    Other,
    /// A driver that computes on the CPU: for tests.
    Software,
}

/// A GPU of this machine.
#[derive(Clone, Debug)]
pub struct Adapter {
    pub name: String,
    pub kind: Kind,
    /// PCI ids, 0 where there are none.
    pub vendor: u32,
    pub device: u32,
    /// Counts the ones with the same two ids, in the system's order.
    pub nth: u32,
    /// The driver, its version, and the graphics API it is used through.
    pub driver: String,
    wgpu: wgpu::Adapter,
}

fn instance() -> wgpu::Instance {
    wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        // No validation layers: they are the developer's tools, not always there, and slow.
        flags: wgpu::InstanceFlags::empty(),
        ..Default::default()
    })
}

/// The GPUs that can run the engine, the likely fastest first, each once.
pub fn adapters() -> Vec<Adapter> {
    use wgpu::{Backend, Backends};
    // The system unloads the drivers with the last instance, and NVIDIA's for Linux loads only about 20
    // times in one process. So one instance is never dropped.
    static KEEPS_DRIVERS_LOADED: OnceLock<wgpu::Instance> = OnceLock::new();
    KEEPS_DRIVERS_LOADED.get_or_init(instance);
    // Not that one: an instance may go on listing the GPUs that were there when it was made.
    let instance = instance();
    let mut found: Vec<Adapter> = vec![];
    // Windows shows a GPU through both.
    for backends in [Backends::METAL | Backends::VULKAN, Backends::DX12] {
        let mut more: Vec<Adapter> = vec![];
        for wgpu in instance.enumerate_adapters(backends) {
            let (info, limits) = (wgpu.get_info(), wgpu.limits());
            let computes = wgpu.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS);
            if !computes || limits.max_storage_buffers_per_shader_stage < 3 || limits.max_uniform_buffer_binding_size < 512 {
                continue;
            }
            let same = |a: &&Adapter| (a.vendor, a.device) == (info.vendor, info.device);
            let api = match info.backend {
                Backend::Metal => "Metal",
                Backend::Vulkan => "Vulkan",
                _ => "DirectX 12",
            };
            more.push(Adapter {
                name: info.name,
                kind: match info.device_type {
                    wgpu::DeviceType::DiscreteGpu => Kind::Discrete,
                    wgpu::DeviceType::IntegratedGpu => Kind::Integrated,
                    wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => Kind::Other,
                    wgpu::DeviceType::Cpu => Kind::Software,
                },
                vendor: info.vendor,
                device: info.device,
                nth: more.iter().filter(same).count() as u32,
                driver: [&info.driver, &info.driver_info, api]
                    .map(|s| s.trim())
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", "),
                wgpu,
            });
        }
        more.retain(|a| !found.iter().any(|f| (f.vendor, f.device, f.nth) == (a.vendor, a.device, a.nth)));
        found.extend(more);
    }
    found.sort_by_key(|a| a.kind);
    found
}

/// A GPU that is ready for documents.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    module: wgpu::ShaderModule,
    bindings: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    /// Made when first used.
    pipelines: [OnceLock<wgpu::ComputePipeline>; Kernel::ALL.len()],
    pool: Arc<Pool>,
    /// The first thing that went wrong.
    failed: Arc<OnceLock<String>>,
}

impl std::fmt::Debug for Gpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gpu").field("failed", &self.failed).finish_non_exhaustive()
    }
}

impl Gpu {
    /// Starts it, and checks that it composites a small document as the CPU does.
    pub fn open(adapter: &Adapter) -> Result<Arc<Gpu>, String> {
        let (device, queue) = pollster::block_on(adapter.wgpu.request_device(&wgpu::DeviceDescriptor {
            label: Some("raster-engine"),
            required_limits: adapter.wgpu.limits(),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let failed = Arc::new(OnceLock::new());
        // Without a handler, wgpu ends the program.
        let note = failed.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| drop(note.set(e.to_string()))));
        let note = failed.clone();
        device.set_device_lost_callback(move |reason, message| drop(note.set(format!("{message} ({reason:?})"))));

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("raster-engine kernels"),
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
                buffer(0, wgpu::BufferBindingType::Uniform, Some(size_of::<kernels::Params>() as u64)),
                buffer(1, storage(false), None),
                buffer(2, storage(true), None),
                buffer(3, storage(true), None),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&bindings],
            push_constant_ranges: &[],
        });
        let gpu = Arc::new(Gpu {
            pool: Arc::new(Pool::new(device.clone())),
            pipelines: [const { OnceLock::new() }; Kernel::ALL.len()],
            device,
            queue,
            module,
            bindings,
            layout,
            failed,
        });
        gpu.check()?;
        Ok(gpu)
    }

    /// For kernels of others, on the same device as the documents.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    fn pipeline(&self, kernel: Kernel) -> &wgpu::ComputePipeline {
        self.pipelines[kernel as usize].get_or_init(|| {
            self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(kernel.entry_point()),
                layout: Some(&self.layout),
                module: &self.module,
                entry_point: Some(kernel.entry_point()),
                // Buffers come from the pool with old pixels in them anyway, and there is no such memory.
                compilation_options: wgpu::PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() },
                cache: None,
            })
        })
    }

    /// Whether it still works.
    pub fn state(&self) -> Result<(), Lost> {
        self.failed.get().map_or(Ok(()), |why| Err(Lost(why.clone())))
    }

    /// Waits for the work `sent`, and then for `part`, which that work wrote, to be readable by the CPU.
    ///
    /// In short steps: while one thread waits, wgpu lets no other thread send work (`Device::fence`), and
    /// tiles that are worked out side by side would go to the GPU one after the other.
    pub fn map(&self, part: &wgpu::BufferSlice<'_>, sent: Option<wgpu::SubmissionIndex>) -> Result<(), Lost> {
        // DirectX counts whole milliseconds: anything less would keep a thread busy.
        const STEP: Duration = Duration::from_micros(if cfg!(windows) { 1000 } else { 100 });
        let lost = |e: &dyn std::fmt::Display| self.state().err().unwrap_or_else(|| Lost(e.to_string()));
        let (done, wait) = mpsc::channel();
        part.map_async(wgpu::MapMode::Read, move |result| drop(done.send(result)));
        loop {
            match self.device.poll(wgpu::PollType::Wait { submission_index: sent.clone(), timeout: Some(STEP) }) {
                Ok(_) => break,
                Err(wgpu::PollError::Timeout) => self.state()?,
                Err(e) => return Err(lost(&e)),
            }
        }
        // Another thread's poll may be the one that calls back.
        wait.recv().map_err(|e| lost(&e))?.map_err(|e| lost(&e))
    }

    /// Acts as if the GPU went away, for tests.
    pub fn lose(&self) {
        let _ = self.failed.set("it was told to act lost".into());
        self.device.destroy();
    }

    fn check(self: &Arc<Gpu>) -> Result<(), String> {
        let size = (TILE, TILE);
        let on_gpu = draw_sample(Document::on_gpu(self.clone(), size, Depth::U8, 1 << 24)).map_err(|e| e.0)?;
        let on_cpu = draw_sample(Document::new(size, Depth::U8, 0)).map_err(|e| e.0)?;
        let off = on_gpu.iter().zip(&on_cpu).map(|(a, b)| a.abs_diff(*b)).max();
        if off > Some(1) {
            return Err(format!("it computes wrong pixels: up to {off:?} of 255 away from the CPU's"));
        }
        Ok(())
    }
}

/// Two layers and a tone adjustment on one tile.
fn draw_sample(mut doc: Document) -> Result<Vec<u8>, Lost> {
    let layer = |id, blend, content| Layer {
        id,
        content,
        blend,
        composite: crate::Composite::Over,
        blend_if: vec![],
        opacity: 0.8,
        visible: true,
        mask: vec![],
        mask_enabled: true,
        clipped: vec![],
    };
    let levels = Op::Levels { in_black: 0.1, in_white: 0.9, gamma: 1.4, out_black: 0.0, out_white: 1.0 };
    let pixels = || Content::pixels([0, 0]);
    doc.set_layers(
        vec![
            layer(1, BlendMode::Normal, pixels()),
            layer(2, BlendMode::Overlay, pixels()),
            layer(3, BlendMode::Normal, Content::Adjustment(levels)),
        ],
        &[],
    );
    for id in [1u8, 2] {
        let pixel = |i: u32| {
            let (x, y) = ((i % TILE) as u8, (i / TILE) as u8);
            [x, y, x ^ y, 255 - (y / 2) * (id - 1)].map(|v| v.rotate_left(u32::from(id) - 1))
        };
        // Opaque enough everywhere: where little shows, a step of rounding is many of colour.
        let tile: Vec<u8> = (0..TILE * TILE).flat_map(pixel).enumerate().map(|(i, v)| if i % 4 == 3 { v | 128 } else { v }).collect();
        doc.write_tile(PlaneId::Pixels(id.into()), (0, 0), Some(&tile));
    }
    let mut out = vec![0; PlaneId::Pixels(1).tile_bytes(Depth::U8)];
    doc.render_tile(0, (0, 0), &mut out)?;
    Ok(out)
}

/// The kernels, then the formulas they use.
pub(crate) fn source() -> String {
    let blur = |value: &str, ty: &str| include_str!("blur.wgsl").replace("VALUE", value).replace("TYPE", ty);
    let consts = [
        ("TIP", crate::TIP),
        ("WIDEST", crate::place::MOST),
        ("NEAREST_TIP", crate::place::NEAREST_TIP),
        ("FULL", crate::maths::FULL),
        ("LEAN", crate::maths::LEAN),
    ];
    let consts: String = consts.iter().map(|(name, value)| format!("const {name}: f32 = {value:?};\n")).collect();
    [include_str!("kernels.wgsl"), &blur("px", "vec4f"), &blur("mask", "f32"), &consts, formulas::WGSL, &blend::wgsl()].concat()
}

#[cfg(test)]
mod tests {
    /// Needs no GPU: the compiler that wgpu uses reads and checks the whole text.
    #[test]
    fn the_kernels_are_valid_wgsl() {
        let source = super::source();
        let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        let (flags, capabilities) = (wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::empty());
        let checked = wgpu::naga::valid::Validator::new(flags, capabilities).validate(&module);
        checked.unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        let mut entries: Vec<&str> = module.entry_points.iter().map(|e| &e.name[..]).collect();
        let mut kernels = super::Kernel::ALL.map(super::Kernel::entry_point);
        entries.sort_unstable();
        kernels.sort_unstable();
        assert_eq!(entries, kernels);
    }
}
