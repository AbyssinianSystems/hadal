//! iced 0.14 slice: pane_grid docking with tab groups, the shared canvas through the `shader`
//! widget, a Ctrl+K command palette, layout saved as text.
//!   slice-iced [--bench] [--novsync] [--shot PATH] [--palette QUERY]

#[path = "../../canvas-render/renderer.rs"]
mod renderer;

use canvas_core::{bench_view, frame_stats, Pyramid, TileCache, View, BENCH_FRAMES};
use cmd_registry::{slice_registry, Registry};
use iced::widget::pane_grid::{self, Axis, Configuration, Node, Pane};
use iced::widget::{button, column, container, mouse_area, row, shader, stack, text, text_input, Space};
use iced::{keyboard, mouse, window, Background, Border, Color, Element, Length, Rectangle, Subscription, Task, Theme};
use std::sync::Arc;
use std::time::Instant;
use tokens::Tokens;

const IMAGE: [f64; 2] = [10_000.0, 10_000.0];
const LAYOUT_FILE: &str = "layout-iced.txt";
const DEFAULT_LAYOUT: &str = "split(v,0.18,pane(Layers|History),split(v,0.78,pane(Canvas),pane(Properties|Info)))";
const PALETTE_ID: &str = "palette";

struct Group {
    tabs: Vec<String>,
    active: usize,
}

struct Slice {
    tokens: Tokens,
    registry: Registry,
    pyramid: Arc<Pyramid>,
    view: View,
    canvas_size: [f64; 2],
    panes: pane_grid::State<Group>,
    focus: Option<Pane>,
    palette: Option<String>,
    status: String,
    bench: bool,
    frame: u32,
    last: Option<Instant>,
    intervals: Vec<f64>,
    start: Instant,
    shot: Option<String>,
}

