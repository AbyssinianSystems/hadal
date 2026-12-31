// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pen on the canvas (beta). The toolkit has no pressure or tilt to give, so `pen-input` reads the pen
//! from the system. What is here tells it where the canvas is, and turns what the pen did into the points of
//! a stroke. No real pen has been tried with it.

use super::{App, Message, painting};
use brush_model::Point;
use iced::advanced::widget::Id;
use iced::{Rectangle, Task, window};
use pen_input::{End, Event, Region, Sample, Unavailable};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// What the interface says about it.
pub const WARNING: &str = "Pen input is a beta: expect bugs, or that it does not work at all.";

#[derive(Clone, Debug)]
pub enum Msg {
    /// Whether the reader listens.
    Ready(Result<(), Unavailable>),
    /// All that the pen did since the last message, oldest first.
    Did(Vec<Event>),
}

/// Where the canvas was last drawn. The renderer writes it, as only it knows the window's scale.
#[derive(Debug, Default)]
pub struct Place {
    region: Arc<Region>,
    /// The canvas's top left in physical pixels, and how many of those are in a logical one.
    drawn: Mutex<([f64; 2], f64)>,
    /// The Space bar is down: a drag would pan, not paint.
    space: AtomicBool,
}

impl Place {
    /// `bounds` in logical pixels. `takes` is whether a pen that touches down there is ours.
    pub fn draw(&self, bounds: &Rectangle, scale: f64, takes: bool) {
        let [x, y, w, h] = [bounds.x, bounds.y, bounds.width, bounds.height].map(|v| f64::from(v) * scale);
        *self.drawn.lock().unwrap_or_else(PoisonError::into_inner) = ([x, y], scale);
        let takes = takes && !self.space.load(Ordering::Relaxed);
        self.region.set(takes.then_some([x, y, x + w, y + h]));
    }

    /// The Space bar went down or up. After the latter the canvas has to be drawn again.
    pub fn space(&self, down: bool) {
        self.space.store(down, Ordering::Relaxed);
        if down {
            self.region.set(None);
        }
    }

    /// Whether a pen that touches down there is ours.
    #[cfg(test)]
    pub fn reads(&self, at: [f64; 2]) -> bool {
        self.region.contains(at)
    }

    /// From physical pixels of the window to logical ones of the canvas.
    fn on_canvas(&self, at: [f64; 2]) -> [f64; 2] {
        let ([x, y], scale) = *self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        [(at[0] - x) / scale, (at[1] - y) / scale]
    }
}

#[derive(Default)]
pub struct Pen {
    pub place: Arc<Place>,
    /// `None` until the reader has answered.
    pub reader: Option<Result<(), Unavailable>>,
    stroke: Option<Held>,
    warned: bool,
}

/// The stroke that the pen is painting.
struct Held {
    /// The sample's time at its start, and the last point's in the stroke.
    began: f64,
    last: f32,
}

/// Starts reading pens. The window has to be open.
pub fn listen(app: &App) -> Task<Message> {
    let region = app.pen.place.region.clone();
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    let attach = window::latest().and_then(move |id| {
        let (region, tx) = (region.clone(), tx.clone());
        // The window is gone if nobody hears it.
        let sink = move |events| drop(tx.unbounded_send(events));
        window::run(id, move |w| pen_input::listen(w, region, sink)).map(|r| Message::Pen(Msg::Ready(r)))
    });
    Task::batch([attach, Task::run(rx, |events| Message::Pen(Msg::Did(events)))])
}

/// Whether a pen that touches the canvas paints.
pub fn takes(app: &App) -> bool {
    app.shell.pen_input() && painting::paints(app) && !app.covered() && !app.pen.place.space.load(Ordering::Relaxed)
}

/// After each update. A canvas that is no longer drawn cannot say so itself.
pub fn follow(app: &App) {
    let drawn = app.shell.active_doc().is_some_and(|d| d.image().is_some());
    if !drawn || !takes(app) {
        app.pen.place.region.set(None);
    }
}

pub fn update(app: &mut App, msg: Msg) -> Task<Message> {
    let events = match msg {
        Msg::Ready(r) => {
            match &r {
                Ok(()) => tracing::info!("pen input (beta) is listening"),
                Err(why) => tracing::info!("no pen input: {why}"),
            }
            app.pen.reader = Some(r);
            return Task::none();
        }
        Msg::Did(events) => events,
    };
    let mut tasks = vec![];
    let mut points = vec![];
    for e in events {
        match e {
            Event::Down(s) => tasks.push(begin(app, &s)),
            Event::Move(s) => points.extend(point(app, &s)),
            Event::Up(_) | Event::Lost => {
                tasks.push(add(app, std::mem::take(&mut points)));
                tasks.push(end(app));
            }
        }
    }
    tasks.push(add(app, points));
    Task::batch(tasks)
}

