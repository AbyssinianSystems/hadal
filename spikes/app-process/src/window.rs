//! Two apps in one window, each in its own program. Move the pointer over an app to use it.
//!
//! With `shots`, it drives itself: both apps work, then Tyrian's program is killed, and the stub app has
//! to carry on. It saves a picture of the window before and after, and says what happened.

use crate::host::{App, Event, Shown};
use crate::link::Format;
use gpu_canvas::View;
use gpu_canvas::render::{CanvasFrame, CanvasId, CanvasRenderer};
use iced::widget::{button, column, container, row, shader, text};
use iced::{Color, Element, Length, Rectangle, Task, mouse};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(16);
const KILL_AT: Duration = Duration::from_secs(4);
const END_AT: Duration = Duration::from_secs(8);

struct Pane {
    name: &'static str,
    app: Option<App>,
    size: (u32, u32),
    engine: u32,
    shown: Shown,
    status: String,
    /// The last drag sent, and whether its answer is still to come. Later moves wait in `next`.
    seq: u64,
    waiting: bool,
    next: Option<[f32; 3]>,
    /// When each picture came.
    pictures: Vec<Instant>,
    owed: Arc<AtomicUsize>,
}

struct Window {
    panes: Vec<Pane>,
    booted: Instant,
    start: Option<Instant>,
    shots: Option<PathBuf>,
    /// When Tyrian's program was killed, and how long hadal took to notice.
    killed: Option<Instant>,
    noticed: Option<Duration>,
    /// When the window was last updated, and the longest time between two updates since the kill.
    updated: Instant,
    gap: Duration,
    /// The first picture of the window was taken.
    shot: bool,
    ended: bool,
    good: Arc<AtomicBool>,
}

#[derive(Clone, Debug)]
enum Message {
    Tick,
    Moved(usize, [f32; 2]),
    Kill(usize),
    Shot(&'static str, iced::window::Screenshot),
}

/// False if it drove itself and the other app did not carry on.
pub fn run(shots: Option<PathBuf>) -> bool {
    let good = Arc::new(AtomicBool::new(true));
    let result = good.clone();
    let boot = move || {
        let pane = |kind: &'static str, name| Pane {
            name,
            app: Some(App::separate("app-new", kind, Format::Protobuf).expect("the app starts")),
            size: (0, 0),
            engine: 0,
            shown: Shown::default(),
            status: "Starting".into(),
            seq: 0,
            waiting: true,
            next: None,
            pictures: vec![],
            owed: Arc::default(),
        };
        Window {
            panes: vec![pane("tyrian", "Tyrian"), pane("stub", "Stub app")],
            booted: Instant::now(),
            start: None,
            shots: shots.clone(),
            killed: None,
            noticed: None,
            updated: Instant::now(),
            gap: Duration::ZERO,
            shot: false,
            ended: false,
            good: result.clone(),
        }
    };
    iced::application(boot, update, view)
        .title("hadal: two apps, three programs")
        .theme(|_: &Window| iced::Theme::Dark)
        .window_size((1280.0, 560.0))
        .subscription(|_| iced::time::every(TICK).map(|_| Message::Tick))
        .run()
        .expect("a window");
    good.load(Ordering::Relaxed)
}

impl Pane {
    fn work(&mut self) {
        while let Some(event) = self.app.as_mut().and_then(|a| a.event(Duration::ZERO)) {
            match event {
                Event::Opened { size, engine } => (self.size, self.engine) = (size, engine),
                Event::Picture { change, .. } => {
                    self.shown.apply(self.size, change);
                    self.pictures.push(Instant::now());
                    self.waiting = false;
                    self.status = format!("Running, {} pictures", self.pictures.len());
                }
                Event::Failed(why) => {
                    self.waiting = false;
                    self.status = why;
                }
                Event::Gone => {
                    self.app = None;
                    self.status = "Stopped. This is its last picture".into();
                }
            }
        }
        if let (false, Some(app), Some(at)) = (self.waiting, &mut self.app, self.next) {
            self.next = None;
            self.seq += 1;
            self.waiting = true;
            app.drag(self.seq, at);
        }
    }

