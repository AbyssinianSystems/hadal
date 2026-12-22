// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The canvas: `gpu_canvas` drawn through iced's shader widget.
//!
//! Input becomes commands: a left drag runs `view.pan`, the wheel runs `view.zoom_at`. The view
//! itself lives in the document (core); this module only reads it.

use super::Message;
use abyss_hadal_core::frames::Frames;
use abyss_hadal_core::{Image, Invocation, Value, View};
use abyss_hadal_log::TIMING_TARGET;
use gpu_canvas::render::{CanvasFrame, CanvasId, CanvasRenderer, Checker, FrameInfo};
use iced::widget::shader;
use iced::{Rectangle, mouse};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// One `prepare` call, for `--bench`: when it started, how long it took on the render thread,
/// and the renderer's numbers.
#[derive(Clone, Copy, Debug)]
pub struct Prepared {
    pub at: std::time::Instant,
    pub ms: f64,
    pub info: FrameInfo,
}

/// Per-frame renderer numbers, shared with the app for `--bench`.
pub type FrameLog = Arc<Mutex<Vec<Prepared>>>;

pub struct Canvas {
    pub image: Image,
    /// In logical pixels.
    pub view: View,
    /// Linear RGBA.
    pub surround: [f64; 4],
    /// Behind transparent pixels; `size` in logical pixels.
    pub checker: Checker,
    pub log: Option<FrameLog>,
    /// Work the renderer still owes after its last frame: tiles waiting on mips, invalidated
    /// tiles not yet re-uploaded, tiles over the upload budget. Written by `prepare`, read here
    /// to keep frames coming until it reaches zero, so a still window still receives tiles that
    /// finish building in the background.
    pub pending: Arc<AtomicUsize>,
    /// The frame watchdog: told when a redraw starts, when another is wanted, and each `prepare`.
    pub frames: Arc<Frames>,
}

/// iced keeps one per canvas on screen, from frame to frame, so it carries the canvas's id.
pub struct State {
    id: CanvasId,
    drag: Option<iced::Point>,
    size: Option<[f32; 2]>,
    /// Image, its pyramid's generation (it counts edits that keep the image id) and view of the
    /// last frame seen, to ask for one more frame after a change (the frame that shows the
    /// change sets `pending`).
    seen: Option<(u64, u64, View)>,
}

impl Default for State {
    fn default() -> State {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        State { id: CanvasId(NEXT.fetch_add(1, Ordering::Relaxed)), drag: None, size: None, seen: None }
    }
}

fn run(id: &str, args: &[(&str, f64)]) -> Message {
    Message::Run(args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, Value::Float(*v))))
}

impl shader::Program<Message> for Canvas {
    type State = State;
    type Primitive = Primitive;

    fn update(&self, state: &mut State, event: &iced::Event, bounds: Rectangle, cursor: mouse::Cursor) -> Option<shader::Action<Message>> {
        if let iced::Event::Window(iced::window::Event::RedrawRequested(at)) = event {
            self.frames.redraw(*at);
        }
        let size = [bounds.width, bounds.height];
        if state.size != Some(size) {
            state.size = Some(size);
            return Some(shader::Action::publish(Message::CanvasSize(size)));
        }
        if let iced::Event::Window(iced::window::Event::RedrawRequested(_)) = event {
            let now = (self.image.id, self.image.pyramid.generation, self.view);
            let changed = state.seen != Some(now);
            state.seen = Some(now);
            let again = changed || self.pending.load(Ordering::Relaxed) > 0;
            if again {
                self.frames.again();
            }
            return again.then(shader::Action::request_redraw);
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
                let from = state.drag?;
                // Keep panning when the cursor leaves the canvas mid-drag.
                let to = cursor.position()? - iced::Vector::new(bounds.x, bounds.y);
                state.drag = Some(to);
                Some(
                    shader::Action::publish(run("view.pan", &[("dx", (to.x - from.x) as f64), ("dy", (to.y - from.y) as f64)]))
                        .and_capture(),
                )
            }
            mouse::Event::WheelScrolled { delta } => {
                let at = cursor.position_in(bounds)?;
                let steps = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y as f64,
                    mouse::ScrollDelta::Pixels { y, .. } => *y as f64 / 50.0,
                };
                let factor = 1.25f64.powf(steps).clamp(1.0 / 64.0, 64.0);
                Some(
                    shader::Action::publish(run("view.zoom_at", &[("factor", factor), ("x", at.x as f64), ("y", at.y as f64)]))
                        .and_capture(),
                )
            }
            _ => None,
        }
    }

    fn draw(&self, state: &State, _cursor: mouse::Cursor, bounds: Rectangle) -> Primitive {
        // The document's view was computed for the last reported size; use the drawn size.
        let view = View { size: [bounds.width as f64, bounds.height as f64], ..self.view };
        Primitive {
            id: state.id,
            image: self.image.clone(),
            view,
            surround: self.surround,
            checker: self.checker,
            log: self.log.clone(),
            pending: self.pending.clone(),
            frames: self.frames.clone(),
        }
    }
}

