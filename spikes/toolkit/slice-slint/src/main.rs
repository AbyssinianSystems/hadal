//! Slint 1.19 slice: hand-built three-column dock with tab groups and drag handles (Slint has no
//! docking or splitter widget), the shared canvas rendered offscreen with Slint's wgpu 30 device
//! and imported as an image, a Ctrl+K palette, layout saved as text.
//!   slice-slint [--bench] [--shot PATH] [--palette QUERY]
//! Slint's wgpu renderer always presents with vsync, so there is no vsync-off mode.

#[path = "../../canvas-render/renderer.rs"]
mod renderer;

use canvas_core::{bench_view, frame_stats, Pyramid, TileCache, View, BENCH_FRAMES};
use cmd_registry::slice_registry;
use slint::{Color, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
use tokens::Tokens;

const IMAGE: [f64; 2] = [10_000.0, 10_000.0];
const LAYOUT_FILE: &str = "layout-slint.txt";
const DEFAULT_LAYOUT: &str = "left=340;right=340;L=Layers|History;R=Properties|Info";

slint::slint! {
    #[edition = "1.19"]
    import { LineEdit } from "std-widgets.slint";

    export global Theme {
        in property <color> bg-app;
        in property <color> surface-1;
        in property <color> surface-2;
        in property <color> surface-3;
        in property <color> canvas-surround;
        in property <color> text-primary;
        in property <color> text-secondary;
        in property <color> text-muted;
        in property <color> border-strong;
        in property <color> accent;
        in property <length> space-2;
        in property <length> space-3;
        in property <length> space-4;
        in property <length> ui-size;
        in property <length> body-size;
    }

    export struct Cmd { id: string, title: string }

    component TabBar inherits Rectangle {
        in property <[string]> tabs;
        in-out property <int> active;
        callback selected(int);
        height: 24px;
        background: Theme.bg-app;
        HorizontalLayout {
            alignment: start;
            for t[i] in root.tabs: Rectangle {
                width: label.preferred-width + 2 * Theme.space-4;
                background: i == root.active ? Theme.surface-1 : Theme.bg-app;
                border-width: i == root.active ? 1px : 0px;
                border-color: Theme.accent;
                label := Text { text: t; color: i == root.active ? Theme.text-primary : Theme.text-secondary; font-size: Theme.ui-size; vertical-alignment: center; }
                TouchArea { clicked => { root.active = i; root.selected(i); } }
            }
        }
    }

    component Splitter inherits Rectangle {
        callback moved(length);
        width: 4px;
        background: ta.has-hover || ta.pressed ? Theme.accent : Theme.bg-app;
        ta := TouchArea {
            mouse-cursor: col-resize;
            moved => { if (self.pressed) { root.moved(self.mouse-x - self.pressed-x); } }
        }
    }

    export component AppWindow inherits Window {
        title: "slice-slint";
        preferred-width: 1920px;
        preferred-height: 1080px;
        background: Theme.bg-app;

        in-out property <length> left-width: 340px;
        in-out property <length> right-width: 340px;
        in property <[string]> left-tabs;
        in property <[string]> right-tabs;
        in-out property <int> left-active;
        in-out property <int> right-active;
        in property <image> canvas-image;
        out property <length> canvas-width: canvas.width;
        out property <length> canvas-height: canvas.height;
        in property <string> status;
        in-out property <bool> palette-open;
        in property <[Cmd]> results;
        in-out property <string> query;
        callback pan(length, length);
        callback zoom(float, length, length);
        callback query-changed(string);
        callback run(string);
        callback run-first();
        callback focus-group(int);

        forward-focus: keys;
        keys := FocusScope {
            key-pressed(e) => {
                if (e.modifiers.control && (e.text == "k" || e.text == "K")) { root.palette-open = true; root.query = ""; root.query-changed(""); return accept; }
                if (e.text == Key.Escape) { root.palette-open = false; return accept; }
                return reject;
            }

            VerticalLayout {
                HorizontalLayout {
                    VerticalLayout {
                        width: root.left-width;
                        TabBar { tabs: root.left-tabs; active <=> root.left-active; selected => { root.focus-group(0); } }
                        Rectangle {
                            background: Theme.surface-1;
                            Text { x: Theme.space-4; y: Theme.space-4; text: root.left-tabs[root.left-active] + " panel"; color: Theme.text-secondary; font-size: Theme.body-size; }
                            TouchArea { clicked => { root.focus-group(0); } }
                        }
                    }
                    Splitter { moved(d) => { root.left-width = max(120px, root.left-width + d); } }
                    VerticalLayout {
                        TabBar { tabs: ["Canvas"]; active: 0; }
                        canvas := Rectangle {
                            background: Theme.canvas-surround;
                            Image { width: parent.width; height: parent.height; source: root.canvas-image; image-fit: fill; }
                            ta := TouchArea {
                                property <length> last-x;
                                property <length> last-y;
                                pointer-event(e) => { if (e.kind == PointerEventKind.down) { self.last-x = self.mouse-x; self.last-y = self.mouse-y; } }
                                moved => {
                                    if (self.pressed) { root.pan(self.mouse-x - self.last-x, self.mouse-y - self.last-y); self.last-x = self.mouse-x; self.last-y = self.mouse-y; }
                                }
                                scroll-event(e) => { root.zoom(e.delta-y / 120px, self.mouse-x, self.mouse-y); return accept; }
                            }
                        }
                    }
                    Splitter { moved(d) => { root.right-width = max(120px, root.right-width - d); } }
                    VerticalLayout {
                        width: root.right-width;
                        TabBar { tabs: root.right-tabs; active <=> root.right-active; selected => { root.focus-group(1); } }
                        Rectangle {
                            background: Theme.surface-1;
                            Text { x: Theme.space-4; y: Theme.space-4; text: root.right-tabs[root.right-active] + " panel"; color: Theme.text-secondary; font-size: Theme.body-size; }
                            TouchArea { clicked => { root.focus-group(1); } }
                        }
                    }
                }
                Rectangle {
                    height: 24px;
                    background: Theme.surface-1;
                    Text { x: Theme.space-4; text: root.status; color: Theme.text-secondary; font-size: Theme.ui-size; vertical-alignment: center; }
                }
            }

            if root.palette-open: Rectangle {
                background: Theme.bg-app.with-alpha(0.6);
                TouchArea { clicked => { root.palette-open = false; } }
                Rectangle {
                    x: (parent.width - self.width) / 2;
                    y: 80px;
                    width: 560px;
                    height: col.preferred-height + 2 * Theme.space-3;
                    background: Theme.surface-2;
                    border-color: Theme.border-strong;
                    border-width: 1px;
                    border-radius: 6px;
                    col := VerticalLayout {
                        padding: Theme.space-3;
                        spacing: Theme.space-2;
                        input := LineEdit {
                            placeholder-text: "Type a command";
                            text <=> root.query;
                            edited(t) => { root.query-changed(t); }
                            accepted => { root.run-first(); }
                            init => { self.focus(); }
                        }
                        for c in root.results: Rectangle {
                            height: 28px;
                            background: row-ta.has-hover ? Theme.surface-3 : Theme.surface-2;
                            HorizontalLayout {
                                padding-left: Theme.space-4;
                                padding-right: Theme.space-4;
                                Text { text: c.title; color: Theme.text-primary; font-size: Theme.body-size; vertical-alignment: center; }
                                Text { text: c.id; color: Theme.text-muted; font-size: Theme.ui-size; horizontal-alignment: right; vertical-alignment: center; }
                            }
                            row-ta := TouchArea { clicked => { root.run(c.id); } }
                        }
                    }
                }
            }
        }
    }
}

fn col(t: &Tokens, name: &str) -> Color {
    let [r, g, b] = t.color(name);
    Color::from_rgb_f32(r, g, b)
}

struct Layout {
    left: f32,
    right: f32,
    left_tabs: Vec<String>,
    right_tabs: Vec<String>,
}

fn parse_layout(s: &str) -> Option<Layout> {
    let mut l = Layout { left: 340.0, right: 340.0, left_tabs: vec![], right_tabs: vec![] };
    for part in s.trim().split(';') {
        let (k, v) = part.split_once('=')?;
        match k {
            "left" => l.left = v.parse().ok()?,
            "right" => l.right = v.parse().ok()?,
            "L" => l.left_tabs = v.split('|').map(String::from).collect(),
            "R" => l.right_tabs = v.split('|').map(String::from).collect(),
            _ => return None,
        }
    }
    (!l.left_tabs.is_empty() && !l.right_tabs.is_empty()).then_some(l)
}

struct CanvasState {
    pyramid: Pyramid,
    cache: TileCache,
    renderer: Option<renderer::TileRenderer>,
    targets: Vec<wgpu::Texture>,
    next: usize,
    view: View,
    bench: bool,
    frame: u32,
    last: Option<Instant>,
    intervals: Vec<f64>,
    start: Instant,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bench = std::env::args().any(|a| a == "--bench");
    slint::BackendSelector::new().require_wgpu_30(slint::wgpu_30::WGPUConfiguration::default()).select()?;
    let app = AppWindow::new()?;
    let t = Tokens::builtin();

    let theme = app.global::<Theme>();
    theme.set_bg_app(col(&t, "bg.app"));
    theme.set_surface_1(col(&t, "surface.1"));
    theme.set_surface_2(col(&t, "surface.2"));
    theme.set_surface_3(col(&t, "surface.3"));
    theme.set_canvas_surround(col(&t, "canvas.surround"));
    theme.set_text_primary(col(&t, "text.primary"));
    theme.set_text_secondary(col(&t, "text.secondary"));
    theme.set_text_muted(col(&t, "text.muted"));
    theme.set_border_strong(col(&t, "border.strong"));
    theme.set_accent(col(&t, "accent"));
    theme.set_space_2(t.space(2));
    theme.set_space_3(t.space(3));
    theme.set_space_4(t.space(4));
    theme.set_ui_size(t.text_size("ui"));
    theme.set_body_size(t.text_size("body"));

    // Layout from text.
    let layout = std::fs::read_to_string(LAYOUT_FILE).ok().and_then(|s| parse_layout(&s)).unwrap_or_else(|| parse_layout(DEFAULT_LAYOUT).unwrap());
    let left_tabs = Rc::new(VecModel::from(layout.left_tabs.iter().map(SharedString::from).collect::<Vec<_>>()));
    let right_tabs = Rc::new(VecModel::from(layout.right_tabs.iter().map(SharedString::from).collect::<Vec<_>>()));
    app.set_left_tabs(ModelRc::from(left_tabs.clone()));
    app.set_right_tabs(ModelRc::from(right_tabs.clone()));
    app.set_left_width(layout.left);
    app.set_right_width(layout.right);
    app.set_status("Ctrl+K: command palette".into());
    // Opens the palette with this query at start, so a screenshot shows the filtered list.
    let palette_query = std::env::args().skip_while(|a| a != "--palette").nth(1);

    let tm = Instant::now();
    let pyramid = Pyramid::procedural(IMAGE[0] as u32, IMAGE[1] as u32);
    pyramid.build_all_levels();
    eprintln!("image and mips in {:.0} ms", tm.elapsed().as_secs_f64() * 1000.0);
    let state = Rc::new(RefCell::new(CanvasState {
        pyramid,
        cache: TileCache::new(renderer::SLOTS, 32),
        renderer: None,
        targets: vec![],
        next: 0,
        view: View::fit(IMAGE, [1200.0, 1000.0]),
        bench,
        frame: 0,
        last: None,
        intervals: vec![],
        start: Instant::now(),
    }));

    // Palette.
    let registry = Rc::new(slice_registry());
    let results = Rc::new(VecModel::<Cmd>::default());
    app.set_results(ModelRc::from(results.clone()));
    let focus_group = Rc::new(std::cell::Cell::new(0));
    {
        let (registry, results) = (registry.clone(), results.clone());
        app.on_query_changed(move |q: SharedString| {
            results.set_vec(registry.filter(&q).into_iter().take(8).map(|c| Cmd { id: c.id.into(), title: c.title.into() }).collect::<Vec<_>>());
        });
    }
    if let Some(q) = &palette_query {
        app.set_palette_open(true);
        app.set_query(q.into());
        app.invoke_query_changed(q.into());
    }
    {
        let fg = focus_group.clone();
        app.on_focus_group(move |g| fg.set(g));
    }
    let run = {
        let (weak, state, left_tabs, right_tabs, fg) = (app.as_weak(), state.clone(), left_tabs.clone(), right_tabs.clone(), focus_group.clone());
        Rc::new(move |id: &str| {
            let app = weak.unwrap();
            let mut s = state.borrow_mut();
            let size = s.view.size;
            let center = [size[0] / 2.0, size[1] / 2.0];
            match id {
                "view.zoom_in" => s.view.zoom_at(1.25, center),
                "view.zoom_out" => s.view.zoom_at(0.8, center),
                "view.fit" => s.view = View::fit(IMAGE, size),
                "view.actual_size" => s.view.zoom = 1.0,
                "layout.save" => {
                    let join = |m: &VecModel<SharedString>| m.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("|");
                    let txt = format!("left={};right={};L={};R={}", app.get_left_width(), app.get_right_width(), join(&left_tabs), join(&right_tabs));
                    let msg = match std::fs::write(LAYOUT_FILE, &txt) {
                        Ok(()) => format!("layout saved: {txt}"),
                        Err(e) => format!("layout save failed: {e}"),
                    };
                    app.set_status(msg.into());
                }
                "layout.reset" => {
                    let l = parse_layout(DEFAULT_LAYOUT).unwrap();
                    left_tabs.set_vec(l.left_tabs.iter().map(SharedString::from).collect::<Vec<_>>());
                    right_tabs.set_vec(l.right_tabs.iter().map(SharedString::from).collect::<Vec<_>>());
                    app.set_left_width(l.left);
                    app.set_right_width(l.right);
                    app.set_left_active(0);
                    app.set_right_active(0);
                }
                "layout.move_tab" => {
                    let (from, to, active) = if fg.get() == 0 { (&left_tabs, &right_tabs, app.get_left_active()) } else { (&right_tabs, &left_tabs, app.get_right_active()) };
                    if from.row_count() > 1 {
                        let tab = from.remove(active as usize);
                        to.push(tab.clone());
                        app.set_left_active(0);
                        app.set_right_active(0);
                        app.set_status(format!("moved tab {tab}").into());
                    } else {
                        app.set_status("a group keeps at least one tab".into());
                    }
                }
                _ => {}
            }
            app.set_palette_open(false);
            app.window().request_redraw();
        })
    };
    {
        let run = run.clone();
        app.on_run(move |id: SharedString| run(&id));
    }
    {
        let (run, registry, weak) = (run.clone(), registry.clone(), app.as_weak());
        app.on_run_first(move || {
            let q = weak.unwrap().get_query();
            if let Some(c) = registry.filter(&q).first() {
                run(c.id);
            }
        });
    }
    {
        let (state, weak) = (state.clone(), app.as_weak());
        app.on_pan(move |dx, dy| {
            let app = weak.unwrap();
            let sf = app.window().scale_factor() as f64;
            state.borrow_mut().view.pan_screen(dx as f64 * sf, dy as f64 * sf);
            app.window().request_redraw();
        });
    }
    {
        let (state, weak) = (state.clone(), app.as_weak());
        app.on_zoom(move |steps, x, y| {
            let app = weak.unwrap();
            let sf = app.window().scale_factor() as f64;
            state.borrow_mut().view.zoom_at(1.25f64.powf(steps as f64), [x as f64 * sf, y as f64 * sf]);
            app.window().request_redraw();
        });
    }

    // Canvas: render offscreen with Slint's device before each frame, import as an image.
    {
        let (state, weak) = (state.clone(), app.as_weak());
        app.window().set_rendering_notifier(move |rs, api| {
            let (slint::RenderingState::BeforeRendering, slint::GraphicsAPI::WGPU30 { device, queue, .. }) = (rs, api) else { return };
            let Some(app) = weak.upgrade() else { return };
            let mut s = state.borrow_mut();
            let s = &mut *s;
            let sf = app.window().scale_factor();
            let w = ((app.get_canvas_width() * sf) as u32).max(1);
            let h = ((app.get_canvas_height() * sf) as u32).max(1);
            if s.renderer.is_none() {
                s.renderer = Some(renderer::TileRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm));
            }
            if s.targets.first().map(|t| (t.width(), t.height())) != Some((w, h)) {
                s.targets = (0..2)
                    .map(|_| {
                        device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("canvas target"),
                            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        })
                    })
                    .collect();
            }
            let size = [w as f64, h as f64];
            s.view.size = size;
            let view = if s.bench { bench_view(s.frame, IMAGE, size) } else { s.view };
            let plan = s.cache.plan(&s.pyramid, &view);
            let r = s.renderer.as_mut().unwrap();
            r.prepare(&queue, &s.pyramid, &plan, [w as f32, h as f32]);
            let target = s.targets[s.next].clone();
            s.next = 1 - s.next;
            let tv = target.create_view(&wgpu::TextureViewDescriptor::default());
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                // Target is Rgba8Unorm (no encode on write), so the token's sRGB value goes in as is.
                let [cr, cg, cb] = Tokens::builtin().color("canvas.surround");
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &tv,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: cr as f64, g: cg as f64, b: cb as f64, a: 1.0 }), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                r.draw(&mut pass);
            }
            queue.submit(Some(enc.finish()));
            match slint::Image::try_from(target) {
                Ok(img) => app.set_canvas_image(img),
                Err(e) => eprintln!("texture import failed: {e:?}"),
            }

            if s.bench {
                let now = Instant::now();
                if let Some(prev) = s.last.replace(now) {
                    s.intervals.push((now - prev).as_secs_f64() * 1000.0);
                }
                if s.frame == 0 {
                    eprintln!("first frame at {:.0} ms", s.start.elapsed().as_secs_f64() * 1000.0);
                }
                s.frame += 1;
                if s.frame == 300 {
                    if let Some(path) = std::env::args().skip_while(|a| a != "--shot").nth(1) {
                        let weak = app.as_weak();
                        // Snapshot after this frame finishes, outside the rendering notifier.
                        slint::Timer::single_shot(std::time::Duration::from_millis(1), move || {
                            let app = weak.unwrap();
                            match app.window().take_snapshot() {
                                Ok(buf) => {
                                    let f = std::fs::File::create(&path).unwrap();
                                    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), buf.width(), buf.height());
                                    enc.set_color(png::ColorType::Rgba);
                                    enc.set_depth(png::BitDepth::Eight);
                                    enc.write_header().unwrap().write_image_data(buf.as_bytes()).unwrap();
                                    eprintln!("screenshot saved to {path}");
                                }
                                Err(e) => eprintln!("snapshot failed: {e}"),
                            }
                        });
                    }
                }
                if s.frame >= BENCH_FRAMES {
                    let st = frame_stats(s.intervals.clone());
                    println!("slice-slint frames={}", st.count);
                    println!("  frame interval ms: p50 {:.2} p95 {:.2} p99 {:.2} max {:.2}, dropped (>1.5x median): {}", st.p50, st.p95, st.p99, st.max, st.dropped);
                    let _ = slint::quit_event_loop();
                    return;
                }
                app.window().request_redraw();
            }
        })?;
    }

    app.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_text_parses() {
        let l = parse_layout("left=300;right=280;L=Layers;R=Properties|Info|History").unwrap();
        assert_eq!((l.left, l.right), (300.0, 280.0));
        assert_eq!(l.right_tabs, ["Properties", "Info", "History"]);
        assert!(parse_layout("left=x;L=A;R=B").is_none());
        assert!(parse_layout("left=300").is_none());
    }
}
