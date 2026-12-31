// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The crop tool. A drag on the canvas marks a rectangle of whole pixels, Enter crops to it with the
//! app's own command ([`abyss_hadal_core::Shell::crop_command`]) and Escape drops it. The mark is not part of the
//! document, and any command but a view one drops it too.

use super::{App, Message};
use abyss_hadal_core::{DocId, Invocation, Tool, Value, View};
use iced::widget::{Space, column, container, row};
use iced::{Element, Length, Task};

/// Places are in the document's pixels.
#[derive(Clone, Copy, Debug)]
pub enum Msg {
    Begin([f64; 2]),
    Move([f64; 2]),
}

/// From where the button went down to where the pointer was last.
#[derive(Clone, Copy, Debug)]
pub struct Marked {
    doc: DocId,
    /// How large the image was. On one of another size the mark would mean something else.
    size: [f64; 2],
    from: [f64; 2],
    to: [f64; 2],
}

pub fn update(app: &mut App, msg: Msg) -> Task<Message> {
    match msg {
        Msg::Begin(at) => {
            let of = app.shell.active_doc().and_then(|d| Some((d.id(), d.image()?.size())));
            app.crop = of.map(|(doc, size)| Marked { doc, size, from: at, to: at });
        }
        Msg::Move(at) => {
            if let Some(m) = &mut app.crop {
                m.to = at;
            }
        }
    }
    if let Some([x, y, width, height]) = rect(app) {
        app.set_status(format!("{width} x {height} at {x}, {y}. Enter crops, Escape drops it"), false);
    }
    Task::none()
}

/// Whether a left drag on the canvas marks a rectangle.
pub fn crops(app: &App) -> bool {
    app.shell.tool() == Tool::Crop && app.shell.crop_command().is_some()
}

/// The marked part of the active document: x, y, width and height. `None` if nothing is, or not a pixel.
pub fn rect(app: &App) -> Option<[i64; 4]> {
    let marked = app.crop.filter(|_| crops(app))?;
    let doc = app.shell.active_doc().filter(|d| d.id() == marked.doc)?;
    let size = doc.image()?.size();
    if size != marked.size {
        return None;
    }
    let side = |i: usize| {
        let edge = |v: f64| v.round().clamp(0.0, size[i]) as i64;
        let (a, b) = (edge(marked.from[i]), edge(marked.to[i]));
        (a.min(b), (a - b).abs())
    };
    let ((x, width), (y, height)) = (side(0), side(1));
    (width > 0 && height > 0).then_some([x, y, width, height])
}

pub fn apply(app: &mut App) -> Task<Message> {
    let (Some(rect), Some(id)) = (rect(app), app.shell.crop_command()) else { return Task::none() };
    let doc = app.shell.docs().active_id();
    // Only another command makes a failed engine try again.
    if doc.is_some_and(|doc| app.shell.out_of_sync(doc)) {
        app.set_status("The engine could not draw the last change. Undo it, then crop".into(), true);
        return Task::none();
    }
    if doc.is_some_and(|doc| app.shell.is_behind(doc)) {
        app.set_status("The last change is still being drawn. Press Enter again when it shows".into(), false);
        return Task::none();
    }
    let inv = ["x", "y", "width", "height"].into_iter().zip(rect);
    app.run(inv.fold(Invocation::new(id), |inv, (name, v)| inv.arg(name, Value::Int(v))))
}

/// Forgets the rectangle. `false` if there was none.
pub fn drop_mark(app: &mut App) -> bool {
    let had = rect(app).is_some();
    app.crop = None;
    if had {
        app.set_status("Nothing cropped".into(), false);
    }
    had
}