#[derive(Debug, Clone)]
enum Message {
    Dragged(pane_grid::DragEvent),
    Resized(pane_grid::ResizeEvent),
    SelectTab(Pane, usize),
    Focus(Pane),
    Key(keyboard::Event),
    Query(String),
    RunFirst,
    Run(&'static str),
    ClosePalette,
    Pan(f32, f32),
    Zoom(f32, [f32; 2]),
    CanvasSize([f32; 2]),
    Frame(Instant),
    Shot(window::Screenshot),
}

// ---------- layout as text ----------

fn layout_to_text(panes: &pane_grid::State<Group>, node: &Node) -> String {
    match node {
        Node::Split { axis, ratio, a, b, .. } => {
            let ax = if *axis == Axis::Vertical { "v" } else { "h" };
            format!("split({ax},{ratio:.3},{},{})", layout_to_text(panes, a), layout_to_text(panes, b))
        }
        Node::Pane(p) => format!("pane({})", panes.get(*p).map(|g| g.tabs.join("|")).unwrap_or_default()),
    }
}

fn parse_layout(s: &str) -> Result<Configuration<Group>, String> {
    fn split_top(s: &str) -> Vec<&str> {
        let (mut depth, mut start, mut out) = (0, 0, vec![]);
        for (i, c) in s.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    out.push(&s[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        out.push(&s[start..]);
        out
    }
    let s = s.trim();
    if let Some(inner) = s.strip_prefix("pane(").and_then(|r| r.strip_suffix(')')) {
        let tabs: Vec<String> = inner.split('|').filter(|t| !t.is_empty()).map(String::from).collect();
        if tabs.is_empty() {
            return Err("empty pane".into());
        }
        return Ok(Configuration::Pane(Group { tabs, active: 0 }));
    }
    let inner = s.strip_prefix("split(").and_then(|r| r.strip_suffix(')')).ok_or_else(|| format!("bad layout `{s}`"))?;
    match split_top(inner).as_slice() {
        [ax, ratio, a, b] => Ok(Configuration::Split {
            axis: if *ax == "v" { Axis::Vertical } else { Axis::Horizontal },
            ratio: ratio.parse().map_err(|_| format!("bad ratio `{ratio}`"))?,
            a: Box::new(parse_layout(a)?),
            b: Box::new(parse_layout(b)?),
        }),
        _ => Err(format!("split needs 4 parts: `{inner}`")),
    }
}

fn load_layout() -> pane_grid::State<Group> {
    let saved = std::fs::read_to_string(LAYOUT_FILE).ok();
    let cfg = saved.as_deref().and_then(|s| parse_layout(s).ok()).unwrap_or_else(|| parse_layout(DEFAULT_LAYOUT).unwrap());
    pane_grid::State::with_configuration(cfg)
}

// ---------- colours from tokens ----------

fn c(t: &Tokens, name: &str) -> Color {
    let [r, g, b] = t.color(name);
    Color::from_rgb(r, g, b)
}

// ---------- app ----------

fn boot(bench: bool, shot: Option<String>, palette: Option<String>) -> (Slice, Task<Message>) {
    let tokens = Tokens::builtin();
    let t = Instant::now();
    let pyramid = Pyramid::procedural(IMAGE[0] as u32, IMAGE[1] as u32);
    pyramid.build_all_levels();
    eprintln!("image and mips in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let slice = Slice {
        tokens,
        registry: slice_registry(),
        pyramid: Arc::new(pyramid),
        view: View::fit(IMAGE, [1400.0, 1000.0]),
        canvas_size: [1400.0, 1000.0],
        panes: load_layout(),
        focus: None,
        palette,
        status: String::from("Ctrl+K: command palette"),
        bench,
        frame: 0,
        last: None,
        intervals: vec![],
        start: Instant::now(),
        shot,
    };
    (slice, Task::none())
}

impl Slice {
    fn run(&mut self, id: &str) -> Task<Message> {
        let center = [self.canvas_size[0] / 2.0, self.canvas_size[1] / 2.0];
        match id {
            "view.zoom_in" => self.view.zoom_at(1.25, center),
            "view.zoom_out" => self.view.zoom_at(0.8, center),
            "view.fit" => self.view = View::fit(IMAGE, self.canvas_size),
            "view.actual_size" => self.view.zoom = 1.0,
            "layout.save" => {
                let txt = layout_to_text(&self.panes, self.panes.layout());
                self.status = match std::fs::write(LAYOUT_FILE, &txt) {
                    Ok(()) => format!("layout saved: {txt}"),
                    Err(e) => format!("layout save failed: {e}"),
                };
            }
            "layout.reset" => {
                self.panes = pane_grid::State::with_configuration(parse_layout(DEFAULT_LAYOUT).unwrap());
                self.status = "layout reset".into();
            }
            "layout.move_tab" => self.move_tab(),
            other => self.status = format!("unknown command {other}"),
        }
        self.palette = None;
        Task::none()
    }

    /// Move the focused group's active tab into the next group (hand-built: pane_grid drags
    /// whole panes, not tabs).
    fn move_tab(&mut self) {
        let panes: Vec<Pane> = self.panes.iter().map(|(p, _)| *p).collect();
        let Some(from) = self.focus.or_else(|| panes.first().copied()) else { return };
        let idx = panes.iter().position(|p| *p == from).unwrap_or(0);
        let to = panes[(idx + 1) % panes.len()];
        if to == from {
            return;
        }
        let tab = {
            let g = self.panes.get_mut(from).unwrap();
            if g.tabs.len() < 2 {
                self.status = "a group keeps at least one tab".into();
                return;
            }
            let t = g.tabs.remove(g.active);
            g.active = g.active.min(g.tabs.len() - 1);
            t
        };
        let g = self.panes.get_mut(to).unwrap();
        g.tabs.push(tab.clone());
        g.active = g.tabs.len() - 1;
        self.status = format!("moved tab {tab}");
    }
}

fn update(s: &mut Slice, m: Message) -> Task<Message> {
    match m {
        Message::Dragged(pane_grid::DragEvent::Dropped { pane, target }) => s.panes.drop(pane, target),
        Message::Dragged(_) => {}
        Message::Resized(pane_grid::ResizeEvent { split, ratio }) => s.panes.resize(split, ratio),
        Message::SelectTab(p, i) => {
            if let Some(g) = s.panes.get_mut(p) {
                g.active = i;
            }
            s.focus = Some(p);
        }
        Message::Focus(p) => s.focus = Some(p),
        Message::Key(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            use keyboard::key::Named;
            match key.as_ref() {
                keyboard::Key::Character("k") if modifiers.command() => {
                    s.palette = Some(String::new());
                    return iced::widget::operation::focus(PALETTE_ID);
                }
                keyboard::Key::Named(Named::Escape) => s.palette = None,
                _ => {}
            }
        }
        Message::Key(_) => {}
        Message::Shot(img) => {
            if let Some(path) = &s.shot {
                let f = std::fs::File::create(path).expect("create screenshot");
                let mut enc = png::Encoder::new(std::io::BufWriter::new(f), img.size.width, img.size.height);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&img.rgba).unwrap();
                eprintln!("screenshot saved to {path}");
            }
        }
        Message::Query(q) => s.palette = Some(q),
        Message::RunFirst => {
            let q = s.palette.clone().unwrap_or_default();
            if let Some(cmd) = s.registry.filter(&q).first() {
                let id = cmd.id;
                return s.run(id);
            }
        }
        Message::Run(id) => return s.run(id),
        Message::ClosePalette => s.palette = None,
        Message::Pan(dx, dy) => s.view.pan_screen(dx as f64, dy as f64),
        Message::Zoom(f, at) => s.view.zoom_at(f as f64, [at[0] as f64, at[1] as f64]),
        Message::CanvasSize(sz) => {
            s.canvas_size = [sz[0] as f64, sz[1] as f64];
            s.view.size = s.canvas_size;
        }
        Message::Frame(now) => {
            if let Some(prev) = s.last.replace(now) {
                s.intervals.push((now - prev).as_secs_f64() * 1000.0);
            }
            if s.frame == 0 {
                eprintln!("first frame at {:.0} ms", s.start.elapsed().as_secs_f64() * 1000.0);
            }
            s.frame += 1;
            if s.frame == 300 && s.shot.is_some() {
                return window::latest().and_then(window::screenshot).map(Message::Shot);
            }
            if s.frame >= BENCH_FRAMES {
                let st = frame_stats(s.intervals.clone());
                println!("slice-iced frames={}", st.count);
                println!("  frame interval ms: p50 {:.2} p95 {:.2} p99 {:.2} max {:.2}, dropped (>1.5x median): {}", st.p50, st.p95, st.p99, st.max, st.dropped);
                return iced::exit();
            }
        }
    }
    Task::none()
}

fn view(s: &Slice) -> Element<'_, Message> {
    let t = &s.tokens;
    let grid = pane_grid::PaneGrid::new(&s.panes, |pane, group, _max| {
        let tabs = row(group.tabs.iter().enumerate().map(|(i, name)| {
            let active = i == group.active;
            let (fg, bg, line) = if active { (c(t, "text.primary"), c(t, "surface.1"), c(t, "accent")) } else { (c(t, "text.secondary"), c(t, "bg.app"), c(t, "bg.app")) };
            button(text(name.clone()).size(t.text_size("ui")))
                .padding([t.space(2), t.space(4)])
                .on_press(Message::SelectTab(pane, i))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: fg,
                    border: Border { color: line, width: if active { 1.0 } else { 0.0 }, radius: 0.0.into() },
                    ..Default::default()
                })
                .into()
        }))
        .spacing(t.space(1));
        let title = pane_grid::TitleBar::new(tabs).style({
            let bg = c(t, "bg.app");
            move |_| container::Style { background: Some(Background::Color(bg)), ..Default::default() }
        });
        let active = group.tabs.get(group.active).map(String::as_str).unwrap_or("");
        let body: Element<'_, Message> = if active == "Canvas" {
            shader(CanvasProgram { pyramid: s.pyramid.clone(), view: s.view, bench_frame: s.bench.then_some(s.frame) }).width(Length::Fill).height(Length::Fill).into()
        } else {
            container(text(format!("{active} panel")).size(t.text_size("body")).color(c(t, "text.secondary"))).padding(t.space(4)).into()
        };
        let bg = if active == "Canvas" { c(t, "canvas.surround") } else { c(t, "surface.1") };
        pane_grid::Content::new(mouse_area(container(body).width(Length::Fill).height(Length::Fill).style(move |_| container::Style { background: Some(Background::Color(bg)), ..Default::default() })).on_press(Message::Focus(pane)))
            .title_bar(title)
    })
    .spacing(t.space(1))
    .on_drag(Message::Dragged)
    .on_resize(6, Message::Resized);

    let status = container(text(&s.status).size(t.text_size("ui")).color(c(t, "text.secondary")))
        .padding([t.space(2), t.space(4)])
        .width(Length::Fill)
        .style({
            let bg = c(t, "surface.1");
            move |_| container::Style { background: Some(Background::Color(bg)), ..Default::default() }
        });
    let base = column![grid, status];

    match &s.palette {
        None => base.into(),
        Some(q) => {
            let results = column(s.registry.filter(q).into_iter().take(8).map(|cmd| {
                let label = row![text(cmd.title).size(t.text_size("body")).color(c(t, "text.primary")), Space::new().width(Length::Fill), text(cmd.id).size(t.text_size("label")).color(c(t, "text.muted"))];
                button(label).width(Length::Fill).padding([t.space(2), t.space(4)]).on_press(Message::Run(cmd.id)).style({
                    let (hover, idle, fg) = (c(t, "surface.3"), c(t, "surface.2"), c(t, "text.primary"));
                    move |_, status| button::Style {
                        background: Some(Background::Color(if matches!(status, button::Status::Hovered) { hover } else { idle })),
                        text_color: fg,
                        ..Default::default()
                    }
                }).into()
            }));
            let input = text_input("Type a command", q).id(PALETTE_ID).on_input(Message::Query).on_submit(Message::RunFirst).size(t.text_size("body")).padding(t.space(3)).style({
                let (bg, border, fg, ph, sel) = (c(t, "surface.3"), c(t, "accent"), c(t, "text.primary"), c(t, "text.muted"), c(t, "selection.bg"));
                move |_, _| text_input::Style {
                    background: Background::Color(bg),
                    border: Border { color: border, width: 1.0, radius: 4.0.into() },
                    icon: fg,
                    placeholder: ph,
                    value: fg,
                    selection: sel,
                }
            });
            let panel = container(column![input, results].spacing(t.space(2)).width(560)).padding(t.space(3)).style({
                let (bg, border) = (c(t, "surface.2"), c(t, "border.strong"));
                move |_| container::Style { background: Some(Background::Color(bg)), border: Border { color: border, width: 1.0, radius: 6.0.into() }, ..Default::default() }
            });
            let overlay = mouse_area(container(panel).width(Length::Fill).height(Length::Fill).center_x(Length::Fill).padding(80)).on_press(Message::ClosePalette);
            stack![base, overlay].into()
        }
    }
}

