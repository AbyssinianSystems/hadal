// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Closing document tabs: middle click, and the menu a right click opens (issue #259). The close
//! button itself is drawn by [`App::tab_bar`]. Every way in runs `doc.close` or `doc.close_others`.
//! Not on the design canvas yet: built from the ghost button and the menu bar's dropdown.

use super::{App, Message};
use abyss_hadal_core::{DocId, Invocation, Value};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer, widget::Tree};
use iced::widget::{Space, column, container, mouse_area, responsive, row};
use iced::{Element, Event, Length, Point, Rectangle, Size, mouse};

/// The open menu: whose tab was clicked, and where in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Menu {
    pub doc: DocId,
    pub at: Point,
}

/// Runs `id` on the document tab at `index`.
pub fn on_tab(id: &str, index: usize) -> Invocation {
    Invocation::new(id).arg("index", Value::Int(index as i64))
}

/// Laid over the document tab at `index`: reports middle and right clicks, and lets everything
/// else through. `mouse_area` does not say where in the window a click was.
pub struct Presses {
    pub index: usize,
    pub doc: DocId,
}

impl<Theme, R: renderer::Renderer> Widget<Message, Theme, R> for Presses {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &R, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn update(
        &mut self,
        _: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &R,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let Event::Mouse(mouse::Event::ButtonPressed(button)) = event else { return };
        let Some(at) = cursor.position_over(layout.bounds()) else { return };
        shell.publish(match button {
            mouse::Button::Middle => Message::Run(on_tab("doc.close", self.index)),
            mouse::Button::Right => Message::TabMenu(Menu { doc: self.doc, at }),
            _ => return,
        });
        shell.capture_event();
    }