    fn kill(&mut self) {
        if let Some(App::Separate(s)) = &mut self.app {
            s.kill();
        }
    }
}

fn update(w: &mut Window, message: Message) -> Task<Message> {
    match message {
        Message::Moved(pane, [x, y]) => w.panes[pane].next = Some([x, y, 1.0]),
        Message::Kill(pane) => w.panes[pane].kill(),
        Message::Shot(name, shot) => {
            save(&w.shots.as_ref().expect("asked for").join(name), &shot);
            if w.ended {
                w.good.store(report(w), Ordering::Relaxed);
                return iced::exit();
            }
        }
        Message::Tick => {
            let now = Instant::now();
            if w.killed.is_some() && !w.ended {
                w.gap = w.gap.max(now - w.updated);
            }
            w.updated = now;
            w.panes.iter_mut().for_each(Pane::work);
            if w.shots.is_some() {
                return script(w, now);
            }
        }
    }
    Task::none()
}

fn script(w: &mut Window, now: Instant) -> Task<Message> {
    // The clock starts when both apps show something.
    if w.start.is_none() && w.panes.iter().any(|p| p.pictures.is_empty()) {
        if now - w.booted > Duration::from_secs(30) {
            w.panes.iter().for_each(|p| println!("{}: {}", p.name, p.status));
            w.good.store(false, Ordering::Relaxed);
            return iced::exit();
        }
        return Task::none();
    }
    let t = now - *w.start.get_or_insert(now);
    for p in &mut w.panes {
        p.next = Some([0.5 + 0.5 * (t.as_secs_f32() * 1.5).sin(), 0.5, 1.0]);
    }
    let shot = |name| iced::window::latest().and_then(iced::window::screenshot).map(move |s| Message::Shot(name, s));
    if t > KILL_AT && w.killed.is_none() {
        w.panes[0].kill();
        w.killed = Some(Instant::now());
        return Task::none();
    }
    if let (Some(killed), None, None) = (w.killed, w.noticed, &w.panes[0].app) {
        w.noticed = Some(killed.elapsed());
    }
    if t > KILL_AT / 2 && !w.shot {
        w.shot = true;
        return shot("before.png");
    }
    if t > END_AT && !w.ended {
        w.ended = true;
        return shot("after.png");
    }
    Task::none()
}

fn save(path: &std::path::Path, shot: &iced::window::Screenshot) {
    let file = std::fs::File::create(path).expect("the picture's file");
    let mut png = png::Encoder::new(file, shot.size.width, shot.size.height);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header().and_then(|mut w| w.write_image_data(&shot.rgba)).expect("the picture");
}

/// Says what the kill did, and whether the other app carried on.
fn report(w: &Window) -> bool {
    let killed = w.killed.expect("the script killed it");
    let (tyrian, stub) = (&w.panes[0], &w.panes[1]);
    let count = |p: &Pane, after: bool| p.pictures.iter().filter(|t| (**t > killed) == after).count();
    let slowest = |after: bool| {
        let times: Vec<_> = stub.pictures.iter().filter(|t| (**t > killed) == after).collect();
        times.windows(2).map(|t| *t[1] - *t[0]).max().unwrap_or_default()
    };
    // It gets as long after the kill as before, so it has to make as many pictures.
    let alive = running(tyrian.engine);
    println!("## Two apps in one window, one killed\n");
    println!("- Hadal noticed after {:.1} ms", w.noticed.unwrap_or_default().as_secs_f64() * 1e3);
    println!(
        "- Tyrian: {} pictures before, {} after. Its engine's process is {}",
        count(tyrian, false),
        count(tyrian, true),
        if alive { "STILL RUNNING" } else { "gone too" }
    );
    println!(
        "- Stub app: {} pictures before, {} after. Longest wait between two: {} ms before, {} ms after",
        count(stub, false),
        count(stub, true),
        slowest(false).as_millis(),
        slowest(true).as_millis()
    );
    println!("- Longest time the window did not update after the kill: {} ms", w.gap.as_millis());
    let good = w.noticed.is_some() && !alive && count(stub, true) >= count(stub, false) && stub.app.is_some();
    println!("- {}", if good { "The other app carried on" } else { "FAILED" });
    good
}

