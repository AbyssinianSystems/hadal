// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tool rail, and strokes of the pointer on the canvas. The shell holds both the tool and the
//! stroke; what is here turns the pointer into points. It is a mouse to the toolkit, so every point has
//! full pressure. A pen comes another way ([`super::pen`], `docs/commands/brush.md`).
//!
//! The rail is not on the design canvas yet: words on the ghost button, with the tab's underline under
//! the tool in hand.

use super::{App, Message};
use abyss_hadal_core::{CommandError, Invocation, Job, Tool};
use brush_model::Point;
use iced::widget::{Space, button, column, container, tooltip};
use iced::{Element, Length, Task};
use std::hash::{BuildHasher, Hasher};
use std::time::Instant;

/// The pointer with a painting tool. Places are in the document's pixels.
#[derive(Clone, Copy, Debug)]
pub enum Msg {
    Begin([f64; 2], Instant),
    /// The button is still down. Letting go ends the stroke wherever the pointer is, so the canvas does
    /// not report it ([`Message::LeftButton`]).
    Move([f64; 2], Instant),
}

pub fn update(app: &mut App, msg: Msg) -> Task<Message> {
    let point = |[x, y]: [f64; 2], ms: f32| Point::new(x as f32, y as f32, ms);
    match msg {
        Msg::Begin(at, when) => {
            app.stroke_start = when;
            app.pen.let_go();
            begin(app, point(at, 0.0), false)
        }
        Msg::Move(..) if app.pen.paints() => Task::none(),
        Msg::Move(at, when) => {
            let ms = when.saturating_duration_since(app.stroke_start).as_secs_f32() * 1000.0;
            let jobs = app.shell.add_to_stroke(&[point(at, ms)]);
            app.spawn_jobs(jobs)
        }
    }
}

pub fn begin(app: &mut App, at: Point, erase: bool) -> Task<Message> {
    // One whose end was never heard.
    let before = finish(app);
    // Each stroke scatters its own way, and `brush.stroke` names the seed, so a replay is the same.
    let seed = std::hash::RandomState::new().build_hasher().finish();
    let begun = if erase { app.shell.begin_erasing(at, seed) } else { app.shell.begin_stroke(at, seed) };
    match begun {
        Ok(jobs) => Task::batch([before, app.spawn_jobs(jobs)]),
        Err(why) => {
            app.set_status(why, true);
            before
        }
    }
}

/// Finishes the stroke under the pointer, if there is one: it becomes one `brush.stroke`.
pub fn end(app: &mut App) -> Task<Message> {
    app.pen.let_go();
    finish(app)
}

fn finish(app: &mut App) -> Task<Message> {
    match app.shell.end_stroke() {
        Some(done) => ended(app, done),
        None => Task::none(),
    }
}

fn ended(app: &mut App, (result, jobs): (Result<String, CommandError>, Vec<Job>)) -> Task<Message> {
    match result {
        Ok(said) => app.set_status(said, false),
        Err(e) => app.set_status(e.to_string(), true),
    }
    app.spawn_jobs(jobs)
}

pub fn cancel(app: &mut App) -> Task<Message> {
    app.pen.let_go();
    let jobs = app.shell.cancel_stroke();
    app.set_status("Stroke cancelled".into(), false);
    app.spawn_jobs(jobs)
}

/// Whether a left drag on the canvas paints. If not, it pans.
pub fn paints(app: &App) -> bool {
    matches!(app.shell.tool(), Tool::Brush | Tool::Eraser) && app.shell.can_paint()
}

fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::Hand => "Hand",
        Tool::Brush => "Brush",
        Tool::Eraser => "Eraser",
        Tool::Crop => "Crop",
        Tool::SelectRectangle => "Rect",
        Tool::SelectEllipse => "Ellipse",
        Tool::Lasso => "Lasso",
        Tool::PolygonLasso => "Poly",
    }
}