    fn draw(&self, _: &Tree, _: &mut R, _: &Theme, _: &renderer::Style, _: Layout<'_>, _: mouse::Cursor, _: &Rectangle) {}
}

impl<'a> From<Presses> for Element<'a, Message> {
    fn from(p: Presses) -> Self {
        Element::new(p)
    }
}

/// The open menu over the whole window, or `None` when there is none or its document has closed.
/// A click beside it closes it.
pub fn menu(app: &App) -> Option<Element<'_, Message>> {
    let Menu { doc, at } = app.tab_menu?;
    let index = app.shell.docs().iter().position(|d| d.id() == doc)?;
    let others = app.shell.docs().len() > 1;
    let view = responsive(move |window| {
        let item = |label: &'static str, id: &str, enabled: bool| {
            app.menu_item(label, String::new(), enabled.then(|| Message::TabMenuPick(on_tab(id, index))))
        };
        let items = vec![item("Close", "doc.close", true), item("Close others", "doc.close_others", others)];
        let left = at.x.min(window.width - app.menu_panel_width()).max(0.0);
        let panel = row![Space::new().width(left), app.menu_panel(items)];
        // Opens upwards in the lower half of the window, so it always fits.
        if at.y > window.height / 2.0 {
            let panel = column![panel, Space::new().height(window.height - at.y)];
            container(panel).height(Length::Fill).align_bottom(Length::Fill).into()
        } else {
            column![Space::new().height(at.y), panel].into()
        }
    });
    Some(mouse_area(view).on_press(Message::MenuClose).on_right_press(Message::MenuClose).into())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app_with, click, shows};
    use super::*;
    use iced::mouse::Button;

    /// An app with these stub documents open, the last one active. No adapter runs here.
    fn app(test: &str, names: &[&str]) -> (App, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("hadal-gui-tabs-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = app_with(Default::default());
        for n in names {
            std::fs::write(dir.join(n), b"not read here").unwrap();
            let path = Value::Text(dir.join(n).display().to_string());
            let _ = app.update(Message::Run(Invocation::new("file.open").arg("path", path)));
        }
        (app, dir)
    }

    fn edit(app: &mut App, tab: usize) {
        let _ = app.update(Message::Run(on_tab("doc.select", tab)));
        let _ = app.update(Message::Run(Invocation::new("stub.invert")));
    }

    fn open(app: &App) -> Vec<&str> {
        app.shell.docs().iter().map(|d| d.name()).collect()
    }

    fn active(app: &App) -> &str {
        app.shell.active_doc().unwrap().name()
    }

    /// Presses and releases `button` at `at` in the real view, and feeds back what it sends.
    fn press(app: &mut App, at: Point, button: Button) {
        let mut ui = iced_test::simulator(app.view());
        ui.point_at(at);
        ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(button)), Event::Mouse(mouse::Event::ButtonReleased(button))]);
        let messages: Vec<Message> = ui.into_messages().collect();
        for m in messages {
            let _ = app.update(m);
        }
    }

    fn label(app: &App, tab: &str) -> Rectangle {
        iced_test::simulator(app.view()).find(tab).unwrap().bounds()
    }

    /// The close button of the tab labelled `tab`: right of the label's padding.
    fn cross(app: &App, tab: &str) -> Point {
        let (b, s) = (label(app, tab), &app.look.t.space);
        Point::new(b.x + b.width + s.s2 * 2.0 + 2.0, b.center_y())
    }

    #[test]
    fn the_close_button_and_a_middle_click_close_their_own_tab() {
        let (mut app, dir) = app("cross", &["one.hstb", "two.hstb", "three.hstb", "four.hstb"]);
        let at = cross(&app, "one.hstb");
        press(&mut app, at, Button::Left);
        assert_eq!((open(&app), active(&app)), (vec!["two.hstb", "three.hstb", "four.hstb"], "four.hstb"), "the shown one stays");
        let at = label(&app, "two.hstb").center();
        press(&mut app, at, Button::Middle);
        assert_eq!((open(&app), active(&app)), (vec!["three.hstb", "four.hstb"], "four.hstb"));
        // The label still switches.
        let at = label(&app, "three.hstb").center();
        press(&mut app, at, Button::Left);
        assert_eq!((open(&app), active(&app)), (vec!["three.hstb", "four.hstb"], "three.hstb"));
        let at = cross(&app, "three.hstb");
        press(&mut app, at, Button::Left);
        assert_eq!(open(&app), ["four.hstb"], "the active one");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_right_click_opens_a_menu_for_that_tab() {
        let (mut app, dir) = app("menu", &["one.hstb", "two.hstb", "three.hstb"]);
        let right = |app: &mut App, tab: &str| {
            let at = label(app, tab).center();
            press(app, at, Button::Right);
            assert!(shows(app, "Close others"));
        };
        right(&mut app, "two.hstb");
        assert_eq!(active(&app), "three.hstb", "opening the menu switches nothing");
        let _ = app.update(Message::NavKey("escape"));
        assert!(!shows(&app, "Close others"));
        right(&mut app, "two.hstb");
        let at = label(&app, "one.hstb").center();
        press(&mut app, at, Button::Middle);
        assert_eq!(app.shell.docs().len(), 3, "no click reaches a tab under the menu");
        press(&mut app, Point::new(5.0, 700.0), Button::Left);
        assert!(!shows(&app, "Close others") && app.shell.docs().len() == 3, "a click beside it only closes it");

        right(&mut app, "one.hstb");
        assert_eq!(click(&mut app, "Close"), 1);
        assert_eq!((open(&app), active(&app)), (vec!["two.hstb", "three.hstb"], "three.hstb"));
        right(&mut app, "two.hstb");
        assert_eq!(click(&mut app, "Close others"), 1);
        assert_eq!((open(&app), active(&app)), (vec!["two.hstb"], "two.hstb"));
        right(&mut app, "two.hstb");
        assert_eq!(click(&mut app, "Close others"), 0, "greyed out with no others");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Wherever the click was, the whole menu is in the window.
    #[test]
    fn the_menu_stays_in_the_window() {
        let (mut app, dir) = app("edges", &["one.hstb"]);
        let doc = app.shell.active_doc().unwrap().id();
        for at in [Point::new(1020.0, 4.0), Point::new(1020.0, 764.0), Point::new(4.0, 764.0)] {
            app.tab_menu = Some(Menu { doc, at });
            let b = label(&app, "Close others");
            assert!(b.x >= 0.0 && b.x + b.width <= 1024.0 && b.y >= 0.0 && b.y + b.height <= 768.0, "{at:?}: {b:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closing_a_tab_with_unsaved_edits_asks_first() {
        let (mut app, dir) = app("ask", &["one.hstb", "two.hstb", "three.hstb"]);
        edit(&mut app, 0);
        let _ = app.update(Message::Run(on_tab("doc.select", 2)));
        let at = cross(&app, "one.hstb •");
        press(&mut app, at, Button::Left);
        assert!(shows(&app, "Save one.hstb before closing?"));
        assert_eq!(active(&app), "one.hstb", "the one asked about is on screen");
        for button in [Button::Middle, Button::Right] {
            let at = label(&app, "two.hstb").center();
            press(&mut app, at, button);
        }
        assert!(app.shell.docs().len() == 3 && shows(&app, "Save one.hstb before closing?"), "nor through the question");
        click(&mut app, "Cancel");
        assert_eq!(app.shell.docs().len(), 3);
        let at = label(&app, "one.hstb •").center();
        press(&mut app, at, Button::Middle);
        click(&mut app, "Close without saving");
        assert_eq!(open(&app), ["two.hstb", "three.hstb"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closing_the_others_asks_about_each_and_cancel_keeps_them_all() {
        let (mut app, dir) = app("others", &["one.hstb", "two.hstb", "three.hstb", "four.hstb"]);
        for tab in 0..3 {
            edit(&mut app, tab);
        }
        let others = |app: &mut App| {
            let at = label(app, "two.hstb •").center();
            press(app, at, Button::Right);
            click(app, "Close others");
            assert!(shows(app, "Save one.hstb before closing?"));
            click(app, "Close without saving");
            assert!(shows(app, "Save three.hstb before closing?"), "not about the one that stays");
        };
        others(&mut app);
        click(&mut app, "Cancel");
        assert_eq!(app.shell.docs().len(), 4);
        others(&mut app);
        click(&mut app, "Close without saving");
        assert_eq!((open(&app), app.asks.open()), (vec!["two.hstb"], false));
        assert!(app.shell.unsaved(app.shell.active_doc().unwrap().id()), "its edits are untouched");
        let _ = std::fs::remove_dir_all(dir);
    }
}
