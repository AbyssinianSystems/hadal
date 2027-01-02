// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The canvas: `gpu_canvas` drawn through iced's shader widget.
//!
//! Input becomes commands: a drag runs `view.pan`, the wheel runs `view.zoom_at`. The view itself lives
//! in the document (core); this module only reads it. With a painting tool a left drag is a stroke
//! ([`painting`]), with the crop tool it marks a rectangle ([`crop`]), with a
//! selection tool a shape ([`select`]), and the middle button, or the left one with Space held, still pans.

use super::{Message, crop, painting, pen, select};
use abyss_hadal_core::frames::Frames;
use abyss_hadal_core::{Image, Invocation, Outline, Value, View};
use abyss_hadal_log::TIMING_TARGET;
use gpu_canvas::render::{CanvasFrame, CanvasId, CanvasRenderer, Checker, FrameInfo, LineStyle, Lines};
use iced::widget::shader;
use iced::{Rectangle, keyboard, mouse, window};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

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
    /// Whether a left drag paints.
    pub paints: bool,
    /// Whether it marks a rectangle to crop to.
    pub crops: bool,
    /// What the left button does for a selection tool, if one is in hand.
    pub selects: Option<select::By>,
    /// Where the document's selection ends.
    pub outline: Outline,
    /// The shape under way with such a tool: lines, in the image's pixels.
    pub shape: Arc<[[f32; 4]]>,
    /// How both look; sizes in logical pixels.
    pub lines: LineStyle,
    /// Something lies over the window. It lets the middle button through.
    pub covered: bool,
    /// Told where the canvas is, and whether it takes a pen there.
    pub pens: (Arc<pen::Place>, bool),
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
    drag: Option<Drag>,
    /// The Space bar is down.
    space: bool,
    size: Option<[f32; 2]>,
    /// Image, its pyramid's generation (it counts edits that keep the image id) and view of the
    /// last frame seen, to ask for one more frame after a change (the frame that shows the
    /// change sets `pending`).
    seen: Option<(u64, u64, View)>,
}

/// A button is down that went down on the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// With which button, and where the pointer was last.
    Pan(mouse::Button, iced::Point),
    Paint,
    Crop,
    Select,
}

impl Default for State {
    fn default() -> State {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        State { id: CanvasId(NEXT.fetch_add(1, Ordering::Relaxed)), drag: None, space: false, size: None, seen: None }
    }
}

