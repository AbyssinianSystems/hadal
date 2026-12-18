//! Baseline canvas: winit 0.30 + wgpu 31, no toolkit. Also the base of the thin-toolkit option.
//!   slice-baseline [--bench] [--vsync]

#[path = "../../canvas-render/renderer.rs"]
mod renderer;

use canvas_core::{bench_view, frame_stats, Pyramid, TileCache, View, BENCH_FRAMES};
use renderer::TileRenderer;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

const IMAGE: [f64; 2] = [10_000.0, 10_000.0];

struct Gpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: TileRenderer,
}

struct App {
    start: Instant,
    bench: bool,
    vsync: bool,
    pyramid: Pyramid,
    cache: TileCache,
    view: Option<View>,
    gpu: Option<Gpu>,
    drag: Option<[f64; 2]>,
    cursor: [f64; 2],
    frame: u32,
    last: Option<Instant>,
    intervals: Vec<f64>,
    cpu_ms: Vec<f64>,
    upload_ms: Vec<f64>,
    uploads: usize,
    first_frame: Option<f64>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let window = Arc::new(el.create_window(Window::default_attributes().with_title("slice-baseline").with_inner_size(winit::dpi::PhysicalSize::new(1920, 1080))).unwrap());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance.create_surface(window.clone()).unwrap();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .expect("adapter");
        eprintln!("adapter: {:?}", adapter.get_info().name);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
        let size = window.inner_size();
        let mut config = surface.get_default_config(&adapter, size.width, size.height).unwrap();
        config.present_mode = if self.vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
        config.desired_maximum_frame_latency = 2;
        eprintln!("surface format: {:?}", config.format);
        surface.configure(&device, &config);
        let renderer = TileRenderer::new(&device, config.format);
        self.view = Some(View::fit(IMAGE, [size.width as f64, size.height as f64]));
        self.gpu = Some(Gpu { window, surface, device, queue, config, renderer });
        self.gpu.as_ref().unwrap().window.request_redraw();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) if s.width > 0 && s.height > 0 => {
                gpu.config.width = s.width;
                gpu.config.height = s.height;
                gpu.surface.configure(&gpu.device, &gpu.config);
                if let Some(v) = self.view.as_mut() {
                    v.size = [s.width as f64, s.height as f64];
                }
                gpu.window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let p = [position.x, position.y];
                if let (Some(d), Some(v)) = (self.drag, self.view.as_mut()) {
                    v.pan_screen(p[0] - d[0], p[1] - d[1]);
                    self.drag = Some(p);
                    gpu.window.request_redraw();
                }
                self.cursor = p;
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                self.drag = (state == ElementState::Pressed).then_some(self.cursor);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 50.0,
                };
                if let Some(v) = self.view.as_mut() {
                    v.zoom_at(1.25f64.powf(steps), self.cursor);
                }
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => self.redraw(el),
            _ => {}
        }
    }
}

impl App {
    fn redraw(&mut self, el: &ActiveEventLoop) {
        let gpu = self.gpu.as_mut().unwrap();
        let t0 = Instant::now();
        if let Some(prev) = self.last.replace(t0) {
            if self.bench {
                self.intervals.push((t0 - prev).as_secs_f64() * 1000.0);
            }
        }
        let size = [gpu.config.width as f64, gpu.config.height as f64];
        let view = if self.bench { bench_view(self.frame, IMAGE, size) } else { self.view.unwrap() };
        let plan = self.cache.plan(&self.pyramid, &view);
        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            other => {
                eprintln!("surface: {:?}", std::mem::discriminant(&other));
                gpu.surface.configure(&gpu.device, &gpu.config);
                gpu.window.request_redraw();
                return;
            }
        };
        gpu.renderer.prepare(&gpu.queue, &self.pyramid, &plan, [size[0] as f32, size[1] as f32]);
        let target = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear_color(gpu.config.format)), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            gpu.renderer.draw(&mut pass);
        }
        gpu.queue.submit(Some(enc.finish()));
        gpu.queue.present(frame);
        if self.first_frame.is_none() {
            self.first_frame = Some(self.start.elapsed().as_secs_f64() * 1000.0);
            eprintln!("first frame at {:.1} ms after start", self.first_frame.unwrap());
        }
        if self.bench {
            self.cpu_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            self.upload_ms.push(gpu.renderer.last_upload_ms);
            self.uploads += plan.uploads.len();
            self.frame += 1;
            if self.frame >= BENCH_FRAMES {
                self.report();
                el.exit();
                return;
            }
            gpu.window.request_redraw();
        }
    }

    fn report(&self) {
        let s = frame_stats(self.intervals.clone());
        let c = frame_stats(self.cpu_ms.clone());
        let u = frame_stats(self.upload_ms.clone());
        println!("slice-baseline vsync={} frames={}", self.vsync, s.count);
        println!("  frame interval ms: p50 {:.2} p95 {:.2} p99 {:.2} max {:.2}, over 16.7 ms: {}, dropped (>1.5x median): {}", s.p50, s.p95, s.p99, s.max, s.over_16_7, s.dropped);
        println!("  cpu per frame ms:  p50 {:.2} p99 {:.2} max {:.2}", c.p50, c.p99, c.max);
        println!("  tile upload ms:    p50 {:.3} p99 {:.3} max {:.3}; tiles uploaded {} ({:.0} MB)", u.p50, u.p99, u.max, self.uploads, self.uploads as f64 * 0.25);
        println!("  first frame after start: {:.1} ms", self.first_frame.unwrap_or(0.0));
    }
}

fn main() {
    let start = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    let bench = args.iter().any(|a| a == "--bench");
    let vsync = args.iter().any(|a| a == "--vsync");
    let t = Instant::now();
    let pyramid = Pyramid::procedural(IMAGE[0] as u32, IMAGE[1] as u32);
    eprintln!("generated 100 MP image in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let t = Instant::now();
    pyramid.build_all_levels();
    eprintln!("built mip levels in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let el = EventLoop::new().unwrap();
    let mut app = App {
        start,
        bench,
        vsync,
        pyramid,
        cache: TileCache::new(renderer::SLOTS, 32),
        view: None,
        gpu: None,
        drag: None,
        cursor: [0.0, 0.0],
        frame: 0,
        last: None,
        intervals: vec![],
        cpu_ms: vec![],
        upload_ms: vec![],
        uploads: 0,
        first_frame: None,
    };
    el.run_app(&mut app).unwrap();
}

/// Canvas surround from the token file. An sRGB target encodes on write, so it gets linear values.
fn clear_color(format: wgpu::TextureFormat) -> wgpu::Color {
    let c = tokens::Tokens::builtin().color("canvas.surround");
    let [r, g, b] = if format != format.remove_srgb_suffix() { tokens::to_linear(c) } else { c };
    wgpu::Color { r: r as f64, g: g as f64, b: b as f64, a: 1.0 }
}