/// Whether a process still runs. One that ended but was not collected yet does not count.
fn running(pid: u32) -> bool {
    if cfg!(windows) {
        let out = std::process::Command::new("tasklist").args(["/NH", "/FI", &format!("PID eq {pid}")]).output().expect("tasklist");
        return String::from_utf8_lossy(&out.stdout).contains(&pid.to_string());
    }
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "))
}

fn view(w: &Window) -> Element<'_, Message> {
    row(w.panes.iter().enumerate().map(|(n, p)| pane(n, p))).spacing(12).padding(12).into()
}

fn pane(n: usize, p: &Pane) -> Element<'_, Message> {
    let kill = button("Kill").on_press_maybe(p.app.as_ref().map(|_| Message::Kill(n)));
    let pid = p.app.as_ref().and_then(App::pid).map_or(String::new(), |pid| format!(" (process {pid})"));
    let title = row![text(format!("{}{pid}", p.name)).size(18).width(Length::Fill), kill];
    let canvas: Element<_> = match &p.shown.0 {
        Some(pyramid) => {
            let canvas = Canvas { pane: n, pyramid: pyramid.clone(), stopped: p.app.is_none(), owed: p.owed.clone() };
            shader(canvas).width(Length::Fill).height(Length::Fill).into()
        }
        None => container(text("")).width(Length::Fill).height(Length::Fill).into(),
    };
    let status = text(&p.status).color(if p.app.is_some() { Color::WHITE } else { Color::from_rgb(1.0, 0.6, 0.4) });
    column![title, canvas, status].spacing(8).width(Length::Fill).into()
}

struct Canvas {
    pane: usize,
    pyramid: Arc<gpu_canvas::Pyramid>,
    stopped: bool,
    /// Tiles the renderer has not drawn yet.
    owed: Arc<AtomicUsize>,
}

impl shader::Program<Message> for Canvas {
    type State = ();
    type Primitive = Primitive;

    fn update(&self, _: &mut (), event: &iced::Event, bounds: Rectangle, cursor: mouse::Cursor) -> Option<shader::Action<Message>> {
        match event {
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) if !self.stopped => {
                let at = cursor.position_in(bounds)?;
                Some(shader::Action::publish(Message::Moved(self.pane, [at.x / bounds.width, at.y / bounds.height])))
            }
            iced::Event::Window(iced::window::Event::RedrawRequested(_)) if self.owed.load(Ordering::Relaxed) > 0 => {
                Some(shader::Action::request_redraw())
            }
            _ => None,
        }
    }

    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Primitive {
        Primitive { image: self.pane as u64, pyramid: self.pyramid.clone(), owed: self.owed.clone() }
    }
}

struct Primitive {
    image: u64,
    pyramid: Arc<gpu_canvas::Pyramid>,
    owed: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Primitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "canvas {}", self.image)
    }
}

struct Pipeline(CanvasRenderer);

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Pipeline {
        Pipeline(CanvasRenderer::new(device, format))
    }
}

impl shader::Primitive for Primitive {
    type Pipeline = Pipeline;

    fn prepare(&self, p: &mut Pipeline, device: &wgpu::Device, queue: &wgpu::Queue, bounds: &Rectangle, viewport: &shader::Viewport) {
        let scale = f64::from(viewport.scale_factor());
        let size = [f64::from(bounds.width) * scale, f64::from(bounds.height) * scale];
        let view = View::fit([f64::from(self.pyramid.width), f64::from(self.pyramid.height)], size);
        let canvas = CanvasId(self.image);
        p.0.invalidate_changed(self.image, &self.pyramid);
        p.0.prepare(
            device,
            queue,
            &CanvasFrame { canvas, pyramid: &self.pyramid, image: self.image, view, surround: [0.02, 0.02, 0.02, 1.0] },
        );
        p.0.set_origin(queue, canvas, [(f64::from(bounds.x) * scale) as f32, (f64::from(bounds.y) * scale) as f32]);
        let last = p.0.last;
        self.owed.store(last.stale + last.unbuilt + last.deferred, Ordering::Relaxed);
    }

    fn draw(&self, p: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        p.0.draw(CanvasId(self.image), pass);
        true
    }
}
