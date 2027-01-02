// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The selection tools. What the pointer draws on the canvas becomes one of the app's own commands
//! ([`abyss_hadal_core::Shell::selects`]) when it is finished: at the end of a drag, or for the polygon lasso when
//! the shape is closed. Until then it is not part of the document, and any command but a view one drops it.

use super::{App, Message};
use abyss_hadal_core::{DocId, Invocation, Selects, Tool, Value, View};
use iced::Task;
use std::time::{Duration, Instant};

/// Places are in the document's pixels.
#[derive(Clone, Copy, Debug)]
pub enum Msg {
    /// The left button went down.
    Begin([f64; 2], Instant),
    Move([f64; 2]),
}

/// How a tool draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Drag,
    /// From click to click. `begun`: there is a corner, and the next side follows the pointer.
    Clicks {
        begun: bool,
    },
}

/// What is drawn so far.
#[derive(Clone, Debug)]
pub struct Shape {
    doc: DocId,
    /// How large the image was. On one of another size the shape would mean something else.
    size: [f64; 2],
    tool: Tool,
    how: &'static str,
    /// For a rectangle and an ellipse only where the drag began.
    points: Vec<[f64; 2]>,
    /// Where the pointer is.
    to: [f64; 2],
    clicked: Instant,
}

/// Two clicks within this time and [`NEAR`] of each other are a double click.
const DOUBLE: Duration = Duration::from_millis(400);

/// How near two places are that count as one, in logical pixels on the screen.
const NEAR: f64 = 6.0;

/// How the tool in hand draws. `None` if it does not select, or the document's app does not.
pub fn selects(app: &App) -> Option<By> {
    app.shell.selects()?;
    match app.shell.tool() {
        Tool::PolygonLasso => Some(By::Clicks { begun: shape(app).is_some() }),
        tool => tool.selects().then_some(By::Drag),
    }
}

/// The shape under way, if it still belongs to what is on the canvas.
fn shape(app: &App) -> Option<&Shape> {
    let s = app.select.as_ref().filter(|s| s.tool == app.shell.tool())?;
    let doc = app.shell.active_doc().filter(|d| d.id() == s.doc)?;
    (doc.image()?.size() == s.size).then_some(s)
}

/// Whether a drag draws one, which ends with the button.
pub fn drags(app: &App) -> bool {
    shape(app).is_some_and(|s| s.tool != Tool::PolygonLasso)
}

/// Screen pixels per image pixel.
fn zoom(app: &App) -> f64 {
    app.shell.active_doc().map_or(1.0, |d| d.scale(app.shell.viewport()))
}

pub fn update(app: &mut App, msg: Msg) -> Task<Message> {
    let near = NEAR / zoom(app);
    let is_near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) <= near;
    if shape(app).is_none() {
        app.select = None;
    }
    match msg {
        Msg::Begin(at, now) => {
            if let Some(s) = app.select.as_mut().filter(|s| s.tool == Tool::PolygonLasso) {
                let double = s.points.last().is_some_and(|l| is_near(*l, at)) && now.saturating_duration_since(s.clicked) < DOUBLE;
                let closes = s.points.len() > 2 && is_near(s.points[0], at);
                if double || closes {
                    return finish(app);
                }
                (s.to, s.clicked) = (at, now);
                s.points.push(at);
                return Task::none();
            }
            let keys = app.panels.modifiers;
            let how = match (keys.shift(), keys.alt()) {
                (false, false) => Selects::REPLACE,
                (true, false) => Selects::ADD,
                (false, true) => Selects::SUBTRACT,
                (true, true) => Selects::INTERSECT,
            };
            let tool = app.shell.tool();
            let of = app.shell.active_doc().and_then(|d| Some((d.id(), d.image()?.size())));
            app.select = of.map(|(doc, size)| Shape { doc, size, tool, how, points: vec![at], to: at, clicked: now });
            if tool == Tool::PolygonLasso {
                app.set_status("Click for more corners. Enter, a double click or the first corner selects, Escape drops it".into(), false);
            }
        }
        Msg::Move(at) => {
            let Some(s) = &mut app.select else { return Task::none() };
            s.to = at;
            match s.tool {
                // Closer together than two pixels of the screen or a fraction of one of the image, nobody sees them.
                Tool::Lasso if s.points.last().is_none_or(|l| (l[0] - at[0]).hypot(l[1] - at[1]) * 6.0 >= near.min(1.0)) => {
                    s.points.push(at);
                }
                Tool::SelectRectangle | Tool::SelectEllipse => {
                    if let Some([x, y, width, height]) = s.rect() {
                        app.set_status(format!("{width} x {height} at {x}, {y}"), false);
                    }
                }
                _ => {}
            }
        }
    }
    Task::none()
}

