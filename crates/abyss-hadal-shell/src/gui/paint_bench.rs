// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal --bench-paint`: paints in the window as a mouse would, on a 3840 x 2160 document of five
//! layers, and prints how long each move takes to show. Results: `docs/raster-engine.md`.
//!
//! First without drawing the window, which leaves the engine and the way there and back. Then in the
//! window, where a move ends when the frame with the paint in it has been handed to the GPU ([`Prepared`]). What the
//! screen adds comes on top.

use super::viewport::FrameLog;
use super::{App, Message, painting};
use abyss_hadal_core::{Invocation, Job, Value};
use brush_model::{Point, text};
use gpu_canvas::bench::stats;
use iced::Task;
use std::time::{Duration, Instant};

const SIZE: [i64; 2] = [3840, 2160];
/// Moves in the stroke, at the rate a 60 Hz screen draws them.
const MOVES: usize = 300;
/// Moves without the window.
const BEFORE: usize = 100;
const EVERY: Duration = Duration::from_micros(16_667);
/// Pixels a second, on a brush of 250 pixels.
const SPEED: f64 = 1500.0;
const BRUSH: &str = "size=250 hardness=0.5 color=0.9,0.3,0.1";

/// Where a move is on its way to the screen.
#[derive(Default)]
pub struct Bench {
    pub log: FrameLog,
    moves: usize,
    last: Option<Instant>,
    /// Not with the engine yet, because it is busy.
    waiting: Vec<Instant>,
    /// With the engine, since when.
    painting: Option<(Instant, Vec<Instant>)>,
    /// In the document's pixels since then. The next frame shows them.
    painted: Option<(Instant, Vec<Instant>)>,
    engine_ms: Vec<f64>,
    shown_ms: Vec<f64>,
}

fn run(app: &mut App, id: &str, args: &[(&str, Value)]) -> Result<(), String> {
    let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, v.clone()));
    app.shell.run(&inv).map(drop).map_err(|e| format!("{id}: {e}"))
}

/// Five layers with paint all over, the third one selected.
pub fn prepare(app: &mut App) -> Result<(), String> {
    let [w, h] = SIZE;
    run(app, "tyrian.new", &[("width", Value::Int(w)), ("height", Value::Int(h))])?;
    for (i, color) in ["0.2,0.4,0.6", "0.9,0.8,0.3", "0.3,0.7,0.4", "0.6,0.3,0.7", "0.8,0.8,0.9"].into_iter().enumerate() {
        if i > 0 {
            run(app, "tyrian.add_layer", &[])?;
        }
        let across = [(0.0, 0.25), (1.0, 0.25), (1.0, 0.75), (0.0, 0.75)];
        let points = across.map(|(x, y)| Point::new(x * w as f32, y * h as f32, 0.0));
        let layer = Value::Text((i + 1).to_string());
        let brush = Value::Text(format!("size=1000 hardness=0.2 opacity=0.6 color={color}"));
        run(app, "brush.stroke", &[("layer", layer), ("brush", brush), ("points", Value::Text(text::write_points(&points)))])?;
    }
    run(app, "tyrian.select_layer", &[("layer", Value::Int(3))])?;
    run(app, "tool.brush", &[])?;
    println!("bench-paint: moves at 60 a second, {SPEED} px/s, layer 3 of 5, {w} x {h}");
    // Nowhere selected in full, so every pixel of the paint is mixed.
    let all = [("x", 0), ("y", 0), ("width", w), ("height", h)].map(|(k, v)| (k, Value::Int(v)));
    run(app, "tyrian.select_ellipse", &all)?;
    run(app, "tyrian.feather_selection", &[("radius", Value::Int(500))])?;
    let wide = "size=500 hardness=0.5 color=0.9,0.3,0.1";
    without_window(app, "in a soft selection", wide)?;
    run(app, "tyrian.select_none", &[])?;
    without_window(app, "without a selection", wide)?;
    without_window(app, "without the window", BRUSH)
}

