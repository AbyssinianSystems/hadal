// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! wgpu: device setup, the five-layer frame and the hand-written WGSL kernels.

use crate::cpu::Pixel;
use crate::{HEIGHT, SLOT_BYTES, TILE, TILES, WIDTH};
use std::time::Instant;
use wgpu::util::DeviceExt as _;

/// Name, best milliseconds, pixels.
pub type Timed = Vec<(&'static str, f32, Vec<Pixel>)>;

pub fn ms(t: Instant) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0
}

pub fn instance() -> wgpu::Instance {
    let mut d = wgpu::InstanceDescriptor::new_without_display_handle();
    d.backends = wgpu::Backends::PRIMARY;
    wgpu::Instance::new(d)
}

pub fn adapters(instance: &wgpu::Instance) -> Vec<wgpu::Adapter> {
    pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY))
}

pub struct Gpu {
    pub setup: cubecl::wgpu::WgpuSetup,
    frame: Option<Frame>,
}

struct Frame {
    out: wgpu::Buffer,
    back: wgpu::Buffer,
    /// 8-bit and half-float output.
    passes: [(wgpu::ComputePipeline, wgpu::BindGroup); 2],
}

impl Gpu {
    pub fn open(index: u32) -> Result<Gpu, String> {
        let instance = instance();
        let adapter = adapters(&instance).into_iter().nth(index as usize).ok_or("no such adapter")?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            required_features: adapter.features() & (wgpu::Features::SUBGROUP | wgpu::Features::SHADER_F16),
            ..Default::default()
        }))
        .map_err(|e| format!("request_device: {e}"))?;
        Ok(Gpu { setup: cubecl::wgpu::WgpuSetup { instance, adapter, device, queue, backend: info.backend }, frame: None })
    }

    fn wait(&self) -> Result<(), String> {
        self.setup.device.poll(wgpu::PollType::wait_indefinitely()).map(drop).map_err(|e| e.to_string())
    }

    fn pipeline(&self, source: &str, entry: &str) -> wgpu::ComputePipeline {
        let d = &self.setup.device;
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(source.into()) });
        d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    }

    fn bind(&self, p: &wgpu::ComputePipeline, buffers: &[(u32, &wgpu::Buffer)]) -> wgpu::BindGroup {
        let entries: Vec<_> = buffers.iter().map(|(i, b)| wgpu::BindGroupEntry { binding: *i, resource: b.as_entire_binding() }).collect();
        self.setup.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &p.get_bind_group_layout(0),
            entries: &entries,
        })
    }

    fn run(&self, passes: &[(&wgpu::ComputePipeline, &wgpu::BindGroup, [u32; 2])]) {
        let mut enc = self.setup.device.create_command_encoder(&Default::default());
        for (p, g, n) in passes {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(p);
            pass.set_bind_group(0, *g, &[]);
            pass.dispatch_workgroups(n[0], n[1], 1);
        }
        self.setup.queue.submit([enc.finish()]);
    }

    fn buffer(&self, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.setup.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false })
    }

    /// Maps the first `size` bytes of `back` and hands them to `f`. Returns the time until mapped.
    fn map(&self, from: &wgpu::Buffer, back: &wgpu::Buffer, size: u64, f: impl FnOnce(&[u8])) -> Result<f32, String> {
        let t = Instant::now();
        let mut enc = self.setup.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(from, 0, back, 0, size);
        self.setup.queue.submit([enc.finish()]);
        let slice = back.slice(..size);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| drop(tx.send(r)));
        self.wait()?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let waited = ms(t);
        f(&slice.get_mapped_range().map_err(|e| e.to_string())?);
        back.unmap();
        Ok(waited)
    }

    fn frame(&mut self) -> &Frame {
        if self.frame.is_none() {
            use wgpu::BufferUsages as U;
            let layers: Vec<wgpu::Buffer> = (0..5)
                .map(|i| {
                    let half: Vec<[half::f16; 4]> = crate::cpu::layer(i).iter().map(|p| p.map(half::f16::from_f32)).collect();
                    let bytes = half.iter().flatten().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
                    let b = self.buffer(bytes.len() as u64, U::STORAGE | U::COPY_DST);
                    self.setup.queue.write_buffer(&b, 0, &bytes);
                    b
                })
                .collect();
            let size = u64::from(TILES) * SLOT_BYTES;
            let out = self.buffer(size, U::STORAGE | U::COPY_SRC);
            let back = self.buffer(size, U::MAP_READ | U::COPY_DST);
            let source = include_str!("frame.wgsl");
            let passes =
                [("u32", "pack4x8unorm(c)"), ("vec2<u32>", "vec2(pack2x16float(c.xy), pack2x16float(c.zw))")].map(|(pixel, pack)| {
                    let p = self.pipeline(&source.replace("PIXEL>", &format!("{pixel}>")).replace("PACK;", &format!("{pack};")), "main");
                    let mut all: Vec<_> = layers.iter().enumerate().map(|(i, b)| (i as u32, b)).collect();
                    all.push((5, &out));
                    let g = self.bind(&p, &all);
                    (p, g)
                });
            self.frame = Some(Frame { out, back, passes });
        }
        self.frame.as_ref().expect("made above")
    }

    /// Draws the frame and gives the first `tiles` tiles to `f`, one at a time.
    pub fn draw(&mut self, float: bool, tiles: usize, mut f: impl FnMut(usize, &[u8])) -> Result<[f32; 3], String> {
        self.frame();
        let fr = self.frame.as_ref().expect("made above");
        let (p, g) = &fr.passes[usize::from(float)];
        let t = Instant::now();
        self.run(&[(p, g, [WIDTH / 8, HEIGHT / 8])]);
        self.wait()?;
        let draw = ms(t);
        let tile = (TILE * TILE * if float { 8 } else { 4 }) as usize;
        let mut pool = 0.0;
        let map = self.map(&fr.out, &fr.back, (tile * tiles) as u64, |bytes| {
            let t = Instant::now();
            bytes.chunks(tile).enumerate().for_each(|(i, b)| f(i, b));
            pool = ms(t);
        })?;
        Ok([draw, map, pool])
    }

    /// The hand-written kernels: `(name, best milliseconds, pixels)`.
    pub fn kernels(&self, a: &[Pixel], b: &[Pixel], weights: &[f32], runs: usize) -> Result<Timed, String> {
        use wgpu::BufferUsages as U;
        let d = &self.setup.device;
        let init =
            |bytes: &[u8]| d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytes, usage: U::STORAGE });
        let size = std::mem::size_of_val(a) as u64;
        let (a, b, weights) = (init(bytemuck::cast_slice(a)), init(bytemuck::cast_slice(b)), init(bytemuck::cast_slice(weights)));
        let mid = self.buffer(size, U::STORAGE);
        let out = self.buffer(size, U::STORAGE | U::COPY_SRC);
        let back = self.buffer(size, U::MAP_READ | U::COPY_DST);
        let source = include_str!("kernels.wgsl");
        let (mul, bx, by) = (self.pipeline(source, "multiply"), self.pipeline(source, "blur_x"), self.pipeline(source, "blur_y"));
        let gm = self.bind(&mul, &[(0, &a), (1, &b), (2, &out)]);
        let gx = self.bind(&bx, &[(0, &a), (2, &mid), (3, &weights)]);
        let gy = self.bind(&by, &[(0, &mid), (2, &out), (3, &weights)]);
        let grid = [WIDTH / 8, HEIGHT / 8];
        let jobs = [("multiply", vec![(&mul, &gm, [WIDTH * HEIGHT / 256, 1])]), ("blur", vec![(&bx, &gx, grid), (&by, &gy, grid)])];
        let mut results = Vec::new();
        for (name, passes) in jobs {
            let mut best = f32::INFINITY;
            for _ in 0..runs {
                let t = Instant::now();
                self.run(&passes);
                self.wait()?;
                best = best.min(ms(t));
            }
            let mut pixels = Vec::new();
            self.map(&out, &back, size, |bytes| pixels = bytemuck::pod_collect_to_vec(bytes))?;
            results.push((name, best, pixels));
        }
        Ok(results)
    }
}