const SPACE: keyboard::Key = keyboard::Key::Named(keyboard::key::Named::Space);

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
        let ev = match event {
            iced::Event::Mouse(ev) => ev,
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key: SPACE, .. }) => {
                state.space = true;
                self.pens.0.space(true);
                return None;
            }
            iced::Event::Keyboard(keyboard::Event::KeyReleased { key: SPACE, .. }) => {
                state.space = false;
                self.pens.0.space(false);
                return Some(shader::Action::request_redraw());
            }
            // The window that has the focus now hears of the releases.
            iced::Event::Window(window::Event::Unfocused) => {
                (state.space, state.drag) = (false, None);
                self.pens.0.space(false);
                return Some(shader::Action::request_redraw());
            }
            _ => return None,
        };
        // The document's view was computed for the last reported size, which is this one by now.
        let on_image = |p: iced::Point| self.view.screen_to_image([p.x.into(), p.y.into()]);
        let paint = |msg| Some(shader::Action::publish(Message::Paint(msg)).and_capture());
        let select = |msg| Some(shader::Action::publish(Message::Select(msg)).and_capture());
        let mark = |msg| Some(shader::Action::publish(Message::Crop(msg)).and_capture());
        match ev {
            mouse::Event::ButtonPressed(button @ (mouse::Button::Left | mouse::Button::Middle)) => {
                if self.covered || state.drag.is_some() {
                    return None;
                }
                let at = cursor.position_in(bounds)?;
                if self.paints && *button == mouse::Button::Left && !state.space {
                    state.drag = Some(Drag::Paint);
                    return paint(painting::Msg::Begin(on_image(at), Instant::now()));
                }
                if self.crops && *button == mouse::Button::Left && !state.space {
                    state.drag = Some(Drag::Crop);
                    return mark(crop::Msg::Begin(on_image(at)));
                }
                if let Some(by) = self.selects.filter(|_| *button == mouse::Button::Left && !state.space) {
                    state.drag = (by == select::By::Drag).then_some(Drag::Select);
                    return select(select::Msg::Begin(on_image(at), Instant::now()));
                }
                state.drag = Some(Drag::Pan(*button, at));
                Some(shader::Action::capture())
            }
            mouse::Event::ButtonReleased(button) => {
                let with = match state.drag? {
                    Drag::Pan(with, _) => with,
                    Drag::Paint | Drag::Crop | Drag::Select => mouse::Button::Left,
                };
                state.drag.take_if(|_| with == *button);
                None
            }
            mouse::Event::CursorMoved { .. } => {
                let Some(drag) = state.drag else {
                    let clicked = !self.covered && self.selects == Some(select::By::Clicks { begun: true });
                    let at = cursor.position_in(bounds).filter(|_| clicked)?;
                    return Some(shader::Action::publish(Message::Select(select::Msg::Move(on_image(at)))));
                };
                // A drag goes on when the cursor leaves the canvas.
                let to = cursor.position()? - iced::Vector::new(bounds.x, bounds.y);
                let (button, from) = match drag {
                    Drag::Pan(button, from) => (button, from),
                    Drag::Paint => return paint(painting::Msg::Move(on_image(to), Instant::now())),
                    Drag::Crop => return mark(crop::Msg::Move(on_image(to))),
                    Drag::Select => return select(select::Msg::Move(on_image(to))),
                };
                state.drag = Some(Drag::Pan(button, to));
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

    fn mouse_interaction(&self, state: &State, bounds: Rectangle, cursor: mouse::Cursor) -> mouse::Interaction {
        match state.drag {
            Some(Drag::Pan(..)) => mouse::Interaction::Grabbing,
            Some(Drag::Paint | Drag::Crop | Drag::Select) => mouse::Interaction::Crosshair,
            None if self.covered || !(self.paints || self.crops || self.selects.is_some()) || !cursor.is_over(bounds) => {
                mouse::Interaction::default()
            }
            None if state.space => mouse::Interaction::Grab,
            None => mouse::Interaction::Crosshair,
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
            outline: self.outline.clone(),
            shape: self.shape.clone(),
            lines: self.lines,
            pens: self.pens.clone(),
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
    outline: Outline,
    shape: Arc<[[f32; 4]]>,
    lines: LineStyle,
    pens: (Arc<pen::Place>, bool),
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
        let (place, takes) = &self.pens;
        place.draw(bounds, scale, *takes);
        let _span = tracing::info_span!(target: TIMING_TARGET, "canvas prepare").entered();
        let at = std::time::Instant::now();
        p.0.checker = Some(Checker { size: self.checker.size * scale as f32, ..self.checker });
        // An engine edit keeps the image id: only the tiles it changed upload again (ADR-029).
        p.0.invalidate_changed(self.image.id, &self.image.pyramid);
        let show = CanvasFrame { canvas: self.id, pyramid: &self.image.pyramid, image: self.image.id, view, surround: self.surround };
        p.0.prepare(device, queue, &show);
        p.0.set_origin(queue, self.id, [(bounds.x as f64 * scale) as f32, (bounds.y as f64 * scale) as f32]);
        let around = || {
            let sides = |l: &Vec<[i32; 2]>| {
                let at = |i: usize| l[i % l.len()].map(|v| v as f32);
                (0..l.len()).map(|i| [at(i)[0], at(i)[1], at(i + 1)[0], at(i + 1)[1]]).collect::<Vec<_>>()
            };
            self.outline.loops().iter().flat_map(sides).collect()
        };
        let style = LineStyle { width: (self.lines.width * scale as f32).round(), dash: self.lines.dash * scale as f32, ..self.lines };
        let all = [
            Lines { key: Some(self.outline.id()), segments: &around },
            // An empty one is the same in every frame.
            Lines { key: self.shape.is_empty().then_some(0), segments: &|| self.shape.to_vec() },
        ];
        p.0.set_lines(device, queue, self.id, &view, &style, &all);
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
            paints: true,
            crops: false,
            selects: None,
            outline: Outline::default(),
            shape: Arc::default(),
            lines: LineStyle { light: [1.0; 3], dark: [0.0; 3], width: 1.0, dash: 4.0 },
            covered: false,
            pens: Default::default(),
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

    /// What the canvas does with each event at a place in the window: `begin` or `move` and where on the
    /// image, or the command it runs.
    fn does(c: &Canvas, state: &mut State, at: [f32; 2], event: iced::Event) -> Option<String> {
        let cursor = mouse::Cursor::Available(at.into());
        match c.update(state, &event, BOUNDS, cursor)?.into_inner().0? {
            Message::Paint(painting::Msg::Begin(at, _)) => Some(format!("begin {at:?}")),
            Message::Paint(painting::Msg::Move(at, _)) => Some(format!("move {at:?}")),
            Message::Crop(crop::Msg::Begin(at)) => Some(format!("mark {at:?}")),
            Message::Crop(crop::Msg::Move(at)) => Some(format!("to {at:?}")),
            Message::Run(inv) => Some(inv.id),
            m => panic!("{m:?}"),
        }
    }

    #[test]
    fn a_left_drag_paints_and_the_others_pan() {
        use mouse::Button::{self, Left, Middle};
        let press = |b: Button| iced::Event::Mouse(mouse::Event::ButtonPressed(b));
        let release = |b: Button| iced::Event::Mouse(mouse::Event::ButtonReleased(b));
        let moved = || iced::Event::Mouse(mouse::Event::CursorMoved { position: iced::Point::ORIGIN });
        let key = |down: bool| {
            let (key, location) = (SPACE, keyboard::Location::Standard);
            let physical_key = keyboard::key::Physical::Code(keyboard::key::Code::Space);
            let modifiers = keyboard::Modifiers::empty();
            iced::Event::Keyboard(if down {
                keyboard::Event::KeyPressed { modified_key: key.clone(), key, physical_key, location, modifiers, text: None, repeat: false }
            } else {
                keyboard::Event::KeyReleased { modified_key: key.clone(), key, physical_key, location, modifiers }
            })
        };
        let mut c = canvas(Image::new(1, Pyramid::from_rgba8(4, 4, &[0; 64])));
        c.view.zoom = 2.0;
        let mut state = State { size: Some([64.0, 64.0]), ..State::default() };
        let s = &mut state;
        assert_eq!(does(&c, s, [32.0, 32.0], press(Left)).unwrap(), "begin [2.0, 2.0]");
        assert_eq!(does(&c, s, [32.0, 32.0], press(Middle)), None, "one drag at a time");
        assert_eq!(does(&c, s, [32.0, 32.0], release(Middle)), None);
        assert_eq!(does(&c, s, [34.0, 70.0], moved()).unwrap(), "move [3.0, 21.0]", "also outside the canvas");
        assert_eq!(does(&c, s, [34.0, 70.0], release(Left)), None);
        assert_eq!(does(&c, s, [34.0, 34.0], moved()), None);

        does(&c, s, [9.0, 9.0], press(Middle));
        assert_eq!(does(&c, s, [10.0, 9.0], moved()).unwrap(), "view.pan");
        does(&c, s, [9.0, 9.0], release(Middle));

        let takes_pen = || {
            c.pens.0.draw(&BOUNDS, 1.0, true);
            c.pens.0.reads([9.0, 9.0])
        };
        assert!(takes_pen());
        does(&c, s, [9.0, 9.0], key(true));
        assert!(!c.pens.0.reads([9.0, 9.0]) && !takes_pen(), "a pen would paint where the mouse pans");
        does(&c, s, [9.0, 9.0], press(Left));
        does(&c, s, [9.0, 9.0], key(false));
        assert_eq!(does(&c, s, [10.0, 9.0], moved()).unwrap(), "view.pan", "until the button is up");
        does(&c, s, [9.0, 9.0], release(Left));
        assert!(takes_pen());

        does(&c, s, [9.0, 9.0], key(true));
        does(&c, s, [9.0, 9.0], iced::Event::Window(window::Event::Unfocused));
        assert!(takes_pen());
        assert!(does(&c, s, [9.0, 9.0], press(Left)).unwrap().starts_with("begin"), "Space was let go in another window");
        does(&c, s, [9.0, 9.0], release(Left));

        c.covered = true;
        does(&c, s, [9.0, 9.0], press(Middle));
        assert_eq!(does(&c, s, [10.0, 9.0], moved()), None);
        (c.covered, c.paints) = (false, false);
        does(&c, s, [9.0, 9.0], press(Left));
        assert_eq!(does(&c, s, [10.0, 9.0], moved()).unwrap(), "view.pan", "the hand tool");
        does(&c, s, [9.0, 9.0], release(Left));

        c.crops = true;
        assert_eq!(does(&c, s, [32.0, 32.0], press(Left)).unwrap(), "mark [2.0, 2.0]");
        assert_eq!(does(&c, s, [34.0, 70.0], moved()).unwrap(), "to [3.0, 21.0]");
        does(&c, s, [34.0, 70.0], release(Left));
        does(&c, s, [9.0, 9.0], press(Middle));
        assert_eq!(does(&c, s, [10.0, 9.0], moved()).unwrap(), "view.pan");
    }

    /// iced makes one state per canvas widget. Two on screen need different ids, or the second
    /// draws over the first (issue #45).
    #[test]
    fn each_canvas_widget_has_its_own_id() {
        assert_ne!(State::default().id, State::default().id);
    }
}