impl Shape {
    /// From corner to corner in whole pixels: x, y, width and height. `None` if that is nothing.
    fn rect(&self) -> Option<[i64; 4]> {
        let side = |i: usize| {
            let (a, b) = (self.points[0][i].round() as i64, self.to[i].round() as i64);
            (a.min(b), (a - b).abs())
        };
        let ((x, width), (y, height)) = (side(0), side(1));
        (width > 0 && height > 0).then_some([x, y, width, height])
    }

    /// The command that selects it, or `None` if it is no more than a click.
    fn command(mut self, of: Selects) -> Option<Invocation> {
        let id = match self.tool {
            Tool::SelectRectangle => of.rectangle,
            Tool::SelectEllipse => of.ellipse,
            _ => of.lasso,
        };
        let inv = Invocation::new(id).arg("how", Value::Text(self.how.into()));
        if id != of.lasso {
            let names = ["x", "y", "width", "height"].into_iter();
            return Some(names.zip(self.rect()?).fold(inv, |inv, (name, v)| inv.arg(name, Value::Float(v as f64))));
        }
        while self.points.len() > Selects::MAX_CORNERS {
            let mut keep = false;
            self.points.retain(|_| {
                keep = !keep;
                keep
            });
        }
        // A hundredth of a pixel is more than the edge of a selection shows.
        let text: Vec<_> = self.points.iter().map(|p| p.map(|v| (v * 100.0).round() / 100.0)).map(|[x, y]| format!("{x},{y}")).collect();
        (text.len() > 2).then(|| inv.arg("points", Value::Text(text.join(" "))))
    }
}

/// Selects what is drawn. A click with no key held selects nothing, if something was selected.
pub fn finish(app: &mut App) -> Task<Message> {
    let drawn = shape(app).cloned();
    app.select = None;
    let (Some(shape), Some(of)) = (drawn, app.shell.selects()) else { return Task::none() };
    let replaces = shape.how == Selects::REPLACE && shape.tool != Tool::PolygonLasso;
    match shape.command(of) {
        Some(inv) => app.run(inv),
        None if replaces && app.shell.active_doc().is_some_and(|d| !d.outline().is_empty()) => app.run(Invocation::new(of.none)),
        None => Task::none(),
    }
}

/// Forgets the shape. `false` if there was none.
pub fn drop_shape(app: &mut App) -> bool {
    let had = shape(app).is_some();
    app.select = None;
    if had {
        app.set_status("Nothing selected".into(), false);
    }
    had
}

