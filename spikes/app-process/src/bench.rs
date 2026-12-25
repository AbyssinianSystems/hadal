//! From a pointer move to the new picture, with the app inside hadal and in its own program.

use crate::host::{App, Event, Shown};
use crate::link::Format;
use gpu_canvas::render::{CanvasFrame, CanvasId, CanvasRenderer};
use gpu_canvas::{UploadBudget, View};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const WINDOW: [f64; 2] = [1920.0, 1080.0];
const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// A pointer that reports 120 times a second.
const EVERY: Duration = Duration::from_micros(8333);
/// Drags at the start of each round that do not count.
const WARM_UP: u64 = 10;
/// Every tile takes long enough that fewer drags will do.
const WHOLE: u64 = 4;
/// A round on a slow machine ends early.
const ROUND: Duration = Duration::from_secs(12);

/// A window's worth of GPU work without a window.
struct Screen {
    device: wgpu::Device,
    queue: wgpu::Queue,
    target: wgpu::TextureView,
    renderer: CanvasRenderer,
}

impl Screen {
    fn new() -> Screen {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() };
        let adapter = pollster::block_on(instance.request_adapter(&options)).expect("a GPU, or a software one");
        let info = adapter.get_info();
        println!("- Drawn by: {} ({:?}, {:?})", info.name, info.backend, info.device_type);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: WINDOW[0] as u32, height: WINDOW[1] as u32, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let mut renderer = CanvasRenderer::new(&device, TARGET);
        // The time limit spreads slow uploads over many frames, which is not what this measures.
        renderer.uploads = UploadBudget::new(32, f64::INFINITY);
        Screen { target: texture.create_view(&Default::default()), device, queue, renderer }
    }

    /// Draws until every tile on screen is the new one, and waits for the GPU.
    fn show(&mut self, image: u64, shown: &Shown, zoom: f64) {
        let pyramid = shown.0.as_ref().expect("a picture");
        let center = [f64::from(pyramid.width) / 2.0, f64::from(pyramid.height) / 2.0];
        let view = View { center, zoom, size: WINDOW };
        self.renderer.invalidate_changed(image, pyramid);
        loop {
            let frame = CanvasFrame { canvas: CanvasId(image), pyramid, image, view, surround: [0.0, 0.0, 0.0, 1.0] };
            self.renderer.prepare(&self.device, &self.queue, &frame);
            let mut encoder = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations::default(),
                    })],
                    ..Default::default()
                });
                self.renderer.draw(CanvasId(image), &mut pass);
            }
            self.queue.submit([encoder.finish()]);
            self.device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU finishes");
            let last = self.renderer.last;
            if last.stale + last.unbuilt + last.deferred == 0 {
                return;
            }
            self.renderer.wait_for_rebuild(Duration::from_secs(5));
        }
    }
}

struct Running {
    app: App,
    image: u64,
    size: (u32, u32),
    shown: Shown,
    seq: u64,
    /// Milliseconds from the pointer move until hadal has the new tiles, and until they are drawn.
    arrived: Vec<f64>,
    drawn: Vec<f64>,
    tiles: usize,
}

impl Running {
    fn new(app: App, image: u64) -> Running {
        let mut r = Running { app, image, size: (0, 0), shown: Shown::default(), seq: 0, arrived: vec![], drawn: vec![], tiles: 0 };
        r.picture(0);
        r
    }

    fn picture(&mut self, want: u64) -> usize {
        loop {
            match self.app.event(Duration::from_secs(60)) {
                Some(Event::Opened { size, .. }) => self.size = size,
                Some(Event::Picture { seq, change }) => {
                    let n = change.tiles().len();
                    self.shown.apply(self.size, change);
                    if seq == want {
                        return n;
                    }
                }
                other => panic!("instead of a picture: {other:?}"),
            }
        }
    }

    fn round(&mut self, screen: &mut Option<Screen>, zoom: f64, drags: u64) {
        let (start, mut next) = (Instant::now(), Instant::now());
        for i in 0..WARM_UP + drags {
            if start.elapsed() > ROUND && i > WARM_UP {
                return;
            }
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            self.seq += 1;
            // Around the part of the canvas on screen, once in 3 seconds.
            let turn = self.seq as f32 / 360.0 * std::f32::consts::TAU;
            let at = [0.5 + 0.2 * turn.cos(), 0.5 + 0.2 * turn.sin(), 0.8];
            let moved = Instant::now();
            self.app.drag(self.seq, at);
            let tiles = self.picture(self.seq);
            let arrived = moved.elapsed();
            if let Some(screen) = screen {
                screen.show(self.image, &self.shown, zoom);
            }
            if i >= WARM_UP {
                self.arrived.push(arrived.as_secs_f64() * 1e3);
                self.drawn.push(moved.elapsed().as_secs_f64() * 1e3);
                self.tiles += tiles;
            }
            // A pointer does not queue up moves: a late one takes the newest place.
            next = (next + EVERY).max(Instant::now());
        }
    }
}