fn subscription(s: &Slice) -> Subscription<Message> {
    let keys = keyboard::listen().map(Message::Key);
    if s.bench { Subscription::batch([keys, window::frames().map(Message::Frame)]) } else { keys }
}

// ---------- canvas through the shader widget ----------

struct CanvasProgram {
    pyramid: Arc<Pyramid>,
    view: View,
    bench_frame: Option<u32>,
}

#[derive(Default)]
struct CanvasState {
    drag: Option<iced::Point>,
    size: Option<[f32; 2]>,
}

impl shader::Program<Message> for CanvasProgram {
    type State = CanvasState;
    type Primitive = CanvasPrimitive;

    fn update(&self, state: &mut CanvasState, event: &iced::Event, bounds: Rectangle, cursor: mouse::Cursor) -> Option<shader::Action<Message>> {
        let size = [bounds.width, bounds.height];
        if state.size != Some(size) {
            state.size = Some(size);
            return Some(shader::Action::publish(Message::CanvasSize(size)));
        }
        let iced::Event::Mouse(ev) = event else { return None };
        match ev {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                state.drag = cursor.position_in(bounds);
                state.drag.map(|_| shader::Action::capture())
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                state.drag = None;
                None
            }
            mouse::Event::CursorMoved { .. } => {
                let (Some(from), Some(to)) = (state.drag, cursor.position_in(bounds)) else { return None };
                state.drag = Some(to);
                Some(shader::Action::publish(Message::Pan(to.x - from.x, to.y - from.y)))
            }
            mouse::Event::WheelScrolled { delta } => {
                let at = cursor.position_in(bounds)?;
                let steps = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 50.0,
                };
                Some(shader::Action::publish(Message::Zoom(1.25f32.powf(steps), [at.x, at.y])))
            }
            _ => None,
        }
    }

    fn draw(&self, _state: &CanvasState, _cursor: mouse::Cursor, bounds: Rectangle) -> CanvasPrimitive {
        let size = [bounds.width as f64, bounds.height as f64];
        let view = match self.bench_frame {
            Some(f) => bench_view(f, IMAGE, size),
            None => View { size, ..self.view },
        };
        CanvasPrimitive { pyramid: self.pyramid.clone(), view }
    }
}