pub struct Primitive {
    id: CanvasId,
    image: Image,
    view: View,
    surround: [f64; 4],
    checker: Checker,
    log: Option<FrameLog>,
    pending: Arc<AtomicUsize>,
    frames: Arc<Frames>,
}

impl std::fmt::Debug for Primitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("canvas::Primitive").field("image", &self.image).field("view", &self.view).finish()
    }
}

pub struct Pipeline(CanvasRenderer);

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Pipeline {
        Pipeline(CanvasRenderer::new(device, format))
    }
}

impl shader::Primitive for Primitive {
    type Pipeline = Pipeline;

    fn prepare(&self, p: &mut Pipeline, device: &wgpu::Device, queue: &wgpu::Queue, bounds: &Rectangle, viewport: &shader::Viewport) {
        // The renderer works in physical pixels; iced sets the pass viewport to these bounds.
        let scale = viewport.scale_factor() as f64;
        let view = self.view.scaled(scale);
        let _span = tracing::info_span!(target: TIMING_TARGET, "canvas prepare").entered();
        let at = std::time::Instant::now();
        p.0.checker = Some(Checker { size: self.checker.size * scale as f32, ..self.checker });
        // An engine edit keeps the image id: only the tiles it changed upload again (ADR-029).
        p.0.invalidate_changed(self.image.id, &self.image.pyramid);
        let show = CanvasFrame { canvas: self.id, pyramid: &self.image.pyramid, image: self.image.id, view, surround: self.surround };
        p.0.prepare(device, queue, &show);
        p.0.set_origin(queue, self.id, [(bounds.x as f64 * scale) as f32, (bounds.y as f64 * scale) as f32]);
        let last = p.0.last;
        self.pending.store(last.unbuilt + last.stale + last.deferred, Ordering::Relaxed);
        let took = at.elapsed();
        self.frames.prepare(took, last.uploads);
        if let Some(log) = &self.log {
            log.lock().unwrap().push(Prepared { at, ms: took.as_secs_f64() * 1000.0, info: last });
        }
    }

    fn draw(&self, p: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        p.0.draw(self.id, pass);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use abyss_hadal_core::Pyramid;
    use iced::widget::shader::Program;
    use iced::window::RedrawRequest;

    const BOUNDS: Rectangle = Rectangle { x: 0.0, y: 0.0, width: 64.0, height: 64.0 };

    fn canvas(image: Image) -> Canvas {
        Canvas {
            image,
            view: View { center: [2.0, 2.0], zoom: 1.0, size: [64.0, 64.0] },
            surround: [0.0; 4],
            checker: Checker { light: [0.0; 3], dark: [0.0; 3], size: 8.0 },
            log: None,
            pending: Arc::default(),
            frames: Arc::default(),
        }
    }

    /// Whether the canvas asks for another frame when iced draws one, with no input.
    fn wants_frame(c: &Canvas, state: &mut State) -> bool {
        let redraw = iced::Event::Window(iced::window::Event::RedrawRequested(std::time::Instant::now()));
        c.update(state, &redraw, BOUNDS, mouse::Cursor::Unavailable).is_some_and(|a| a.into_inner().1 == RedrawRequest::NextFrame)
    }

    /// A still window keeps drawing while the renderer owes tiles, and stops once it owes none
    /// (issue #39).
    #[test]
    fn frames_keep_coming_while_tiles_are_owed() {
        let c = canvas(Image::new(1, Pyramid::from_rgba8(4, 4, &[0; 64])));
        let mut state = State { size: Some([64.0, 64.0]), ..State::default() };
        assert!(wants_frame(&c, &mut state), "a new image gets a second frame, to read what the first one left owing");
        assert!(!wants_frame(&c, &mut state), "nothing owed: the window rests");
        c.pending.store(3, Ordering::Relaxed);
        assert!(wants_frame(&c, &mut state));
        assert!(wants_frame(&c, &mut state), "until the renderer catches up");
        c.pending.store(0, Ordering::Relaxed);
        assert!(!wants_frame(&c, &mut state));
    }

    /// An edit that keeps the image id and the view still gets the second frame: the first is the
    /// one that finds the stale tiles, after this check has already run.
    #[test]
    fn an_edit_under_the_same_image_id_gets_a_second_frame() {
        let mut pyr = Pyramid::from_rgba8(4, 4, &[0; 64]);
        let before = canvas(Image::new(1, pyr.snapshot()));
        let mut state = State { size: Some([64.0, 64.0]), ..State::default() };
        wants_frame(&before, &mut state);
        assert!(!wants_frame(&before, &mut state));
        pyr.write_rgba8(0, 0, 1, 1, &[255; 4]);
        let after = canvas(Image::new(1, pyr));
        assert!(wants_frame(&after, &mut state));
        assert!(!wants_frame(&after, &mut state));
    }

    /// iced makes one state per canvas widget. Two on screen need different ids, or the second
    /// draws over the first (issue #45).
    #[test]
    fn each_canvas_widget_has_its_own_id() {
        assert_ne!(State::default().id, State::default().id);
    }
}
