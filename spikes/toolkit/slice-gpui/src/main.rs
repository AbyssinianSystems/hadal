//! GPUI slice (git main): canvas and frame benchmark only, on a timebox.
//! On Windows GPUI renders with DirectX 11 and has no hook for external GPU content
//! (`paint_surface` is macOS-only), so the canvas cannot use our wgpu renderer. Instead each
//! resident tile becomes a GPUI `RenderImage` (CPU BGRA) that GPUI uploads to its own sprite
//! atlas; canvas-core still decides which tiles to show and the coarser-level fallback.
//!   slice-gpui [--bench]

use canvas_core::{bench_view, frame_stats, Pyramid, TileCache, TileKey, View, BENCH_FRAMES, TILE};
use gpui::{
    canvas, div, point, prelude::*, px, rgb, size, App, Bounds, Context, Corners, RenderImage, Window, WindowBounds, WindowOptions,
};
use gpui_platform::application;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use tokens::Tokens;

const IMAGE: [f64; 2] = [10_000.0, 10_000.0];

struct CanvasState {
    pyramid: Pyramid,
    cache: TileCache,
    images: HashMap<u32, Arc<RenderImage>>,
    view: View,
    bench: bool,
    frame: u32,
    last: Option<Instant>,
    intervals: Vec<f64>,
    convert_ms: Vec<f64>,
    start: Instant,
}

fn tile_image(pyr: &Pyramid, key: TileKey) -> Arc<RenderImage> {
    // GPUI wants BGRA.
    let mut buf = pyr.tile(key).to_vec();
    for px in buf.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let img = image::RgbaImage::from_raw(TILE, TILE, buf).unwrap();
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

struct Slice {
    state: Rc<RefCell<CanvasState>>,
    tokens: Tokens,
}

fn hex(t: &Tokens, name: &str) -> gpui::Rgba {
    let [r, g, b] = t.color(name);
    rgb(((r * 255.0) as u32) << 16 | ((g * 255.0) as u32) << 8 | (b * 255.0) as u32)
}

impl Render for Slice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        {
            let mut s = self.state.borrow_mut();
            if s.bench {
                let now = Instant::now();
                if let Some(prev) = s.last.replace(now) {
                    s.intervals.push((now - prev).as_secs_f64() * 1000.0);
                } else {
                    eprintln!("first frame at {:.0} ms", s.start.elapsed().as_secs_f64() * 1000.0);
                }
                s.frame += 1;
                if s.frame == 300 {
                    #[cfg(windows)]
                    if let Some(path) = std::env::args().skip_while(|a| a != "--shot").nth(1) {
                        match shot::capture_own_window("slice-gpui", &path) {
                            Ok(()) => eprintln!("screenshot saved to {path}"),
                            Err(e) => eprintln!("screenshot failed: {e}"),
                        }
                    }
                }
                if s.frame >= BENCH_FRAMES {
                    let st = frame_stats(s.intervals.clone());
                    let cv = frame_stats(s.convert_ms.clone());
                    println!("slice-gpui frames={}", st.count);
                    println!("  frame interval ms: p50 {:.2} p95 {:.2} p99 {:.2} max {:.2}, dropped (>1.5x median): {}", st.p50, st.p95, st.p99, st.max, st.dropped);
                    println!("  tile RGBA->BGRA image build ms: p50 {:.3} p99 {:.3} max {:.3}", cv.p50, cv.p99, cv.max);
                    cx.quit();
                }
                window.request_animation_frame();
            }
        }
        let t = &self.tokens;
        let state = self.state.clone();
        let panel = |name: &'static str| {
            div().w(px(340.0)).h_full().bg(hex(t, "surface.1")).p(px(t.space(4))).text_color(hex(t, "text.secondary")).text_size(px(t.text_size("body"))).child(name)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(hex(t, "bg.app"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .gap(px(4.0))
                    .child(panel("Layers panel"))
                    .child(
                        div().flex_1().h_full().bg(hex(t, "canvas.surround")).child(
                            canvas(
                                |_, _, _| {},
                                move |bounds: Bounds<gpui::Pixels>, _, window: &mut Window, _cx: &mut App| {
                                    let mut s = state.borrow_mut();
                                    let s = &mut *s;
                                    let sf = window.scale_factor() as f64;
                                    let (bw, bh) = (f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64);
                                    let size_px = [bw * sf, bh * sf];
                                    s.view.size = size_px;
                                    let view = if s.bench { bench_view(s.frame, IMAGE, size_px) } else { s.view };
                                    let plan = s.cache.plan(&s.pyramid, &view);
                                    let tc = Instant::now();
                                    for &(slot, key) in &plan.uploads {
                                        let img = tile_image(&s.pyramid, key);
                                        if let Some(old) = s.images.insert(slot, img) {
                                            let _ = window.drop_image(old);
                                        }
                                    }
                                    if s.bench {
                                        s.convert_ms.push(tc.elapsed().as_secs_f64() * 1000.0);
                                    }
                                    let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                                    let k = sf as f32;
                                    for q in &plan.quads {
                                        let Some(img) = s.images.get(&q.slot) else { continue };
                                        let (x0, y0, x1, y1) = (q.rect[0] / k + ox, q.rect[1] / k + oy, q.rect[2] / k + ox, q.rect[3] / k + oy);
                                        // Full extent of the source tile, so the sub-rectangle lands in place.
                                        let fw = (x1 - x0) / (q.uv[2] - q.uv[0]);
                                        let fh = (y1 - y0) / (q.uv[3] - q.uv[1]);
                                        let img_bounds = Bounds { origin: point(px(x0 - q.uv[0] * fw), px(y0 - q.uv[1] * fh)), size: size(px(fw), px(fh)) };
                                        let quad = Bounds { origin: point(px(x0), px(y0)), size: size(px(x1 - x0), px(y1 - y0)) }.intersect(&bounds);
                                        let _ = window.paint_image(quad, img_bounds, Corners::default(), img.clone(), 0, false);
                                    }
                                },
                            )
                            .size_full(),
                        ),
                    )
                    .child(panel("Properties panel")),
            )
            .child(div().h(px(24.0)).bg(hex(t, "surface.1")).px(px(t.space(4))).text_color(hex(t, "text.secondary")).text_size(px(t.text_size("ui"))).child("GPUI slice: canvas and frame benchmark only"))
    }
}