pub fn rail(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    // The others keep a clear line of the same thickness, so the labels stay in place.
    let thick = l.tab_indicator(true).map_or(1.0, |(_, w)| w);
    let shown = Tool::ALL.into_iter().filter(|t| match t {
        Tool::Crop => app.shell.has_crop(),
        t => !t.selects() || app.shell.has_selections(),
    });
    let tools = shown.map(|tool| {
        let id = tool.command();
        let active = app.shell.tool() == tool;
        let label = container(app.label(name(tool), &l.t.type_.label)).center_x(Length::Fill);
        let pick = button(label)
            .width(Length::Fill)
            .padding([l.t.space.s3, 0.0])
            .style(l.menu_button(active))
            .on_press(Message::Run(Invocation::new(id)));
        // Tooltips draw over everything, an open menu included. To the side, off the other tools.
        let pick = if app.covered() { pick.into() } else { app.tip_at(pick, id, tooltip::Position::Right) };
        let (line, width) = l.tab_indicator(active).unwrap_or((iced::Color::TRANSPARENT, thick));
        column![pick, container(Space::new()).width(Length::Fill).height(width).style(l.fill(line))].into()
    });
    container(column(tools).spacing(l.t.space.s1))
        .width(l.t.region.tool_rail_width)
        .height(Length::Fill)
        .padding([l.t.space.s2, 0.0])
        .style(l.bar())
        .into()
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{app_with, click};
    use super::*;
    use abyss_hadal_core::{Config, Value};
    use brush_model::text::read_points;
    use std::time::Duration;

    fn run(app: &mut App, id: &str, args: &[(&str, Value)]) {
        let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, v.clone()));
        let _ = app.update(Message::Run(inv));
        assert!(!app.status_error, "{id}: {}", app.status);
    }

    /// With a picture open and the brush in hand. No engine runs here: `tests/tyrian.rs` has the real one.
    fn app() -> App {
        let mut app = app_with(Config::default());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture.png");
        std::fs::write(&path, b"not read here").unwrap();
        run(&mut app, "file.open", &[("path", Value::Text(path.display().to_string()))]);
        assert_eq!(click(&mut app, "Brush"), 1);
        assert!(paints(&app));
        app
    }

    /// Presses the button and moves twice.
    fn drag(app: &mut App) {
        let start = Instant::now();
        let _ = app.update(Message::Paint(Msg::Begin([1.0, 2.0], start)));
        for i in 1..3 {
            let _ = app.update(Message::Paint(Msg::Move([f64::from(i) * 10.0, 2.0], start + Duration::from_millis(8) * i)));
        }
    }

    pub fn edits(app: &App) -> Vec<&str> {
        app.shell.history().0.iter().map(|e| e.invocation.id.as_str()).collect()
    }

    #[test]
    fn letting_go_makes_a_stroke_one_edit() {
        let mut app = app();
        drag(&mut app);
        assert!(app.shell.is_painting() && edits(&app).is_empty());
        let _ = app.update(Message::LeftButton(false));
        assert_eq!((app.shell.is_painting(), edits(&app)), (false, vec!["brush.stroke"]));
        let Value::Text(points) = &app.shell.history().0[0].invocation.args["points"] else { panic!("not text") };
        let points = read_points(points).unwrap();
        assert_eq!(points, [Point::new(1.0, 2.0, 0.0), Point::new(10.0, 2.0, 8.0), Point::new(20.0, 2.0, 16.0)]);
        let _ = app.update(Message::LeftButton(false));
        let _ = app.update(Message::Paint(Msg::Move([5.0, 5.0], Instant::now())));
        assert_eq!(edits(&app).len(), 1);
    }

    #[test]
    fn escape_cancels_and_a_command_finishes_a_stroke() {
        let mut app = app();
        drag(&mut app);
        let _ = app.update(Message::NavKey("escape"));
        let _ = app.update(Message::LeftButton(false));
        assert_eq!((app.shell.is_painting(), edits(&app).len()), (false, 0));

        drag(&mut app);
        run(&mut app, "view.pan", &[("dx", Value::Float(5.0)), ("dy", Value::Float(5.0))]);
        assert!(app.shell.is_painting(), "the wheel and the like leave it alone");
        run(&mut app, "tyrian.add_layer", &[]);
        assert_eq!(edits(&app), ["brush.stroke", "tyrian.add_layer"]);

        drag(&mut app);
        let _ = app.update(Message::Focus(false));
        assert_eq!(edits(&app).len(), 3, "the release would go to another window");
    }

    #[test]
    fn the_rail_and_its_keys_pick_the_tool() {
        let mut app = app();
        for (label, tool) in [("Hand", Tool::Hand), ("Eraser", Tool::Eraser), ("Brush", Tool::Brush)] {
            assert_eq!(click(&mut app, label), 1);
            assert_eq!((app.shell.tool(), paints(&app)), (tool, tool != Tool::Hand));
        }
        for (key, tool) in [("h", Tool::Hand), ("e", Tool::Eraser), ("b", Tool::Brush)] {
            let key = iced::keyboard::Key::Character(key.into());
            let id = app.shell.registry().by_shortcut(&super::super::shortcut(&key, Default::default()).unwrap()).unwrap().id;
            assert_eq!(id, tool.command());
        }
        run(&mut app, "tyrian.add_fill_layer", &[("color", Value::Text("#FF0000".into()))]);
        drag(&mut app);
        assert!(app.status_error && app.status.contains("fill layer"), "{}", app.status);
        app.shell.run(&Invocation::new("doc.new_test")).unwrap();
        assert!(!paints(&app), "a picture of no app: the brush pans");
    }
}