fn begin(app: &mut App, s: &Sample) -> Task<Message> {
    // Something may have come over the canvas since the pen touched it.
    if !takes(app) {
        return Task::none();
    }
    app.pen.stroke = Some(Held { began: s.time, last: 0.0 });
    let Some(at) = point(app, s) else {
        app.pen.let_go();
        return Task::none();
    };
    // A click would take the keyboard from a text field. Asking for one that is not there does the same.
    let leave = iced::widget::operation::focus(Id::new("no field"));
    let task = painting::begin(app, at, s.end == End::Eraser);
    if !app.shell.is_painting() {
        app.pen.let_go();
    }
    Task::batch([leave, task])
}

/// Where the pen was, as a point of its stroke. `None` without one.
fn point(app: &mut App, s: &Sample) -> Option<Point> {
    let view = app.shell.active_doc()?.view(app.shell.viewport())?;
    let [x, y] = view.screen_to_image(app.pen.place.on_canvas(s.at));
    let held = app.pen.stroke.as_mut()?;
    held.last = held.last.max((s.time - held.began) as f32);
    let Sample { pressure, tilt, tilt_direction, rotation, .. } = *s;
    Some(Point { x: x as f32, y: y as f32, pressure, tilt, tilt_direction, rotation, time: held.last })
}

fn add(app: &mut App, points: Vec<Point>) -> Task<Message> {
    if points.is_empty() {
        return Task::none();
    }
    let jobs = app.shell.add_to_stroke(&points);
    app.spawn_jobs(jobs)
}

fn end(app: &mut App) -> Task<Message> {
    if app.pen.stroke.is_none() {
        return Task::none();
    }
    let task = painting::end(app);
    if !std::mem::replace(&mut app.pen.warned, true) && !app.status_error {
        app.set_status(format!("{}. {WARNING}", app.status), false);
    }
    task
}

impl Pen {
    /// Whether the stroke under way is the pen's. The mouse then has no part in it.
    pub fn paints(&self) -> bool {
        self.stroke.is_some()
    }