fn main() {
    let bench = std::env::args().any(|a| a == "--bench");
    let tm = Instant::now();
    let pyramid = Pyramid::procedural(IMAGE[0] as u32, IMAGE[1] as u32);
    pyramid.build_all_levels();
    eprintln!("image and mips in {:.0} ms", tm.elapsed().as_secs_f64() * 1000.0);
    let state = Rc::new(RefCell::new(CanvasState {
        pyramid,
        cache: TileCache::new(1024, 32),
        images: HashMap::new(),
        view: View::fit(IMAGE, [1200.0, 1000.0]),
        bench,
        frame: 0,
        last: None,
        intervals: vec![],
        convert_ms: vec![],
        start: Instant::now(),
    }));
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1920.0), px(1080.0)), cx);
        let state = state.clone();
        cx.open_window(WindowOptions { titlebar: Some(gpui::TitlebarOptions { title: Some("slice-gpui".into()), ..Default::default() }), window_bounds: Some(WindowBounds::Windowed(bounds)), focus: true, ..Default::default() }, move |_, cx| {
            cx.new(|_| Slice { state: state.clone(), tokens: Tokens::builtin() })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// Captures this app's own window (found by title) with PrintWindow(PW_RENDERFULLCONTENT).
/// GPUI's screenshot API is only in its test and headless contexts.
#[cfg(windows)]
mod shot {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Storage::Xps::PrintWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetClientRect};

    pub fn capture_own_window(title: &str, path: &str) -> Result<(), String> {
        unsafe {
            let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
            let hwnd = FindWindowW(std::ptr::null(), wide.as_ptr());
            if hwnd.is_null() {
                return Err("window not found".into());
            }
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetClientRect(hwnd, &mut rc);
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp);
            // 1 = PW_CLIENTONLY, 2 = PW_RENDERFULLCONTENT (needed for DirectX content).
            let ok = PrintWindow(hwnd, mem, 1 | 2);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut px = vec![0u8; (w * h * 4) as usize];
            GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
            SelectObject(mem, old);
            DeleteObject(bmp);
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
            if ok == 0 {
                return Err("PrintWindow failed".into());
            }
            for p in px.chunks_exact_mut(4) {
                p.swap(0, 2);
                p[3] = 255;
            }
            let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
            let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().and_then(|mut wr| wr.write_image_data(&px)).map_err(|e| e.to_string())
        }
    }
}