/// Shades all of the canvas but the marked part. It takes no clicks.
pub fn overlay(app: &App, view: View) -> Option<Element<'_, Message>> {
    let [x, y, width, height] = rect(app)?.map(|v| v as f64);
    let l = &app.look;
    let on_screen = |p| {
        let [x, y] = view.image_to_screen(p);
        [x.clamp(0.0, view.size[0]) as f32, y.clamp(0.0, view.size[1]) as f32]
    };
    let ([left, top], [right, bottom]) = (on_screen([x, y]), on_screen([x + width, y + height]));
    let shade = |w: Length, h: Length| container(Space::new()).width(w).height(h).style(l.fill(l.scrim));
    let (line, thick) = l.drop_line();
    let kept = container(Space::new()).width(right - left).height(bottom - top).style(move |_| container::Style {
        border: iced::Border { color: line, width: thick, ..Default::default() },
        ..Default::default()
    });
    let middle = row![shade(left.into(), Length::Fill), kept, shade(Length::Fill, Length::Fill)].height(bottom - top);
    Some(column![shade(Length::Fill, top.into()), middle, shade(Length::Fill, Length::Fill)].into())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app_with, click};
    use super::*;
    use abyss_hadal_app::{self as api, CommandSpec, Commands, EngineDocs, Kind, ParamKind, ParamSpec, PortEngine, Pyramid};
    use abyss_hadal_core::{Config, Shell};
    use iced::futures::{StreamExt, executor::block_on};
    use iced::keyboard::{self, Key, key::Named};
    use iced::mouse::{Button, Cursor, Event as Mouse};
    use iced_test::core::{clipboard, renderer::Headless};
    use iced_test::runtime::{UserInterface, user_interface::Cache};
    use std::path::Path;

    /// An app whose documents are the rectangles they were cropped to, out of 100 x 80.
    struct Pictures;

    impl api::App for Pictures {
        type Doc = Vec<[i64; 4]>;

        fn id(&self) -> &'static str {
            "pictures"
        }
        fn commands(&self, r: &mut Commands<Self::Doc>) {
            let whole = |n| ParamSpec::required(n, ParamKind::Int { min: None, max: None }, "Pixels");
            let spec = CommandSpec::new("pictures.cut", "Cut", Kind::Edit).needs_document();
            let spec = ["x", "y", "width", "height"].into_iter().fold(spec, |s, n| s.param(whole(n)));
            r.register(spec, |doc, a| {
                doc.push(["x", "y", "width", "height"].map(|n| a.int(n)));
                Ok(())
            });
        }
        fn crop(&self) -> Option<&'static str> {
            Some("pictures.cut")
        }
        fn file_types(&self) -> &'static [&'static str] {
            &["pic"]
        }
        fn new_doc(&self, _: &Path) -> Self::Doc {
            vec![]
        }
        fn engines(&mut self) -> Vec<Box<dyn PortEngine<Self::Doc>>> {
            vec![Box::new(Engine)]
        }
    }

    struct Engine;

    impl PortEngine<Vec<[i64; 4]>> for Engine {
        fn port(&self) -> &'static str {
            "pictures"
        }
        fn sync(&mut self, docs: &mut EngineDocs<Vec<[i64; 4]>>) -> Result<(), String> {
            let want: Vec<_> = docs.iter().map(|d| (d.id(), d.state().last().map_or([100, 80], |r| [r[2] as u32, r[3] as u32]))).collect();
            if want.iter().any(|(_, [w, _])| *w == 13) {
                return Err("13 is too much".into());
            }
            for (id, [w, h]) in want {
                docs.set_pixels(id, Pyramid::from_rgba8(w, h, &vec![255; (w * h * 4) as usize]));
            }
            Ok(())
        }
        fn export(&mut self, _: DocId, _: &Path) -> Result<u64, String> {
            Err("no".into())
        }
    }

    /// With a picture open and the crop tool in hand.
    fn app() -> App {
        let mut app = app_with(Config::default());
        app.shell = Shell::new(Config::default(), vec![api::link(Pictures)]).0;
        app.shell.set_viewport([400.0, 400.0]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.pic");
        std::fs::write(&path, b"x").unwrap();
        app.shell.run(&Invocation::new("file.open").arg("path", Value::Text(path.display().to_string()))).unwrap();
        assert_eq!(click(&mut app, "Crop"), 1);
        assert!(crops(&app));
        app
    }

    fn drag(app: &mut App, from: [f64; 2], to: [f64; 2]) {
        let _ = app.update(Message::Crop(Msg::Begin(from)));
        let _ = app.update(Message::Crop(Msg::Move(to)));
        let _ = app.update(Message::LeftButton(false));
    }

    fn enter(app: &mut App) -> Task<Message> {
        let (key, location) = (Key::Named(Named::Enter), keyboard::Location::Standard);
        let physical_key = keyboard::key::Physical::Code(keyboard::key::Code::Enter);
        let modifiers = keyboard::Modifiers::empty();
        let pressed =
            keyboard::Event::KeyPressed { modified_key: key.clone(), key, physical_key, location, modifiers, text: None, repeat: false };
        app.update(Message::Key(pressed))
    }

    fn cuts(app: &App) -> Vec<[i64; 4]> {
        let arg = |inv: &Invocation, n: &str| if let Value::Int(v) = inv.args[n] { v } else { panic!("{n}") };
        let edits = app.shell.history().0;
        edits.iter().map(|e| ["x", "y", "width", "height"].map(|n| arg(&e.invocation, n))).collect()
    }

    #[test]
    fn enter_crops_to_what_a_drag_marked() {
        let mut app = app();
        // Backwards, and past two sides.
        drag(&mut app, [60.4, 120.0], [-5.0, 10.6]);
        assert_eq!(rect(&app), Some([0, 11, 60, 69]));
        assert!(app.status.starts_with("60 x 69 at 0, 11"), "{}", app.status);
        drop(app.view());
        let _ = app.update(Message::Run(Invocation::new("view.zoom_in")));
        assert!(rect(&app).is_some() && cuts(&app).is_empty(), "looking closer changes nothing");
        let _ = enter(&mut app);
        assert_eq!((cuts(&app), rect(&app)), (vec![[0, 11, 60, 69]], None));
        let _ = enter(&mut app);
        assert_eq!(cuts(&app).len(), 1);
    }

    /// Sends each event through the view it is for, as the window does: the widgets keep their state from one
    /// view to the next, if they are still in the same place.
    struct Pointer {
        renderer: iced::Renderer,
        cache: Option<Cache>,
        at: [f32; 2],
    }

    impl Pointer {
        /// At `at`, in a window of 1024 x 768.
        fn new(app: &mut App, at: [f32; 2]) -> Pointer {
            let renderer = iced::Renderer::new(iced::Font::DEFAULT, 16.0.into(), None);
            let mut pointer = Pointer { renderer: block_on(renderer).unwrap(), cache: Some(Cache::default()), at };
            // The panes take their places and the canvas says how large it is.
            (0..4).for_each(|_| pointer.to(app, at));
            pointer
        }

        fn send(&mut self, app: &mut App, event: Mouse) {
            let mut messages = vec![];
            let size = iced::Size::new(1024.0, 768.0);
            let mut ui = UserInterface::build(app.view(), size, self.cache.take().unwrap(), &mut self.renderer);
            let cursor = Cursor::Available(self.at.into());
            let _ = ui.update(&[iced::Event::Mouse(event)], cursor, &mut self.renderer, &mut clipboard::Null, &mut messages);
            self.cache = Some(ui.into_cache());
            messages.into_iter().for_each(|m| drop(app.update(m)));
        }

        fn to(&mut self, app: &mut App, at: [f32; 2]) {
            self.at = at;
            self.send(app, Mouse::CursorMoved { position: at.into() });
        }

        /// Drags by `by` in ten moves.
        fn drag(&mut self, app: &mut App, by: [f32; 2]) {
            self.send(app, Mouse::ButtonPressed(Button::Left));
            let from = self.at;
            (1..=10).for_each(|i| self.to(app, [0, 1].map(|c| from[c] + by[c] * i as f32 / 10.0)));
            self.send(app, Mouse::ButtonReleased(Button::Left));
        }
    }

    #[test]
    fn a_drag_through_the_window_marks_all_the_way() {
        let mut app = app();
        let mut pointer = Pointer::new(&mut app, [420.0, 400.0]);
        pointer.drag(&mut app, [20.0, 30.0]);
        let m = app.crop.expect("on the canvas");
        assert_eq!(m.to, [m.from[0] + 20.0, m.from[1] + 30.0]);
        assert!(rect(&app).is_some_and(|r| r[2..] == [20, 30]), "it showed on the way: {m:?}");
        pointer.to(&mut app, [600.0, 420.0]);
        assert_eq!(app.crop.unwrap().to, m.to, "the drag is over");
    }

    /// Tyrian with its engines, from the pointer to the pixels.
    #[test]
    fn dragging_and_enter_crop_a_picture_in_tyrian() {
        let d = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::with_engines(d.path());
        let whole = |app: &mut App, id: &str, args: &[(&str, Value)]| {
            let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, v.clone()));
            app.shell.run(&inv).unwrap_or_else(|e| panic!("{id}: {e}"));
        };
        whole(&mut app, "tyrian.new", &[("width", Value::Int(300)), ("height", Value::Int(200))]);
        let text = |s: &str| Value::Text(s.into());
        let dab = [("layer", text("1")), ("brush", text("size=40 hardness=1 color=1,0,0")), ("points", text("150,100,1"))];
        whole(&mut app, "brush.stroke", &dab);
        assert_eq!(click(&mut app, "Crop"), 1);
        let mut pointer = Pointer::new(&mut app, [420.0, 400.0]);
        pointer.drag(&mut app, [60.0, 50.0]);
        let [x, y, w, h] = rect(&app).unwrap();
        assert_eq!([w, h], [60, 50]);
        let shown = |app: &App| app.shell.active_doc().unwrap().image().unwrap().pyramid.clone();
        let before = shown(&app);

        // Enter, and the jobs it starts.
        let task = enter(&mut app);
        let mut messages: Vec<_> = iced_test::runtime::task::into_stream(task).into_iter().collect();
        while let Some(mut stream) = messages.pop() {
            while let Some(action) = block_on(stream.next()) {
                if let iced_test::runtime::Action::Output(m) = action {
                    messages.extend(iced_test::runtime::task::into_stream(app.update(m)));
                }
            }
        }
        assert!(!app.status_error && rect(&app).is_none(), "{}", app.status);
        assert_eq!(app.shell.history().0.last().unwrap().invocation.id, "tyrian.crop");
        let after = shown(&app);
        assert_eq!([after.width, after.height], [60, 50]);
        let at = |i: i64| (i % w, i / w);
        assert!((0..w * h).map(at).all(|(u, v)| after.pixel(0, u, v) == before.pixel(0, x + u, y + v)));
        let red = (0..w * h).map(at).filter(|(u, v)| after.pixel(0, *u, *v) == [255, 0, 0, 255]).count();
        assert!(red > 0 && red < (w * h) as usize, "the dab is partly in it: {red}");
        whole(&mut app, "history.undo", &[]);
        assert_eq!([shown(&app).width, shown(&app).height], [300, 200]);
    }

    #[test]
    fn a_mark_is_for_the_picture_it_was_made_on() {
        let mut app = app();
        // An edit whose pixels are not there yet.
        let cut = |app: &App, [x, y, w, h]: [i64; 4]| {
            let args = [("x", x), ("y", y), ("width", w), ("height", h)];
            args.into_iter().fold(Invocation::new(app.shell.crop_command().unwrap()), |i, (n, v)| i.arg(n, Value::Int(v)))
        };
        let inv = cut(&app, [0, 0, 50, 40]);
        let (r, jobs) = app.shell.submit(&inv);
        r.unwrap();
        drag(&mut app, [60.0, 50.0], [90.0, 70.0]);
        assert_eq!(rect(&app), Some([60, 50, 30, 20]), "on the picture as it still shows");
        let _ = enter(&mut app);
        assert!(cuts(&app).len() == 1 && app.status.contains("still being drawn"), "{}", app.status);
        for job in jobs {
            app.shell.finish(job.run()).0.unwrap();
        }
        assert_eq!(rect(&app), None, "the picture has another size now");
        let _ = enter(&mut app);
        assert_eq!(cuts(&app).len(), 1);
        drag(&mut app, [10.0, 10.0], [30.0, 20.0]);
        let _ = enter(&mut app);
        assert_eq!(cuts(&app), [[0, 0, 50, 40], [10, 10, 20, 10]]);
    }

    #[test]
    fn enter_says_when_the_engine_failed() {
        let mut app = app();
        let cut = ["x", "y", "width", "height"].into_iter().zip([0, 0, 13, 9]);
        let inv = cut.fold(Invocation::new("pictures.cut"), |i, (n, v)| i.arg(n, Value::Int(v)));
        let (r, jobs) = app.shell.submit(&inv);
        r.unwrap();
        for job in jobs {
            app.shell.finish(job.run()).0.unwrap_err();
        }
        drag(&mut app, [10.0, 10.0], [30.0, 20.0]);
        let _ = enter(&mut app);
        assert!(cuts(&app).len() == 1 && app.status_error && app.status.contains("Undo it"), "{}", app.status);
        app.shell.run(&Invocation::new("history.undo")).unwrap();
        let _ = enter(&mut app);
        assert_eq!(cuts(&app), [[10, 10, 20, 10]]);
    }

    #[test]
    fn escape_other_commands_and_other_tools_drop_the_mark() {
        let mut app = app();
        let whole = |app: &mut App| {
            drag(app, [1.0, 1.0], [9.0, 9.0]);
            assert_eq!(rect(app), Some([1, 1, 8, 8]));
        };
        whole(&mut app);
        let _ = app.update(Message::NavKey("escape"));
        assert_eq!(rect(&app), None);
        whole(&mut app);
        let _ = app.update(Message::Command("tool.hand"));
        let _ = app.update(Message::Command("tool.crop"));
        assert_eq!(rect(&app), None);
        drag(&mut app, [5.0, 5.0], [5.2, 40.0]);
        assert_eq!(rect(&app), None, "a click is no rectangle");
        let _ = enter(&mut app);
        assert!(cuts(&app).is_empty());
    }

    #[test]
    fn the_part_that_stays_is_not_shaded() {
        let mut app = app();
        // At 100%, the picture's middle is the canvas's.
        drag(&mut app, [10.0, 20.0], [40.0, 60.0]);
        let view = app.shell.active_doc().unwrap().view([400.0, 400.0]).unwrap();
        assert_eq!((view.zoom, view.image_to_screen([10.0, 20.0])), (1.0, [160.0, 180.0]));
        assert!(overlay(&app, view).is_some());
        app.crop = None;
        assert!(overlay(&app, view).is_none());
    }

    #[test]
    fn without_an_app_that_crops_there_is_no_tool() {
        let mut app = app();
        app.shell = Shell::new(Config::default(), vec![]).0;
        assert!(!super::super::tests::shows(&app, "Crop") && !crops(&app));
    }
}