    /// The stroke is over, or another has begun: what the pen still does is not part of it.
    pub fn let_go(&mut self) {
        self.stroke = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::painting::tests::edits;
    use super::super::tests::{click, with_engines};
    use super::*;
    use abyss_hadal_core::{Invocation, Value};
    use brush_model::text::read_points;
    use std::time::Instant;

    const BOUNDS: Rectangle = Rectangle { x: 40.0, y: 60.0, width: 800.0, height: 600.0 };

    fn sample(x: f64, time: f64) -> Sample {
        let at = [x, 300.0];
        Sample { at, pressure: (x / 1000.0) as f32, tilt: 0.5, tilt_direction: 0.25, rotation: 0.75, time, end: End::Tip }
    }

    /// Tyrian with the brush in hand, its canvas drawn on a screen with two pixels to a logical one.
    fn ready() -> App {
        let mut app = with_engines(tempfile::tempdir().unwrap().path());
        app.shell.run(&Invocation::new("tyrian.new").arg("width", Value::Int(200)).arg("height", Value::Int(100))).unwrap();
        assert_eq!(click(&mut app, "Brush"), 1);
        let _ = app.update(Message::CanvasSize([BOUNDS.width, BOUNDS.height]));
        let view = [("x", 100.0), ("y", 50.0), ("zoom", 2.0)];
        let _ = app.update(Message::Run(view.iter().fold(Invocation::new("view.set"), |i, (k, v)| i.arg(k, Value::Float(*v)))));
        app.pen.place.draw(&BOUNDS, 2.0, takes(&app));
        app
    }

    fn did(app: &mut App, events: Vec<Event>) {
        let _ = app.update(Message::Pen(Msg::Did(events)));
    }

    fn points(app: &App, edit: usize) -> Vec<Point> {
        let Value::Text(points) = &app.shell.history().0[edit].invocation.args["points"] else { panic!("not text") };
        read_points(points).unwrap()
    }

    #[test]
    fn a_pen_movement_is_one_stroke_with_all_it_measured() {
        let mut app = ready();
        assert!(app.pen.place.region.contains([500.0, 300.0]) && !app.pen.place.region.contains([79.0, 300.0]));
        did(&mut app, vec![Event::Down(sample(480.0, 1000.0)), Event::Move(sample(500.0, 1004.0))]);
        assert!(app.shell.is_painting() && edits(&app).is_empty());
        // Three places between two frames, one of them with a clock that went back.
        did(&mut app, vec![Event::Move(sample(520.0, 1008.0)), Event::Move(sample(540.0, 1007.0)), Event::Move(sample(560.0, 1016.0))]);
        did(&mut app, vec![Event::Up(sample(560.0, 1020.0))]);
        assert_eq!(edits(&app), ["brush.stroke"]);
        // Logical x is (480 - 80) / 2 = 200, which is 200 left of the middle: 100 in the picture's pixels at zoom 2.
        let want = |x: f32, pen: f32, time: f32| Point {
            pressure: pen / 1000.0,
            tilt: 0.5,
            tilt_direction: 0.25,
            rotation: 0.75,
            ..Point::new(x, -55.0, time)
        };
        assert_eq!(
            points(&app, 0),
            [want(0.0, 480.0, 0.0), want(5.0, 500.0, 4.0), want(10.0, 520.0, 8.0), want(15.0, 540.0, 8.0), want(20.0, 560.0, 16.0)]
        );
        assert!(app.status.contains("beta"), "{}", app.status);
        did(&mut app, vec![Event::Down(sample(480.0, 2000.0)), Event::Lost]);
        assert_eq!(edits(&app).len(), 2, "what was painted stays when the system takes the pen away");
        assert!(!app.status.contains("beta"), "said once");
    }

    #[test]
    fn the_eraser_end_erases_and_the_next_stroke_paints() {
        let mut app = ready();
        for end in [End::Eraser, End::Tip] {
            did(&mut app, vec![Event::Down(Sample { end, ..sample(480.0, 0.0) }), Event::Up(sample(480.0, 1.0))]);
        }
        let brush = |i: usize| match &app.shell.history().0[i].invocation.args["brush"] {
            Value::Text(b) => b.contains("erase"),
            _ => panic!("not text"),
        };
        assert!(brush(0) && !brush(1));
    }

    #[test]
    fn a_pen_that_goes_on_after_its_stroke_ended_paints_nothing() {
        let mut app = ready();
        did(&mut app, vec![Event::Down(sample(480.0, 0.0))]);
        let _ = app.update(Message::NavKey("escape"));
        did(&mut app, vec![Event::Move(sample(500.0, 4.0)), Event::Up(sample(500.0, 8.0))]);
        assert_eq!((app.shell.is_painting(), edits(&app).len()), (false, 0));

        // The pen lands while the mouse paints: each stroke keeps its own points.
        let _ = app.update(Message::Paint(painting::Msg::Begin([1.0, 2.0], Instant::now())));
        did(&mut app, vec![Event::Down(sample(480.0, 0.0)), Event::Move(sample(500.0, 4.0))]);
        assert_eq!((edits(&app).len(), points(&app, 0).len()), (1, 1));
        did(&mut app, vec![Event::Up(sample(500.0, 8.0))]);
        let _ = app.update(Message::Paint(painting::Msg::Move([9.0, 9.0], Instant::now())));
        let _ = app.update(Message::LeftButton(false));
        assert_eq!((edits(&app).len(), points(&app, 1).len()), (2, 2));

        // A mouse that is still pressed, and lets go.
        did(&mut app, vec![Event::Down(sample(480.0, 0.0))]);
        let _ = app.update(Message::Paint(painting::Msg::Move([9.0, 9.0], Instant::now())));
        let _ = app.update(Message::LeftButton(false));
        assert!(app.shell.is_painting());
        did(&mut app, vec![Event::Up(sample(480.0, 1.0))]);
        assert_eq!(points(&app, 2).len(), 1);

        // The mouse takes over: the pen adds nothing to its stroke, and does not end it.
        did(&mut app, vec![Event::Down(sample(480.0, 0.0))]);
        let _ = app.update(Message::Paint(painting::Msg::Begin([1.0, 2.0], Instant::now())));
        did(&mut app, vec![Event::Move(sample(500.0, 4.0)), Event::Up(sample(500.0, 8.0))]);
        assert!(app.shell.is_painting());
        let _ = app.update(Message::LeftButton(false));
        assert_eq!((points(&app, 3).len(), points(&app, 4).len()), (1, 1));
    }

    #[test]
    fn a_pen_is_left_to_the_toolkit_where_it_does_not_paint() {
        let mut app = ready();
        let reads = |app: &App| app.pen.place.region.contains([500.0, 300.0]);
        let run = |app: &mut App, inv: Invocation| {
            let _ = app.update(Message::Run(inv));
            app.pen.place.draw(&BOUNDS, 2.0, takes(app));
        };
        assert!(reads(&app));
        let _ = app.update(Message::MenuToggle(0));
        assert!(!takes(&app) && !reads(&app), "a menu lies over the canvas, which is not drawn again yet");
        did(&mut app, vec![Event::Down(sample(480.0, 0.0)), Event::Up(sample(480.0, 1.0))]);
        assert!(edits(&app).is_empty());
        let _ = app.update(Message::MenuClose);
        run(&mut app, Invocation::new("tool.hand"));
        assert!(!reads(&app));
        run(&mut app, Invocation::new("tool.brush"));
        assert!(reads(&app));
        run(&mut app, Invocation::new("pen.use").arg("on", Value::Bool(false)));
        assert!(!reads(&app), "switched off");
        run(&mut app, Invocation::new("pen.use").arg("on", Value::Bool(true)));
        assert!(reads(&app));
        let _ = app.update(Message::Run(Invocation::new("file.close")));
        let _ = app.update(Message::Unsaved(super::super::unsaved::Msg::Drop));
        assert!(app.shell.active_doc().is_none() && !reads(&app));
    }
}