/// The sides of what is drawn so far, each from `[x0, y0]` to `[x1, y1]` in the image's pixels.
pub fn lines(app: &App, view: View) -> Vec<[f32; 4]> {
    let Some(s) = shape(app) else { return vec![] };
    let corners: Vec<[f64; 2]> = match (s.tool, s.rect()) {
        (Tool::SelectRectangle | Tool::SelectEllipse, None) => vec![],
        (Tool::SelectRectangle, Some(r)) => {
            let [x, y, w, h] = r.map(|v| v as f64);
            vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
        }
        (Tool::SelectEllipse, Some(r)) => {
            let [x, y, w, h] = r.map(|v| v as f64 / 2.0);
            // Sides so short that they look round.
            let n = ((w.max(h) * view.zoom).sqrt() * 8.0).clamp(16.0, 512.0).ceil();
            let at = |i: f64| (i / n * std::f64::consts::TAU).sin_cos();
            (0..n as u32).map(|i| at(f64::from(i))).map(|(sin, cos)| [2.0 * x + w + w * cos, 2.0 * y + h + h * sin]).collect()
        }
        _ => s.points.iter().copied().chain([s.to]).collect(),
    };
    let next = corners.iter().cycle().skip(1);
    corners.iter().zip(next).filter(|(a, b)| a != b).map(|(a, b)| [a[0], a[1], b[0], b[1]].map(|v| v as f32)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::crop::tests::Pointer;
    use super::super::tests::{app_with, click, shows};
    use super::*;
    use abyss_hadal_app::{self as api, CommandSpec, Commands, EngineDocs, ExportTo, Kind, ParamKind, ParamSpec, PortEngine, Pyramid};
    use abyss_hadal_core::{Config, Outline, Shell};
    use iced::keyboard::{self, Key, Modifiers, key::Named};
    use iced::mouse::{Button, Event as Mouse};
    use std::path::Path;

    /// An app that only remembers whether anything is selected, on a picture of 100 x 80.
    struct Pictures;

    impl api::App for Pictures {
        type Doc = (bool, u32);

        fn id(&self) -> &'static str {
            "pictures"
        }
        fn commands(&self, r: &mut Commands<Self::Doc>) {
            let edit = |id| CommandSpec::new(id, id, Kind::Edit).needs_document();
            let text = |n| ParamSpec::required(n, ParamKind::Text, n);
            let number = |n| ParamSpec::required(n, ParamKind::Float { min: None, max: None }, n);
            for id in ["pictures.box", "pictures.round"] {
                let spec = ["x", "y", "width", "height"].into_iter().fold(edit(id).param(text("how")), |s, n| s.param(number(n)));
                r.register(spec, |doc, _| {
                    doc.0 = true;
                    Ok(())
                });
            }
            r.register(edit("pictures.free").param(text("points")).param(text("how")), |doc, _| {
                doc.0 = true;
                Ok(())
            });
            r.register(edit("pictures.none"), |doc, _| {
                doc.0 = false;
                Ok(())
            });
            r.register(edit("pictures.widen"), |doc, _| {
                doc.1 += 10;
                Ok(())
            });
        }
        fn selects(&self) -> Option<Selects> {
            Some(Selects { rectangle: "pictures.box", ellipse: "pictures.round", lasso: "pictures.free", none: "pictures.none" })
        }
        fn file_types(&self) -> &'static [&'static str] {
            &["pic"]
        }
        fn new_doc(&self, _: &Path) -> Self::Doc {
            (false, 100)
        }
        fn engines(&mut self) -> Vec<Box<dyn PortEngine<Self::Doc>>> {
            vec![Box::new(Engine)]
        }
    }

    struct Engine;

    impl PortEngine<(bool, u32)> for Engine {
        fn port(&self) -> &'static str {
            "pictures"
        }
        fn sync(&mut self, docs: &mut EngineDocs<(bool, u32)>) -> Result<(), String> {
            let all: Vec<_> = docs.iter().map(|d| (d.id(), *d.state())).collect();
            for (id, (selected, w)) in all {
                docs.set_pixels(id, Pyramid::from_rgba8(w, 80, &vec![255; (w * 80 * 4) as usize]));
                docs.set_outline(id, Outline::new(if selected { vec![vec![[1, 1], [9, 1], [9, 9], [1, 9]]] } else { vec![] }));
            }
            Ok(())
        }
        fn export(&mut self, _: DocId, _: &mut ExportTo) -> Result<u64, String> {
            Err("no".into())
        }
    }

    /// With a picture open at 100%.
    fn app() -> App {
        let mut app = app_with(Config::default());
        app.shell = Shell::new(Config::default(), vec![api::link(Pictures)]).0;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.pic");
        std::fs::write(&path, b"x").unwrap();
        app.shell.run(&Invocation::new("file.open").arg("path", Value::Text(path.display().to_string()))).unwrap();
        app.shell.run(&Invocation::new("view.actual_size")).unwrap();
        app
    }

    /// Runs what the last message started, as the window would.
    fn settle(app: &mut App) {
        let id = app.shell.docs().active_id().unwrap();
        assert!(!app.shell.out_of_sync(id), "{}", app.status);
    }

    fn done(app: &App) -> Vec<String> {
        let text = |v: &Value| match v {
            Value::Text(t) => t.clone(),
            Value::Float(f) => f.to_string(),
            other => format!("{other:?}"),
        };
        let edits = app.shell.history().0;
        edits.iter().map(|e| [vec![e.invocation.id.clone()], e.invocation.args.values().map(text).collect()].concat().join(" ")).collect()
    }

    fn take(app: &mut App, tool: Tool) {
        let _ = app.update(Message::Command(tool.command()));
        assert_eq!(app.shell.tool(), tool);
    }

    fn drag(app: &mut App, path: &[[f64; 2]]) {
        let _ = app.update(Message::Select(Msg::Begin(path[0], Instant::now())));
        path[1..].iter().for_each(|at| drop(app.update(Message::Select(Msg::Move(*at)))));
        let task = app.update(Message::LeftButton(false));
        super::super::tests::finish(app, task);
        settle(app);
    }

    fn press(app: &mut App, named: Named, code: keyboard::key::Code) {
        let key = Key::Named(named);
        let location = keyboard::Location::Standard;
        let (physical_key, modifiers) = (keyboard::key::Physical::Code(code), Modifiers::empty());
        let pressed =
            keyboard::Event::KeyPressed { modified_key: key.clone(), key, physical_key, location, modifiers, text: None, repeat: false };
        let task = app.update(Message::Key(pressed));
        super::super::tests::finish(app, task);
    }

    #[test]
    fn a_drag_selects_and_keys_say_how() {
        let mut app = app();
        assert_eq!(click(&mut app, "Rect"), 1);
        assert_eq!(selects(&app), Some(By::Drag));
        // Backwards, and past the edge.
        drag(&mut app, &[[60.4, 90.0], [-5.0, 10.6]]);
        assert!(app.status.contains("Box") || !app.status_error, "{}", app.status);
        take(&mut app, Tool::SelectEllipse);
        for keys in [Modifiers::SHIFT, Modifiers::ALT, Modifiers::SHIFT | Modifiers::ALT] {
            let _ = app.update(Message::Modifiers(keys));
            drag(&mut app, &[[1.0, 2.0], [11.0, 22.0]]);
        }
        let want = ["pictures.box 79 replace 65 -5 11", "pictures.round 20 add 10 1 2", "pictures.round 20 subtract 10 1 2"];
        assert_eq!(done(&app)[..3], want);
        assert_eq!(done(&app)[3], "pictures.round 20 intersect 10 1 2");
    }

    #[test]
    fn a_click_selects_nothing() {
        let mut app = app();
        take(&mut app, Tool::SelectRectangle);
        drag(&mut app, &[[5.0, 5.0]]);
        assert!(done(&app).is_empty(), "nothing was selected, so there is nothing to do");
        drag(&mut app, &[[5.0, 5.0], [9.0, 9.0]]);
        let _ = app.update(Message::Modifiers(Modifiers::SHIFT));
        drag(&mut app, &[[5.0, 5.0]]);
        assert_eq!(done(&app).len(), 1, "it adds nothing");
        let _ = app.update(Message::Modifiers(Modifiers::empty()));
        drag(&mut app, &[[5.0, 5.0], [5.2, 40.0]]);
        assert_eq!(done(&app)[1..], ["pictures.none"]);
        assert!(app.shell.active_doc().unwrap().outline().is_empty());
    }

    #[test]
    fn a_lasso_goes_where_the_pointer_went() {
        let mut app = app();
        take(&mut app, Tool::Lasso);
        drag(&mut app, &[[5.0, 5.0], [5.01, 5.0], [20.25, 6.126], [12.0, 30.0]]);
        assert_eq!(done(&app), ["pictures.free replace 5,5 20.25,6.13 12,30"]);
        let long: Vec<[f64; 2]> = (0..70_000).map(|i| [f64::from(i % 90), f64::from(i / 1000)]).collect();
        drag(&mut app, &long);
        let corners = done(&app)[1].split(' ').count() - 2;
        assert!((Selects::MAX_CORNERS / 2..=Selects::MAX_CORNERS).contains(&corners), "{corners}");
    }

    #[test]
    fn a_polygon_is_closed_by_enter_a_double_click_or_its_first_corner() {
        let mut app = app();
        take(&mut app, Tool::PolygonLasso);
        assert_eq!(selects(&app), Some(By::Clicks { begun: false }));
        let start = Instant::now();
        let click = |app: &mut App, at: [f64; 2], ms: u64| {
            let task = app.update(Message::Select(Msg::Begin(at, start + Duration::from_millis(ms))));
            super::super::tests::finish(app, task);
            let _ = app.update(Message::LeftButton(false));
        };
        let corners = [[10.0, 10.0], [60.0, 10.0], [60.0, 50.0]];
        let three = |app: &mut App, from: u64| corners.iter().zip(1..).for_each(|(at, i)| click(app, *at, from + i * 1000));
        let sides = |app: &App| lines(app, app.shell.active_doc().unwrap().view([400.0, 400.0]).unwrap()).len();
        three(&mut app, 0);
        assert_eq!((selects(&app), sides(&app)), (Some(By::Clicks { begun: true }), 3));
        let _ = app.update(Message::Select(Msg::Move([20.0, 50.0])));
        assert_eq!(sides(&app), 4, "the next side follows the pointer");
        press(&mut app, Named::Enter, keyboard::key::Code::Enter);
        three(&mut app, 10_000);
        click(&mut app, [61.0, 49.0], 13_100);
        three(&mut app, 20_000);
        click(&mut app, [12.0, 9.0], 24_000);
        assert_eq!(done(&app), ["pictures.free replace 10,10 60,10 60,50"; 3]);
        assert_eq!((selects(&app), sides(&app)), (Some(By::Clicks { begun: false }), 0));

        three(&mut app, 30_000);
        let _ = app.update(Message::NavKey("escape"));
        assert!(app.select.is_none());
        three(&mut app, 40_000);
        let _ = app.update(Message::Run(Invocation::new("view.zoom_in")));
        assert!(app.select.is_some(), "looking closer changes nothing");
        take(&mut app, Tool::Lasso);
        take(&mut app, Tool::PolygonLasso);
        press(&mut app, Named::Enter, keyboard::key::Code::Enter);
        click(&mut app, [10.0, 10.0], 50_000);
        press(&mut app, Named::Enter, keyboard::key::Code::Enter);
        assert_eq!(done(&app).len(), 3, "one corner is no shape");
    }

    #[test]
    fn a_shape_is_for_the_picture_it_was_begun_on() {
        let mut app = app();
        take(&mut app, Tool::SelectRectangle);
        let _ = app.update(Message::Select(Msg::Begin([5.0, 5.0], Instant::now())));
        let _ = app.update(Message::Select(Msg::Move([50.0, 50.0])));
        // As when an edit that was still being drawn arrives.
        app.shell.run(&Invocation::new("pictures.widen")).unwrap();
        let _ = app.update(Message::Select(Msg::Move([55.0, 50.0])));
        let _ = app.update(Message::LeftButton(false));
        assert_eq!(done(&app), ["pictures.widen"]);
    }

    #[test]
    fn the_pointer_draws_through_the_window() {
        let mut app = app();
        assert_eq!(click(&mut app, "Lasso"), 1);
        let mut pointer = Pointer::new(&mut app, [420.0, 400.0]);
        pointer.send(&mut app, Mouse::ButtonPressed(Button::Left));
        for at in [[440.0, 400.0], [440.0, 420.0], [420.0, 420.0]] {
            pointer.to(&mut app, at);
        }
        let s = app.select.clone().expect("a drag on the canvas");
        let from = s.points[0];
        let by: Vec<_> = s.points.iter().map(|p| [p[0] - from[0], p[1] - from[1]]).collect();
        assert_eq!(by, [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]]);

        let _ = app.update(Message::LeftButton(false));
        assert_eq!(click(&mut app, "Poly"), 1);
        let mut pointer = Pointer::new(&mut app, [420.0, 400.0]);
        pointer.to(&mut app, [430.0, 400.0]);
        assert!(app.select.is_none(), "nothing before the first click");
        pointer.drag(&mut app, [0.0, 0.0]);
        pointer.to(&mut app, [450.0, 410.0]);
        let s = app.select.as_ref().expect("it is begun");
        assert_eq!((s.points.len(), s.to[0] - s.points[0][0]), (1, 20.0), "it follows the pointer with no button down");
    }

    #[test]
    fn without_an_app_that_selects_there_are_no_tools() {
        let mut app = app();
        assert!(["Rect", "Ellipse", "Lasso", "Poly"].iter().all(|t| shows(&app, t)));
        app.shell = Shell::new(Config::default(), vec![]).0;
        assert!(!["Rect", "Ellipse", "Lasso", "Poly"].iter().any(|t| shows(&app, t)));
        take(&mut app, Tool::SelectRectangle);
        assert_eq!(selects(&app), None);
    }

    /// Tyrian with its engines, from the pointer to the pixels.
    #[test]
    fn a_drag_keeps_paint_inside_it_in_tyrian() {
        let d = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::with_engines(d.path());
        let whole = |app: &mut App, id: &str, args: &[(&str, Value)]| {
            let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, v.clone()));
            app.shell.run(&inv).unwrap_or_else(|e| panic!("{id}: {e}"));
        };
        let text = |s: &str| Value::Text(s.into());
        whole(&mut app, "tyrian.new", &[("width", Value::Int(300)), ("height", Value::Int(200))]);
        assert_eq!(click(&mut app, "Rect"), 1);
        let mut pointer = Pointer::new(&mut app, [420.0, 400.0]);
        pointer.send(&mut app, Mouse::ButtonPressed(Button::Left));
        pointer.to(&mut app, [480.0, 450.0]);
        let task = app.update(Message::LeftButton(false));
        super::super::tests::finish(&mut app, task);
        assert!(!app.status_error && app.select.is_none(), "{}", app.status);

        // What the command got is what the outline and the paint keep to.
        let made = app.shell.history().0.last().unwrap().invocation.clone();
        assert_eq!(made.id, "tyrian.select_rectangle");
        let side = |name: &str| match made.args[name] {
            Value::Float(v) => v as i64,
            Value::Int(v) => v,
            _ => panic!("{name} is a number"),
        };
        let [x, y, w, h] = ["x", "y", "width", "height"].map(side);
        assert_eq!([w, h], [60, 50]);
        let outline = app.shell.active_doc().unwrap().outline();
        assert!(!outline.is_empty(), "it is shown");
        let red = |app: &App| {
            let image = app.shell.active_doc().unwrap().image().unwrap().pyramid.clone();
            let all = (0..300 * 200).map(|i| (i % 300, i / 300));
            all.filter(|(u, v)| image.pixel(0, *u, *v) == [255, 0, 0, 255]).collect::<Vec<_>>()
        };
        let inside: Vec<_> = (y..y + h).flat_map(|v| (x..x + w).map(move |u| (u, v))).collect();
        let line = [("layer", text("1")), ("brush", text("size=400 hardness=1 color=1,0,0")), ("points", text("0,100,1 300,100,1"))];
        whole(&mut app, "brush.stroke", &line);
        assert_eq!(red(&app), inside);
        whole(&mut app, "history.undo", &[]);
        assert!(red(&app).is_empty());
        whole(&mut app, "tyrian.fill", &[("layer", Value::Int(1)), ("color", text("#FF0000"))]);
        assert_eq!(red(&app), inside);

        // A click drops it.
        let mut pointer = Pointer::new(&mut app, [700.0, 300.0]);
        pointer.send(&mut app, Mouse::ButtonPressed(Button::Left));
        let task = app.update(Message::LeftButton(false));
        super::super::tests::finish(&mut app, task);
        assert_eq!(app.shell.history().0.last().unwrap().invocation.id, "tyrian.select_none");
        assert!(app.shell.active_doc().unwrap().outline().is_empty());
    }
}