/// Times the moves of a stroke and the pixels they give. The brush stays in hand.
fn without_window(app: &mut App, name: &str, brush: &str) -> Result<(), String> {
    run(app, "brush.use", &[("brush", Value::Text(brush.into()))])?;
    let mut took = vec![];
    for i in 0..BEFORE {
        let [x, y] = place(i);
        let at = Point::new(x as f32, y as f32, i as f32 * ms(EVERY) as f32);
        let start = Instant::now();
        let jobs = if i == 0 { app.shell.begin_stroke(at, 0)? } else { app.shell.add_to_stroke(&[at]) };
        finish(app, jobs)?;
        took.push(ms(start.elapsed()));
    }
    let jobs = app.shell.cancel_stroke();
    finish(app, jobs)?;
    print(&format!("move to new pixels, {name}, `{brush}`"), took);
    Ok(())
}

fn finish(app: &mut App, mut jobs: Vec<Job>) -> Result<(), String> {
    while let Some(job) = jobs.pop() {
        let (done, more) = app.shell.finish(job.run());
        done.map_err(|e| e.to_string())?;
        jobs.extend(more);
    }
    Ok(())
}

/// Where the pointer is at a move: back and forth across the middle.
fn place(i: usize) -> [f64; 2] {
    let [w, h] = SIZE.map(|v| v as f64);
    let across = w - 400.0;
    let along = SPEED * EVERY.as_secs_f64() * i as f64 % (2.0 * across);
    [200.0 + along.min(2.0 * across - along), h / 2.0 + (i as f64 / 20.0).sin() * 300.0]
}

fn print(name: &str, v: Vec<f64>) {
    if let Some(s) = stats(v) {
        println!("{name}: {s}");
    }
}

/// A window frame. Every now and then the pointer has moved.
pub fn frame(app: &mut App) -> Task<Message> {
    let Some(b) = &mut app.paint_bench else { return Task::none() };
    b.take_shown();
    let now = Instant::now();
    if app.shell.active_doc().and_then(|d| d.image()).is_none() || b.last.is_some_and(|last| now - last < EVERY) {
        return Task::none();
    }
    if b.moves == MOVES {
        if b.shown_ms.len() < MOVES {
            return Task::none();
        }
        b.report();
        return painting::end(app).chain(iced::exit());
    }
    let at = place(b.moves);
    let begin = b.moves == 0;
    b.moves += 1;
    b.last = Some(now);
    b.waiting.push(now);
    painting::update(app, if begin { painting::Msg::Begin(at, now) } else { painting::Msg::Move(at, now) })
}

/// Jobs were started. Each has the stroke as it is now.
pub fn started(app: &mut App) {
    if let Some(b) = &mut app.paint_bench {
        b.painting = Some((Instant::now(), std::mem::take(&mut b.waiting)));
    }
}

/// A job is back. Called before the ones that follow it start.
pub fn done(app: &mut App) {
    if let Some(b) = &mut app.paint_bench
        && let Some((since, inputs)) = b.painting.take()
    {
        b.engine_ms.push(ms(since.elapsed()));
        // Those of the last job may still wait for their frame.
        let (_, painted) = b.painted.get_or_insert((Instant::now(), vec![]));
        painted.extend(inputs);
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

impl Bench {
    fn take_shown(&mut self) {
        let Some((since, inputs)) = &self.painted else { return };
        let log = self.log.lock().unwrap();
        let Some(frame) = log.iter().find(|p| p.at >= *since) else { return };
        let end = frame.at + Duration::from_secs_f64(frame.ms / 1000.0);
        self.shown_ms.extend(inputs.iter().map(|at| ms(end - *at)));
        self.painted = None;
    }

    fn report(&mut self) {
        let budget = ms(EVERY);
        let over = self.shown_ms.iter().filter(|v| **v > budget).count();
        print("the engine's answer reaching the window's thread", std::mem::take(&mut self.engine_ms));
        print("move to frame", std::mem::take(&mut self.shown_ms));
        println!("over the budget of {budget:.1} ms: {over} of {MOVES} moves");
    }
}