fn quantiles(mut v: Vec<f64>) -> [f64; 4] {
    v.sort_by(f64::total_cmp);
    [0.5, 0.95, 0.99, 1.0].map(|q| v[((v.len() - 1) as f64 * q).round() as usize])
}

/// `draw` off leaves the drawing out, which a software GPU can take most of a second for.
pub fn run(rounds: u64, drags: u64, load: bool, draw: bool) {
    println!("## Pointer move to new picture\n");
    println!(
        "- System: {} {}, {} threads",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(0, |n| n.get())
    );
    let mut screen = draw.then(Screen::new);
    if !draw {
        println!("- Not drawn: the last column says nothing");
    }
    println!("- Every core busy: {}", if load { "yes" } else { "no" });
    println!(
        "- {rounds} rounds of up to {drags} brush moves and {} opacity moves each way, in turns. Canvas 3840 x 2160, window 1920 x 1080\n",
        drags / WHOLE
    );
    let stop = Arc::new(AtomicBool::new(false));
    if load {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop()
                }
            });
        }
    }
    println!(
        "| Drag | App | Moves | Tiles a move | New tiles in hadal, p50 / p95 / p99 / worst (ms) | Drawn, p50 / p95 / p99 / worst (ms) |"
    );
    println!("| --- | --- | --- | --- | --- | --- |");
    let (mut starts, mut copying) = (vec![], vec![]);
    for (n, (kind, name, zoom, drags)) in
        [("paint", "Brush, 60 px", 1.0, drags), ("tyrian", "Layer opacity, whole canvas", 0.5, drags / WHOLE)].into_iter().enumerate()
    {
        let start = Instant::now();
        let mut linked = Running::new(App::linked(kind), 2 * n as u64);
        let linked_in = start.elapsed();
        let start = Instant::now();
        let mut separate = Running::new(App::separate("app-new", kind, Format::Protobuf).expect("the app starts"), 2 * n as u64 + 1);
        let App::Separate(s) = &separate.app else { unreachable!() };
        starts.push((name, linked_in, start.elapsed(), s.started_in));
        for _ in 0..rounds {
            linked.round(&mut screen, zoom, drags);
            separate.round(&mut screen, zoom, drags);
        }
        let App::Separate(s) = &separate.app else { unreachable!() };
        // The rounds count their first drags here too, and the first picture.
        let copies = (separate.seq + 1) as f64;
        copying.push((name, s.copying.as_secs_f64() * 1e3 / copies));
        let mut all = vec![];
        for (place, r) in [("inside hadal", linked), ("own program", separate)] {
            let count = r.drawn.len();
            let (a, d) = (quantiles(r.arrived), quantiles(r.drawn));
            let show = |q: [f64; 4]| q.map(|v| format!("{v:.2}")).join(" / ");
            println!("| {name} | {place} | {count} | {:.1} | {} | {} |", r.tiles as f64 / count as f64, show(a), show(d));
            all.push((a, d));
        }
        let ((a, d), (b, e)) = (all[0], all[1]);
        let more = |x: [f64; 4], y: [f64; 4]| [0, 1, 2].map(|i| format!("{:+.2}", y[i] - x[i])).join(" / ");
        println!("| {name} | **difference** | | | {} | {} |", more(a, b), more(d, e));
    }
    stop.store(true, Ordering::Relaxed);
    println!(
        "\n| Start | Inside hadal, first picture | Own program, first picture | Of which until its first message |\n| --- | --- | --- | --- |"
    );
    for (name, a, b, c) in starts {
        println!("| {name} | {:.0} ms | {:.0} ms | {:.1} ms |", a.as_secs_f64() * 1e3, b.as_secs_f64() * 1e3, c.as_secs_f64() * 1e3);
    }
    println!();
    for (name, ms) in copying {
        println!("- {name}: {ms:.2} ms a move went into copying tiles out of the memory shared with the app");
    }
}