struct CanvasPrimitive {
    pyramid: Arc<Pyramid>,
    view: View,
}

impl std::fmt::Debug for CanvasPrimitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanvasPrimitive").field("view", &self.view).finish()
    }
}

struct CanvasPipeline {
    renderer: renderer::TileRenderer,
    cache: TileCache,
}

impl shader::Pipeline for CanvasPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        CanvasPipeline { renderer: renderer::TileRenderer::new(device, format), cache: TileCache::new(renderer::SLOTS, 32) }
    }
}

impl shader::Primitive for CanvasPrimitive {
    type Pipeline = CanvasPipeline;

    fn prepare(&self, p: &mut CanvasPipeline, _device: &wgpu::Device, queue: &wgpu::Queue, bounds: &Rectangle, viewport: &shader::Viewport) {
        // Work in physical pixels: iced sets the render-pass viewport to these bounds.
        let scale = viewport.scale_factor() as f64;
        let size = [bounds.width as f64 * scale, bounds.height as f64 * scale];
        let view = View { center: self.view.center, zoom: self.view.zoom * scale, size };
        let plan = p.cache.plan(&self.pyramid, &view);
        p.renderer.prepare(queue, &self.pyramid, &plan, [size[0] as f32, size[1] as f32]);
    }

    fn draw(&self, p: &CanvasPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        p.renderer.draw(pass);
        true
    }
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().collect();
    let bench = args.iter().any(|a| a == "--bench");
    let shot = args.iter().position(|a| a == "--shot").and_then(|i| args.get(i + 1)).cloned();
    // Opens the palette with this query at start, so a screenshot shows the filtered list.
    let palette_query = args.iter().position(|a| a == "--palette").and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "--novsync") {
        // iced reads its present mode from the environment.
        unsafe { std::env::set_var("ICED_PRESENT_MODE", "immediate") };
    }
    let t = Tokens::builtin();
    let palette = iced::theme::Palette {
        background: c(&t, "bg.app"),
        text: c(&t, "text.primary"),
        primary: c(&t, "accent"),
        success: c(&t, "status.ok"),
        warning: c(&t, "status.warn"),
        danger: c(&t, "status.error"),
    };
    iced::application(move || boot(bench, shot.clone(), palette_query.clone()), update, view)
        .title("slice-iced")
        .subscription(subscription)
        .theme(move |_: &Slice| Theme::custom("abyss-dark", palette))
        .window_size((1920.0, 1080.0))
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_text_round_trips() {
        let txt = "split(v,0.180,pane(Layers|History),split(v,0.780,pane(Canvas),pane(Properties|Info)))";
        let state = pane_grid::State::with_configuration(parse_layout(txt).unwrap());
        assert_eq!(layout_to_text(&state, state.layout()), txt);
    }

    #[test]
    fn bad_layout_is_an_error() {
        assert!(parse_layout("split(v,abc,pane(A),pane(B))").is_err());
        assert!(parse_layout("nonsense").is_err());
    }
}
