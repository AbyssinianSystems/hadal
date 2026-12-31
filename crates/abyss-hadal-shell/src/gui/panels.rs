// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Draws the panels that apps describe (`abyss_hadal_app::panel`): the Layers and Properties panels, and what
//! stands on the canvas of a document without pixels. The description says what is there and which command each
//! control runs. The looks are the shared components'. Only what is not finished yet lives here: a drag, a
//! slider on its way, a name or a colour being typed.

use super::style::{Look, color};
use super::{App, Message, colour};
use abyss_hadal_app::Target;
use abyss_hadal_app::panel::{Blank, Button, Control, Fill, List, Panel, Picture, Role, Row, Shows};
use abyss_hadal_core::{Choice, DocId, Document, Invocation, Thumbnail, Value};
use colour_widgets as cw;
use design_components as dc;
use design_tokens::Rgba;
use iced::widget::image::Handle;
use iced::widget::{Space, button, column, container, mouse_area, pick_list, row, scrollable, slider, stack, text_input};
use iced::{Alignment, Background, Border, ContentFit, Element, Length, Task, mouse};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

const NAME_FIELD: &str = "row-name";

#[derive(Debug, Default)]
pub struct Panels {
    /// The row under the pointer.
    hover: Option<u64>,
    /// The row the button went down on, until it goes up.
    dragging: Option<u64>,
    pub modifiers: iced::keyboard::Modifiers,
    over: Option<Over>,
    /// The slider that moves and what it shows, in percent, until its command runs. Any other command drops
    /// it.
    pub sliding: Option<(Fill, u8)>,
    renaming: Option<Renaming>,
    /// Each colour control there has been.
    colours: Vec<Colour>,
    pictures: Pictures,
}

/// What a colour control shows, which need not be the document's yet.
#[derive(Clone, Debug)]
struct Colour {
    fill: Fill,
    /// It and the picker show the same colour, once it is one.
    draft: String,
    picker: cw::Picker,
    /// The document's colour when last looked at.
    seen: Option<String>,
}

impl Colour {
    fn new(fill: &Fill, start: &str) -> Colour {
        let mut picker = cw::Picker::new(cw::Space::srgb(), [0.0; 3]);
        if let Some(c) = Rgba::parse(start) {
            picker.set_rgb8([c.r, c.g, c.b]);
        }
        Colour { fill: fill.clone(), draft: start.into(), picker, seen: None }
    }

    /// Shows the document's colour if a command changed it (undo, a recipe, another document). Without one
    /// the last colour stays, to use again.
    fn follow(&mut self, now: Option<&String>) {
        if self.seen.as_ref() == now || self.picker.dragging() {
            return;
        }
        self.seen = now.cloned();
        if let Some(c) = now.and_then(|c| Rgba::parse(c)) {
            self.draft = c.hex();
            self.picker.set_rgb8([c.r, c.g, c.b]);
        }
    }
}

/// The thumbnails on show, ready to draw. Kept from one view to the next, because the renderer uploads each
/// new handle.
#[derive(Debug, Default)]
struct Pictures(RefCell<BTreeMap<(DocId, Target), (Thumbnail, Handle)>>);

impl Pictures {
    fn get(&self, doc: DocId, of: Target, thumbnail: &Thumbnail, look: &Look) -> Handle {
        let mut all = self.0.borrow_mut();
        match all.get(&(doc, of)) {
            Some((from, ready)) if Arc::ptr_eq(from.rgba(), thumbnail.rgba()) => ready.clone(),
            _ => {
                let ready = on_checkerboard(thumbnail, look);
                all.insert((doc, of), (thumbnail.clone(), ready.clone()));
                ready
            }
        }
    }

    /// Drops what `doc` does not show any more, and what other documents do.
    fn keep(&self, doc: &Document) {
        self.0.borrow_mut().retain(|(id, of), _| *id == doc.id() && doc.thumbnail(*of).is_some());
    }
}

/// The picture without see-through parts: what is behind them is the canvas's checkerboard, eight squares to
/// the longest side.
fn on_checkerboard(t: &Thumbnail, look: &Look) -> Handle {
    let (width, height) = t.size();
    let square = (width.max(height) / 8).max(1);
    let c = &look.t.color;
    let shades = [c.canvas_checker_light, c.canvas_checker_dark].map(|c| color(c).into_rgba8());
    let mut px = t.rgba().to_vec();
    for (i, px) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as u32 % width, i as u32 / width);
        let behind = shades[((x / square + y / square) % 2) as usize];
        let a = u32::from(px[3]);
        for c in 0..3 {
            px[c] = ((u32::from(px[c]) * a + u32::from(behind[c]) * (255 - a) + 127) / 255) as u8;
        }
        px[3] = 255;
    }
    Handle::from_rgba(width, height, px)
}

#[derive(Debug)]
struct Renaming {
    doc: DocId,
    row: u64,
    draft: String,
}

/// Where the pointer is during a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Over {
    /// The upper part of a row: the dragged one goes right above it.
    Above(u64),
    /// The lower part: right below it.
    Below(u64),
    /// Most of a row that can have others in it: into it, on top.
    Into(u64),
    /// The empty part of the list with this last row: to the bottom of the list.
    End(u64),
}

impl Over {
    fn row(self) -> u64 {
        let (Over::Above(id) | Over::Below(id) | Over::Into(id) | Over::End(id)) = self;
        id
    }
}

#[derive(Clone, Debug)]
pub enum Msg {
    Enter(u64),
    Leave(u64),
    /// The left button went down on a row.
    Press(u64),
    /// A click on a picture in a row.
    Picture(Invocation),
    Over(Over),
    /// The pointer left the list.
    Out,
    Slide(Fill, u8),
    /// The slider was let go, or the pointer left it after a key or the wheel moved it.
    SlideDone,
    Pick(Fill, Value),
    Rename(u64),
    Name(String),
    NameDone,
    /// The hex field of a colour control.
    Hex(Fill, String),
    Colour(Fill, cw::Input),
}

impl Panels {
    /// Gives up a drag or a rename; whether there was one.
    pub fn escape(&mut self) -> bool {
        self.over = None;
        self.dragging.take().is_some() | self.renaming.take().is_some()
    }
}

/// Every control, with those in rows of controls.
fn all<'a>(controls: &'a [Control]) -> Vec<&'a Control> {
    let inside = |c: &'a Control| if let Shows::Row { controls } = &c.shows { all(controls) } else { vec![] };
    controls.iter().flat_map(|c| std::iter::once(c).chain(inside(c))).collect()
}

/// The controls in all panels of the active document.
fn controls(app: &App) -> impl Iterator<Item = &Shows> {
    let doc = app.shell.active_doc();
    doc.into_iter().flat_map(|d| &d.shown().panels).flat_map(|p| all(&p.controls)).map(|c| &c.shows)
}

/// A row of the active document, and its list.
fn find(app: &App, id: u64) -> Option<(&List, &Row)> {
    let mut lists = controls(app).filter_map(|c| if let Shows::List(l) = c { Some(l) } else { None });
    lists.find_map(|l| Some((l, l.rows.iter().find(|r| r.id == id)?)))
}

fn percent(value: f64) -> u8 {
    (value * 100.0).round() as u8
}

/// Lets the colour controls show what the document has now.
pub fn follow(app: &mut App) {
    let Some(doc) = app.shell.active_doc() else { return };
    for c in doc.shown().panels.iter().flat_map(|p| all(&p.controls)) {
        let Shows::Colour { value, start, fill, .. } = &c.shows else { continue };
        let known = &mut app.panels.colours;
        let at = known.iter().position(|c| c.fill == *fill).unwrap_or_else(|| {
            known.push(Colour::new(fill, start));
            known.len() - 1
        });
        known[at].follow(value.as_ref());
    }
}

/// The command that puts the row `id` where `over` says. `None` if it is there already, would go into itself,
/// or cannot be moved there.
fn place(list: &List, id: u64, over: Over) -> Option<Invocation> {
    let rows = &list.rows;
    // The row that each one is in.
    let (mut parents, mut open) = (Vec::with_capacity(rows.len()), Vec::<usize>::new());
    for (i, r) in rows.iter().enumerate() {
        while open.last().is_some_and(|o| rows[*o].depth >= r.depth) {
            open.pop();
        }
        parents.push(open.last().copied());
        open.push(i);
    }
    // A place is the row it is in, and the one in there that is right below.
    let below = |parent: Option<usize>, of: Option<usize>| {
        let from = of.map_or(0, |i| i + 1);
        (from..rows.len()).find(|i| parents[*i] == parent)
    };
    let at = |id: u64| rows.iter().position(|r| r.id == id);
    let (parent, mut under) = match over {
        Over::Above(id) => (parents[at(id)?], at(id)),
        Over::Below(id) => (parents[at(id)?], below(parents[at(id)?], at(id))),
        Over::Into(id) => (at(id), below(Some(at(id)?), None)),
        Over::End(last) => at(last).map(|_| (None, None))?,
    };
    let row = at(id)?;
    let from = parents[row];
    if under == Some(row) {
        under = below(from, Some(row));
    }
    if (parent, under) == (from, below(from, Some(row))) {
        return None;
    }
    let mut outer = parent;
    while let Some(i) = outer {
        if i == row {
            return None;
        }
        outer = parents[i];
    }
    let to = match (under, parent) {
        (Some(i), _) => &rows[i].above,
        (None, Some(i)) => rows[i].bottom.as_ref()?,
        (None, None) => list.bottom.as_ref()?,
    };
    let mut inv = rows[row].moves.clone()?;
    inv.args.extend(to.clone());
    Some(inv)
}

/// The left button went up, wherever the pointer is.
pub fn release(app: &mut App) -> Task<Message> {
    let (from, over) = (app.panels.dragging.take(), app.panels.over.take());
    let Some((list, row)) = from.and_then(|id| find(app, id)) else { return Task::none() };
    let inv = match over {
        // It did not leave its row. One of several selected rows only now becomes the only one, because all of
        // them could have been dragged.
        None | Some(Over::Above(_) | Over::Below(_) | Over::Into(_)) if over.is_none_or(|o| o.row() == row.id) => {
            row.select.clone().filter(|_| row.selected && list.rows.iter().filter(|r| r.selected).nth(1).is_some())
        }
        Some(over) => place(list, row.id, over),
        None => None,
    };
    inv.map_or_else(Task::none, |inv| app.run(inv))
}

/// Runs the rename being typed, if it changes anything.
fn finish_rename(app: &mut App) -> Task<Message> {
    let Some(r) = app.panels.renaming.take() else { return Task::none() };
    let name = r.draft.trim();
    let same_doc = app.shell.docs().active_id() == Some(r.doc);
    let old = find(app, r.row).filter(|(_, old)| same_doc && !name.is_empty() && old.name != name);
    match old.and_then(|(_, old)| Some(old.rename.as_ref()?.with(Value::Text(name.into())))) {
        Some(inv) => app.run(inv),
        None => Task::none(),
    }
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    match m {
        Msg::Enter(id) => app.panels.hover = Some(id),
        // Leaving one row and entering the next can arrive in either order.
        Msg::Leave(id) => drop(app.panels.hover.take_if(|h| *h == id)),
        Msg::Press(id) => {
            if app.panels.renaming.as_ref().is_some_and(|r| r.row == id) {
                return Task::none();
            }
            let renamed = finish_rename(app);
            let held = app.panels.modifiers;
            let more = find(app, id).and_then(|(_, r)| match () {
                () if held.command() => r.also.clone(),
                () if held.shift() => r.through.clone(),
                () => None,
            });
            if let Some(inv) = more {
                return renamed.chain(app.run(inv));
            }
            (app.panels.dragging, app.panels.over) = (Some(id), None);
            let select = find(app, id).filter(|(_, r)| !r.selected).and_then(|(_, r)| r.select.clone());
            return match select {
                Some(inv) => renamed.chain(app.run(inv)),
                None => renamed,
            };
        }
        Msg::Picture(inv) => {
            let renamed = finish_rename(app);
            return renamed.chain(app.run(inv));
        }
        Msg::Over(over) => app.panels.over = app.panels.dragging.map(|_| over),
        Msg::Out => app.panels.over = None,
        Msg::Slide(fill, p) => app.panels.sliding = Some((fill, p)),
        Msg::SlideDone => {
            let Some((of, p)) = app.panels.sliding.take() else { return Task::none() };
            let changed = controls(app).any(|c| matches!(c, Shows::Slider { value, fill, .. } if *fill == of && percent(*value) != p));
            if changed {
                return app.run(of.with(Value::Float(f64::from(p) / 100.0)));
            }
        }
        Msg::Pick(of, v) => {
            let same = controls(app).any(|c| matches!(c, Shows::Pick { picked, fill, .. } if *fill == of && picked.as_ref() == Some(&v)));
            if !same {
                return app.run(of.with(v));
            }
        }
        Msg::Rename(id) => {
            app.panels.dragging = None;
            if app.panels.modifiers.command() || app.panels.modifiers.shift() {
                return Task::none();
            }
            let Some(doc) = app.shell.docs().active_id() else { return Task::none() };
            let Some(draft) = find(app, id).filter(|(_, r)| r.rename.is_some()).map(|(_, r)| r.name.clone()) else {
                return Task::none();
            };
            app.panels.renaming = Some(Renaming { doc, row: id, draft });
            return iced::widget::operation::focus(NAME_FIELD).chain(iced::widget::operation::select_all(NAME_FIELD));
        }
        Msg::Name(s) => {
            if let Some(r) = &mut app.panels.renaming {
                r.draft = s;
            }
        }
        Msg::NameDone => return finish_rename(app),
        Msg::Hex(of, s) => {
            if let Some(c) = app.panels.colours.iter_mut().find(|c| c.fill == of) {
                if let Some(c8) = Rgba::parse(&s) {
                    c.picker.set_rgb8([c8.r, c8.g, c8.b]);
                }
                c.draft = s;
            }
        }
        // The hex field follows the drag; the drag's end runs one command, so it is one undo step.
        Msg::Colour(of, input) => {
            let layout = colour::picker_layout(&app.look);
            let Some(c) = app.panels.colours.iter_mut().find(|c| c.fill == of) else { return Task::none() };
            let Some(change) = c.picker.input(input, &layout) else { return Task::none() };
            let [r, g, b] = c.picker.rgb8();
            c.draft = Rgba { r, g, b, a: 255 }.hex();
            let same = c.seen.as_deref().and_then(Rgba::parse).is_some_and(|c| [c.r, c.g, c.b] == [r, g, b]);
            if change == cw::Change::Done && !same {
                let inv = of.with(Value::Text(c.draft.clone()));
                return app.run(inv);
            }
        }
    }
    Task::none()
}

pub fn layers(app: &App) -> Element<'_, Message> {
    let s = &app.look.t.space;
    let Some(doc) = app.shell.active_doc() else { return app.note("No document.") };
    let Some(panel) = doc.panel(Panel::LAYERS) else { return app.note("This document has no layers.") };
    app.panels.pictures.keep(doc);
    column(view_all(app, doc, panel)).spacing(s.s3).padding(s.s5).into()
}

pub fn properties(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let (s, ty) = (&l.t.space, &l.t.type_);
    let Some(doc) = app.shell.active_doc() else { return app.note("No document.") };
    let title = column![
        app.label(doc.name().to_string(), &ty.heading).color(l.text),
        app.label(doc.path().display().to_string(), &ty.mono).color(l.text_muted),
    ]
    .spacing(s.s3);
    let controls = match doc.panel(Panel::PROPERTIES) {
        Some(panel) => view_all(app, doc, panel),
        None => vec![text(app, Role::Note, "No properties for this document.")],
    };
    column![title].extend(controls).spacing(s.s3).padding(s.s5).into()
}

/// What stands on the canvas of a document without pixels, if its app says.
pub fn canvas<'a>(app: &'a App, doc: &'a Document) -> Option<Vec<Element<'a, Message>>> {
    Some(view_all(app, doc, doc.panel(Panel::CANVAS)?))
}

fn view_all<'a>(app: &'a App, doc: &'a Document, panel: &'a Panel) -> Vec<Element<'a, Message>> {
    panel.controls.iter().map(|c| view(app, doc, c)).collect()
}

fn view<'a>(app: &'a App, doc: &'a Document, c: &'a Control) -> Element<'a, Message> {
    let s = &app.look.t.space;
    match &c.shows {
        Shows::Text { text: t, role } => text(app, *role, t),
        Shows::Buttons { buttons } => {
            // Several are narrower, to fit in a narrow panel.
            let side = if buttons.len() > 1 { s.s3 } else { s.s4 };
            let one = |b: &Button| {
                // On one line, also where the font's sizes are rounded (Windows) and it seems not to fit.
                let label = app.label(b.label.clone(), &app.look.t.type_.ui).wrapping(iced::widget::text::Wrapping::None);
                let look = button(label).padding([s.s2, side]).style(app.look.secondary());
                app.tip(look.on_press_maybe(b.on.then(|| Message::Run(b.run.clone()))), &b.run.id)
            };
            // In a narrow panel the last one would shrink to nothing.
            row(buttons.iter().map(one)).spacing(s.s2).wrap().vertical_spacing(s.s2).into()
        }
        Shows::Row { controls } => row(controls.iter().map(|c| container(view(app, doc, c)).width(Length::FillPortion(1)).into()))
            .spacing(s.s4)
            .align_y(Alignment::Center)
            .into(),
        Shows::Pick { options, picked, empty, fill } => pick(app, options, picked.as_ref(), empty, fill),
        Shows::Slider { value, on, fill } => slide(app, *value, *on, fill),
        Shows::Colour { value, start, fill, clear } => colour_control(app, value.as_deref(), start, fill, clear.as_ref()),
        Shows::List(list) => container(rows(app, doc, list)).height(Length::Fill).into(),
        Shows::Unknown => text(app, Role::Note, &format!("This version of Hadal cannot show \u{201C}{}\u{201D}.", c.name)),
    }
}

fn text<'a>(app: &App, role: Role, t: &str) -> Element<'a, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    match role {
        Role::Heading => app.label(t.to_uppercase(), &ty.label).color(l.text_muted).into(),
        Role::Status => {
            let line = app.label(t.to_string(), &ty.label).color(l.text_secondary).wrapping(iced::widget::text::Wrapping::None);
            container(line).width(Length::Fill).clip(true).into()
        }
        Role::Values => app.label(t.to_string(), &ty.mono).color(l.text_secondary).into(),
        Role::Note => app.label(t.to_string(), &ty.body).color(l.text_muted).into(),
    }
}

fn pick<'a>(app: &App, options: &'a [Choice], picked: Option<&Value>, empty: &str, fill: &'a Fill) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let picked = options.iter().find(|o| Some(&o.value) == picked).cloned();
    let list = pick_list(options, picked, |c| Message::Panels(Msg::Pick(fill.clone(), c.value)))
        .placeholder(empty.to_string())
        .text_size(l.t.type_.ui.size)
        .padding([s.s2, s.s3])
        .width(Length::Fill)
        .style(l.pick_list())
        .menu_style(l.pick_menu());
    app.tip(list, &fill.run.id)
}

fn slide<'a>(app: &App, value: f64, on: bool, fill: &'a Fill) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let now = app.panels.sliding.as_ref().filter(|(of, _)| of == fill).map_or(percent(value), |(_, p)| *p);
    let done = || Message::Panels(Msg::SlideDone);
    let bar: Element<'a, Message> = match on {
        true => {
            let bar = slider(0..=100, now, |p| Message::Panels(Msg::Slide(fill.clone(), p)));
            mouse_area(bar.on_release(done()).style(l.slider())).on_exit(done()).into()
        }
        false => Space::new().width(Length::Fill).into(),
    };
    row![
        app.tip(bar, &fill.run.id),
        app.label(format!("{now}%"), &l.t.type_.mono).color(l.text_secondary).width(s.s7).align_x(Alignment::End),
    ]
    .spacing(s.s3)
    .align_y(Alignment::Center)
    .into()
}

fn colour_control<'a>(app: &App, value: Option<&str>, start: &str, fill: &'a Fill, clear: Option<&Button>) -> Element<'a, Message> {
    let l = &app.look;
    let (s, ty) = (&l.t.space, &l.t.type_);
    let known = app.panels.colours.iter().find(|c| c.fill == *fill);
    let now = known.map_or_else(|| Cow::Owned(Colour::new(fill, value.unwrap_or(start))), Cow::Borrowed);
    let shade = value.and_then(Rgba::parse).map_or(l.surface_3, color);
    let (line, radius) = (l.border_strong, l.t.radius.sm);
    let swatch = container(Space::new()).width(s.s6).height(s.s6).style(move |_| container::Style {
        background: Some(shade.into()),
        border: Border { color: line, width: 1.0, radius: radius.into() },
        ..Default::default()
    });
    let set = Message::Run(fill.with(Value::Text(now.draft.clone())));
    let words = |label: &str| button(app.label(label.to_string(), &ty.ui)).padding([s.s2, s.s4]);
    let mut line = row![
        swatch,
        text_input("RRGGBB", &now.draft)
            .on_input(|t| Message::Panels(Msg::Hex(fill.clone(), t)))
            .on_submit(set.clone())
            .size(ty.mono.size)
            .font(l.font(&ty.mono))
            .padding(s.s2)
            .width(s.s8 * 2.0)
            .style(l.field(Rgba::parse(&now.draft).is_none())),
        app.tip(words("Set").style(l.primary()).on_press(set), &fill.run.id),
    ]
    .spacing(s.s3)
    .align_y(Alignment::Center);
    if let Some(b) = clear {
        let clear = words(&b.label).style(l.ghost()).on_press_maybe(b.on.then(|| Message::Run(b.run.clone())));
        line = line.push(app.tip(clear, &b.run.id));
    }
    let on_input = Box::new(|i| Message::Panels(Msg::Colour(fill.clone(), i)));
    column![colour::picker(l, &now.picker, &colour::picker_layout(l), Some(on_input)), line].spacing(s.s3).into()
}

fn rows<'a>(app: &'a App, doc: &Document, list: &'a List) -> Element<'a, Message> {
    let l = &app.look;
    let Some(last) = list.rows.last() else { return app.note(list.empty.clone()) };
    let dragged = app.panels.dragging.zip(app.panels.over);
    let at = dragged.filter(|(row, over)| place(list, *row, *over).is_some()).map(|(_, over)| over);
    // The end of the list is under its last row.
    let at = at.map(|over| if let Over::End(last) = over { Over::Below(last) } else { over });
    let renaming = app.panels.renaming.as_ref().filter(|r| r.doc == doc.id());
    let rows = list.rows.iter().map(|r| view_row(app, doc, r, at, renaming.filter(|n| n.row == r.id)));
    let mut rest = mouse_area(Space::new().width(Length::Fill).height(l.t.control.row_height));
    if app.panels.dragging.is_some() {
        let end = Over::End(last.id);
        rest = rest.on_move(move |_| Message::Panels(Msg::Over(end)));
    }
    mouse_area(scrollable(column(rows).push(rest))).on_exit(Message::Panels(Msg::Out)).into()
}

fn view_row<'a>(app: &'a App, doc: &Document, r: &'a Row, mark: Option<Over>, renaming: Option<&'a Renaming>) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let ty = &l.t.type_;
    let id = r.id;
    let visible = r.visible.as_ref().is_none_or(|v| v.on);
    let indent = s.s5 * r.depth as f32;
    let dragged = app.panels.dragging == Some(id) && app.panels.over.is_some();
    // The states exclude each other on the board, but a hidden row can be selected or hovered: then
    // the row is the selected or hovered one, with a hidden one's name and thumbnail.
    let state = match r.selected {
        true => dc::Row::Selected,
        false if app.panels.hover == Some(id) || dragged => dc::Row::Hover,
        false => dc::Row::Default,
    };
    let (g, faded) = (dc::row(&l.t, state), dc::row(&l.t, dc::Row::Hidden));
    let (name_colour, opacity) = if visible { (g.look.text, g.thumb_opacity) } else { (faded.look.text, faded.thumb_opacity) };

    let name: Element<'_, Message> = match renaming {
        Some(r) => text_input("Name", &r.draft)
            .id(NAME_FIELD)
            .on_input(|t| Message::Panels(Msg::Name(t)))
            .on_submit(Message::Panels(Msg::NameDone))
            .size(ty.ui.size)
            .padding(s.s1)
            .style(l.field(r.draft.trim().is_empty()))
            .into(),
        None => app.label(&r.name, &ty.ui).color(color(name_colour)).wrapping(iced::widget::text::Wrapping::None).into(),
    };
    let mut body = row![Space::new().width(indent)].spacing(s.s3).align_y(Alignment::Center);
    if let Some(v) = &r.visible {
        let eye = button(app.label(if v.on { "●" } else { "○" }, &ty.ui)).padding(s.s1).style(l.ghost());
        body = body.push(app.tip(eye.on_press(Message::Run(v.run.clone())), &v.run.id));
    }
    if !r.pictures.is_empty() {
        let all = r.pictures.iter().map(|p| picture(app, doc, p, g.thumb_border, opacity, faded.thumb_opacity));
        body = body.push(row(all).align_y(Alignment::Center));
    }
    let body =
        body.push(container(name).width(Length::Fill).clip(true)).push(app.label(r.notes.join(" · "), &ty.label).color(color(g.meta)));
    let body = container(body).width(Length::Fill).height(g.height).center_y(g.height).padding([0.0, s.s3]).style(l.boxed(g.look));

    let (line, thick) = l.drop_line();
    let bar = |at: Alignment| {
        container(container(Space::new()).width(Length::Fill).height(thick).style(l.fill(line)))
            .padding(iced::Padding::ZERO.left(indent))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(at)
            .into()
    };
    let mark: Element<'_, Message> = match mark {
        Some(Over::Above(over)) if over == id => bar(Alignment::Start),
        Some(Over::Below(over)) if over == id => bar(Alignment::End),
        Some(Over::Into(over)) if over == id => {
            container(Space::new()).width(Length::Fill).height(Length::Fill).style(l.fill(l.drop_overlay())).into()
        }
        _ => Space::new().into(),
    };
    // Always a stack, so a drag does not rebuild the row's widget state.
    let mut area = mouse_area(stack![body, mark])
        .on_enter(Message::Panels(Msg::Enter(id)))
        .on_exit(Message::Panels(Msg::Leave(id)))
        .on_press(Message::Panels(Msg::Press(id)))
        .on_double_click(Message::Panels(Msg::Rename(id)));
    if app.panels.dragging.is_some() {
        let (group, height) = (r.bottom.is_some(), g.height);
        area = area.interaction(mouse::Interaction::Grabbing).on_move(move |p| {
            Message::Panels(Msg::Over(match group {
                true if p.y > height / 4.0 => Over::Into(id),
                false if p.y > height / 2.0 => Over::Below(id),
                _ => Over::Above(id),
            }))
        });
    }
    area.into()
}

/// One that can be picked has a frame while it is, and one that is off is crossed out.
fn picture<'a>(app: &App, doc: &Document, p: &'a Picture, line: Rgba, opacity: f32, off: f32) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let shade = if p.off { opacity.min(off) } else { opacity };
    let fill = match p.blank {
        Blank::Nothing => l.canvas_surround,
        Blank::Colour { rgba: [r, g, b, a] } => iced::Color { r, g, b, a },
        Blank::Group => iced::Color::TRANSPARENT,
    };
    let mut shown: Element<'a, Message> = match p.of.and_then(|of| thumbnail(app, doc, of, line, shade)) {
        Some(thumbnail) => thumbnail,
        None if p.blank == Blank::Group => {
            let mark = app.label("▾", &l.t.type_.ui).color(l.text_secondary.scale_alpha(shade));
            container(mark).center_x(s.s7 - s.s1).center_y(s.s6 - s.s1).into()
        }
        None => swatch(app, Space::new().into(), fill, line, shade),
    };
    if p.off {
        let cross = app.label("×", &l.t.type_.ui).color(l.accent);
        shown = stack![shown, container(cross).center(Length::Fill)].into();
    }
    let Some(pick) = &p.pick else { return shown };
    let (line, radius) = (if p.picked { l.accent } else { iced::Color::TRANSPARENT }, l.t.radius.sm);
    let framed = container(shown)
        .padding(s.s1 / 2.0)
        .style(move |_| container::Style { border: Border { color: line, width: 1.0, radius: radius.into() }, ..Default::default() });
    app.tip(mouse_area(framed).on_press(Message::Panels(Msg::Picture(pick.clone()))), &pick.id)
}

/// What the engine last showed of a layer or a mask, whole, in the middle of a swatch.
fn thumbnail<'a>(app: &App, doc: &Document, of: Target, line: Rgba, opacity: f32) -> Option<Element<'a, Message>> {
    let l = &app.look;
    let ready = app.panels.pictures.get(doc.id(), of, doc.thumbnail(of)?, l);
    let shown = iced::widget::image(ready).width(Length::Fill).height(Length::Fill).content_fit(ContentFit::Contain).opacity(opacity);
    Some(swatch(app, shown.into(), l.canvas_surround, line, opacity))
}

fn swatch<'a>(app: &App, inside: Element<'a, Message>, fill: iced::Color, line: Rgba, opacity: f32) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let (width, height) = (s.s7 - s.s1, s.s6 - s.s1);
    let (fill, line, radius) = (fill.scale_alpha(opacity), color(line).scale_alpha(opacity), l.t.radius.sm);
    container(inside)
        .padding(1.0)
        .width(width)
        .height(height)
        .style(move |_| container::Style {
            background: Some(Background::Color(fill)),
            border: Border { color: line, width: 1.0, radius: radius.into() },
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app_with, finish, history, open_stub, shows, with_engines};
    use super::*;
    use abyss_hadal_app::{CommandSpec, Commands, Kind, ParamKind, ParamSpec, Shown, link};
    use abyss_hadal_core::{Config, Shell};
    use iced::mouse::{Button, Event as Mouse};
    use iced::{Point, Rectangle};

    fn run(app: &mut App, id: &str, args: &[(&str, Value)]) {
        let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, v.clone()));
        let _ = app.update(Message::Run(inv));
        assert!(!app.status_error, "{id}: {}", app.status);
    }

    /// Opens a file of this name. It only has to exist: reading it is the engine's work, and none runs
    /// here.
    fn open(app: &mut App, name: &str) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, b"not read here").unwrap();
        run(app, "file.open", &[("path", Value::Text(path.display().to_string()))]);
    }

    /// The panel on a picture with a layer above it and group 3 on top, which holds layer 4.
    fn app() -> App {
        let mut app = app_with(Config::default());
        open(&mut app, "picture.png");
        run(&mut app, "layout.select_tab", &[("panel", Value::Text("layers".into()))]);
        run(&mut app, "tyrian.add_layer", &[]);
        run(&mut app, "tyrian.add_group", &[]);
        run(&mut app, "tyrian.add_layer", &[("group", Value::Int(3))]);
        assert_eq!(tree(&app), [(3, 0), (4, 1), (2, 0), (1, 0)]);
        app
    }

    /// The Layers panel's list.
    fn list(app: &App) -> &List {
        controls(app).find_map(|c| if let Shows::List(l) = c { Some(l) } else { None }).unwrap()
    }
    fn tree(app: &App) -> Vec<(u64, u32)> {
        list(app).rows.iter().map(|r| (r.id, r.depth)).collect()
    }
    fn selected(app: &App) -> u64 {
        list(app).rows.iter().find(|r| r.selected).unwrap().id
    }
    fn entry(app: &App, id: u64) -> &Row {
        find(app, id).unwrap().1
    }
    fn is_visible(app: &App, id: u64) -> bool {
        entry(app, id).visible.as_ref().unwrap().on
    }
    /// The opacity of the selected layer, in percent.
    fn opacity(app: &App) -> u8 {
        controls(app).find_map(|c| if let Shows::Slider { value, .. } = c { Some(percent(*value)) } else { None }).unwrap()
    }
    /// The blend mode of the selected layer.
    fn blend(app: &App) -> (Fill, Value) {
        let all = controls(app).find_map(|c| if let Shows::Pick { fill, picked, .. } = c { Some((fill, picked)) } else { None });
        all.map(|(fill, picked)| (fill.clone(), picked.clone().unwrap())).unwrap()
    }
    fn text(s: &str) -> Value {
        Value::Text(s.into())
    }
    fn on_layer(id: &str, layer: i64) -> Invocation {
        Invocation::new(id).arg("layer", Value::Int(layer))
    }
    /// How many edits there are, and the last one.
    fn last(app: &App) -> (usize, Invocation) {
        let done = app.shell.history().0;
        (done.len(), done.last().unwrap().invocation.clone())
    }
    /// The app in a window of the size it starts with.
    fn window(app: &App) -> iced_test::Simulator<'_, Message> {
        let (width, height) = super::super::WINDOW;
        iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(width, height), app.view())
    }
    /// Clicks what shows `label`, in a window of that size. Returns how many messages it sent.
    fn click(app: &mut App, label: &str) -> usize {
        super::super::tests::click_in(app, super::super::WINDOW, label)
    }
    fn bounds(app: &App, label: &str) -> Rectangle {
        window(app).find(label).unwrap_or_else(|e| panic!("{label}: {e}")).bounds()
    }

    /// Sends what the pointer does at each point to one view, and its messages to `update`.
    fn pointer(app: &mut App, events: &[(Point, Option<Mouse>)]) {
        let mut ui = window(app);
        for (at, event) in events {
            ui.point_at(*at);
            ui.simulate([iced::Event::Mouse(Mouse::CursorMoved { position: *at })]);
            ui.simulate(event.map(iced::Event::Mouse));
        }
        for m in ui.into_messages().collect::<Vec<_>>() {
            let _ = app.update(m);
        }
    }

    #[test]
    fn it_says_why_it_is_empty() {
        let mut app = app_with(Config::default());
        run(&mut app, "layout.select_tab", &[("panel", Value::Text("layers".into()))]);
        assert!(shows(&app, "No document."));
        open(&mut app, "in.hstb");
        assert!(shows(&app, "This document has no layers."));
        open(&mut app, "picture.png");
        assert_eq!(click(&mut app, "Delete"), 1);
        assert!(shows(&app, "No layers."));
        assert_eq!(click(&mut app, "Delete"), 0, "nothing to delete");
        assert_eq!(click(&mut app, "Add layer"), 1);
        assert_eq!(tree(&app), [(2, 0)]);
    }

    /// #293: a colour typed in a command's form needs no `#`, and history still holds one.
    #[test]
    fn a_fill_colour_needs_no_hash() {
        use super::super::palette::Msg as Palette;
        let mut app = app();
        let _ = app.command("tyrian.add_fill_layer");
        let mut send = |m| drop(app.update(Message::Palette(m)));
        send(Palette::Field(0, "ff88".into()));
        send(Palette::Submit);
        send(Palette::Field(0, "ff8800".into()));
        send(Palette::Submit);
        assert!(!app.status_error, "{}", app.status);
        let (edits, inv) = last(&app);
        assert_eq!((edits, inv.id.as_str()), (4, "tyrian.add_fill_layer"), "the short one was refused");
        assert_eq!(inv.args["color"], Value::Text("#FF8800".into()));
    }

    #[test]
    fn layers_are_selected_added_and_deleted() {
        let mut app = app();
        assert!(["Background", "Layer 2", "Group 3", "Layer 4"].iter().all(|n| shows(&app, n)));
        let edits = last(&app).0;
        click(&mut app, "Layer 2");
        assert_eq!((selected(&app), last(&app).0), (2, edits), "selecting is no edit");
        // Above the selected layer, or into the selected group.
        click(&mut app, "Add layer");
        assert_eq!((selected(&app), tree(&app)), (5, vec![(3, 0), (4, 1), (5, 0), (2, 0), (1, 0)]));
        click(&mut app, "Group 3");
        click(&mut app, "Add group");
        assert_eq!((selected(&app), tree(&app)), (6, vec![(3, 0), (6, 1), (4, 1), (5, 0), (2, 0), (1, 0)]));
        click(&mut app, "Group 3");
        click(&mut app, "Delete");
        assert_eq!((selected(&app), tree(&app)), (5, vec![(5, 0), (2, 0), (1, 0)]));
        run(&mut app, "history.undo", &[]);
        assert_eq!((selected(&app), tree(&app).len()), (3, 6));
    }

    #[test]
    fn the_delete_form_starts_on_the_selected_layer() {
        let mut app = app();
        click(&mut app, "Layer 2");
        let _ = app.command("tyrian.remove_layer");
        assert!(app.shell.palette_open(), "it asks first");
        click(&mut app, "Run");
        assert_eq!((tree(&app), app.shell.palette_open()), (vec![(3, 0), (4, 1), (1, 0)], false));
        assert_eq!(last(&app).1, on_layer("tyrian.remove_layer", 2), "history holds the id");

        for id in [3, 1] {
            run(&mut app, "tyrian.remove_layer", &[("layer", Value::Int(id))]);
        }
        let _ = app.command("tyrian.remove_layer");
        assert!(!app.shell.palette_open(), "no layer to pick, so no form");
        assert_eq!(app.status, "this document has no layers");
    }

    /// #299: every value but the new name is picked from a list.
    #[test]
    fn a_layer_is_moved_from_its_form() {
        use super::super::palette::Msg as Palette;
        let mut app = app();
        click(&mut app, "Layer 2");
        let choose = |app: &mut App, param: usize, label: &str| {
            let source = app.shell.registry().spec("tyrian.move_layer").unwrap().params[param].choices.unwrap();
            let choice = app.shell.choices(source).list.into_iter().find(|c| c.label == label).unwrap();
            let _ = app.update(Message::Palette(Palette::Choose(param, choice)));
        };
        let _ = app.command("tyrian.move_layer");
        assert!(shows(&app, "Layer") && shows(&app, "Above (optional)") && shows(&app, "Group (optional)"), "pickers, not text fields");
        // As it opens, it moves the selected layer to the top.
        click(&mut app, "Run");
        assert_eq!((tree(&app), app.shell.palette_open()), (vec![(2, 0), (3, 0), (4, 1), (1, 0)], false));

        let _ = app.command("tyrian.move_layer");
        choose(&mut app, 0, "Background");
        choose(&mut app, 1, "At the bottom");
        choose(&mut app, 2, "Group 3");
        click(&mut app, "Run");
        assert_eq!(tree(&app), [(2, 0), (3, 0), (4, 1), (1, 1)]);
        let want = on_layer("tyrian.move_layer", 1).arg("above", Value::Int(0)).arg("group", Value::Int(3));
        assert_eq!(last(&app).1, want, "history holds the ids");
    }

    #[test]
    fn every_button_shows_in_a_narrow_panel() {
        let mut app = app();
        click(&mut app, "Add mask");
        for width in [700.0, 1024.0, 1600.0] {
            let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(width, 1000.0), app.view());
            let line = app.look.t.type_.ui.size * 1.5;
            // Whole, and on one line.
            let full = |b: Rectangle, seen: Option<Rectangle>| {
                b.width > 1.0 && b.height < line && seen.is_some_and(|s| (s.width - b.width).abs() < 0.1)
            };
            let layer = ["Add layer", "Add group", "Delete", "Duplicate", "Group", "Merge", "Flatten", "Lock", "Lock alpha"];
            for label in layer.into_iter().chain(["Add mask", "Remove", "Invert", "On/off"]) {
                let found = ui.find(label).unwrap();
                assert!(full(found.bounds(), found.visible_bounds()), "{label} at {width}: {found:?}");
            }
        }
    }

    /// A double click selects with its first click, and has to find the same row under the second.
    #[test]
    fn the_rows_stay_where_they_are_when_the_selection_changes() {
        let mut app = app();
        click(&mut app, "Layer 2");
        click(&mut app, "Add mask");
        // High enough for the list also when the buttons take many lines.
        for width in [700.0, 1024.0, 1600.0] {
            let mut top = [true, false].map(|masked| {
                click(&mut app, if masked { "Layer 2" } else { "Background" });
                let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(width, 1400.0), app.view());
                let name = ui.find("Layer 2").unwrap();
                assert!(name.visible_bounds().is_some_and(|b| b.width > 1.0), "the name shows next to the mask at {width}");
                name.bounds().y
            });
            top.sort_by(f32::total_cmp);
            assert_eq!(top[0], top[1], "at {width}");
        }
    }

    #[test]
    fn the_dot_hides_and_shows() {
        let mut app = app();
        // The topmost one is the group's.
        click(&mut app, "●");
        assert_eq!((is_visible(&app, 3), selected(&app)), (false, 4), "the selection stays");
        assert_eq!(last(&app).1.id, "tyrian.set_layer_visible");
        click(&mut app, "○");
        assert!(is_visible(&app, 3));
    }

    #[test]
    fn masks_are_made_and_changed_with_buttons() {
        let mut app = app();
        let mask = |app: &App| {
            // Whether there is one, it is on, and it is black where nothing is painted.
            let mask = entry(app, 2).pictures.get(1);
            let black = Blank::Colour { rgba: [0.0, 0.0, 0.0, 1.0] };
            (mask.is_some(), mask.is_some_and(|m| !m.off), mask.is_some_and(|m| m.blank == black))
        };
        click(&mut app, "Layer 2");
        assert_eq!((click(&mut app, "Invert"), click(&mut app, "On/off")), (0, 0), "no mask yet");
        for (button, id, want) in [
            ("Add mask", "tyrian.add_mask", (true, true, false)),
            ("Invert", "tyrian.invert_mask", (true, true, true)),
            ("On/off", "tyrian.set_mask_enabled", (true, false, true)),
            ("On/off", "tyrian.set_mask_enabled", (true, true, true)),
            ("Remove", "tyrian.remove_mask", (false, false, false)),
        ] {
            assert_eq!(click(&mut app, button), 1);
            assert_eq!((last(&app).1.id.as_str(), mask(&app)), (id, want), "{button}");
        }
        run(&mut app, "history.undo", &[]);
        assert_eq!(mask(&app), (true, true, true));
        // The buttons are for the selected layer.
        click(&mut app, "Background");
        assert_eq!((click(&mut app, "Remove"), click(&mut app, "Add mask")), (0, 1));
    }

    #[test]
    fn a_click_picks_the_layer_or_its_mask_to_paint_on() {
        let mut app = app();
        click(&mut app, "Layer 2");
        click(&mut app, "Add mask");
        let on_mask = |app: &App| (selected(app), list(app).rows.iter().any(|r| r.pictures.get(1).is_some_and(|m| m.picked)));
        assert_eq!((on_mask(&app), shows(&app, "Painting on the mask")), ((2, true), true));
        let edits = last(&app).0;
        // The thumbnails have no text to find: they are left of the name, the mask's next to it.
        let thumb = |app: &App, nth: f32| {
            let (name, s) = (bounds(app, "Layer 2"), &app.look.t.space);
            Point::new(name.x - s.s3 - s.s7 * (nth + 0.5), name.center_y())
        };
        let press = |app: &mut App, nth: f32| {
            // The last click let go.
            let _ = app.update(Message::LeftButton(false));
            let at = thumb(app, nth);
            pointer(app, &[(at, Some(Mouse::ButtonPressed(Button::Left))), (at, Some(Mouse::ButtonReleased(Button::Left)))]);
            assert_eq!(app.panels.dragging, None);
        };
        press(&mut app, 1.0);
        assert_eq!((on_mask(&app), shows(&app, "Painting on the mask")), ((2, false), false));
        press(&mut app, 0.0);
        assert_eq!(on_mask(&app), (2, true));
        // A click on the row it is in changes nothing, and one on another row leaves the mask.
        click(&mut app, "Layer 2");
        assert_eq!(on_mask(&app), (2, true));
        click(&mut app, "Background");
        assert_eq!(on_mask(&app), (1, false));
        press(&mut app, 0.0);
        assert_eq!((on_mask(&app), last(&app).0), ((2, true), edits), "from another layer, and no edit");
    }

    /// The only test here with engines: what is painted reaches the panel.
    #[test]
    fn thumbnails_show_what_is_painted() {
        let d = tempfile::tempdir().unwrap();
        let mut app = with_engines(d.path());
        // Waits for the engines, unlike a command of the window.
        let run = |app: &mut App, id: &str, args: &[(&str, Value)]| {
            let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, v.clone()));
            app.shell.run(&inv).unwrap_or_else(|e| panic!("{id}: {e}"));
        };
        let words = |s: &str| Value::Text(s.into());
        run(&mut app, "layout.select_tab", &[("panel", words("layers"))]);
        run(&mut app, "tyrian.new", &[("width", Value::Int(400)), ("height", Value::Int(200))]);
        run(&mut app, "tyrian.add_layer", &[]);
        run(&mut app, "tyrian.add_mask", &[("layer", Value::Int(2))]);
        app.sync_layout();

        // What the panel draws for a layer or its mask, at a point of the canvas.
        let at = |app: &App, layer: u64, mask: Option<u32>, x: usize, y: usize| {
            drop(window(app));
            let all = app.panels.pictures.0.borrow();
            let doc = app.shell.active_doc().unwrap().id();
            let Handle::Rgba { width: 64, height: 32, pixels, .. } = &all[&(doc, Target { layer, mask })].1 else {
                panic!("another shape")
            };
            let px = &pixels.as_chunks::<4>().0[(y * 32 / 200) * 64 + x * 64 / 400];
            [px[0], px[1], px[2], px[3]]
        };
        let c = &app.look.t.color;
        let [light, dark] = [c.canvas_checker_light, c.canvas_checker_dark].map(|c| color(c).into_rgba8());
        assert_eq!([10, 60].map(|x| at(&app, 2, None, x, 10)), [light, dark], "an empty layer is a checkerboard");
        assert_eq!(at(&app, 2, Some(0), 200, 100), [255; 4], "its mask hides nothing");

        let line = "100,100,1 300,100,1";
        run(
            &mut app,
            "brush.stroke",
            &[("layer", words("2")), ("brush", words("size=60 hardness=1 color=1,0,0")), ("points", words(line))],
        );
        let red = [255, 0, 0, 255];
        assert_eq!((at(&app, 2, None, 200, 100), at(&app, 2, None, 10, 10), at(&app, 1, None, 10, 10)), (red, light, light));
        let handle = |app: &App| {
            drop(window(app));
            app.panels.pictures.0.borrow().iter().map(|(k, (_, h))| (k.1, h.id())).collect::<BTreeMap<_, _>>()
        };
        let before = handle(&app);
        assert_eq!(before, handle(&app), "another view uploads nothing");
        let hide =
            [("layer", words("2")), ("mask", Value::Int(0)), ("brush", words("size=60 hardness=1 color=0,0,0")), ("points", words(line))];
        run(&mut app, "brush.stroke", &hide);
        assert_eq!((at(&app, 2, Some(0), 200, 100), at(&app, 2, None, 200, 100)), ([0, 0, 0, 255], red));
        let changed: Vec<_> = handle(&app).into_iter().filter(|(k, id)| before[k] != *id).map(|(k, _)| k).collect();
        assert_eq!(changed, [Target { layer: 2, mask: Some(0) }], "only the mask's");

        run(&mut app, "history.undo", &[]);
        run(&mut app, "history.undo", &[]);
        assert_eq!((at(&app, 2, None, 10, 10), at(&app, 2, Some(0), 200, 100)), (light, [255; 4]));
        assert_ne!(at(&app, 2, None, 200, 100), red);
        run(&mut app, "tyrian.remove_layer", &[("layer", Value::Int(2))]);
        assert_eq!(handle(&app).len(), 1, "those that are gone are dropped");
    }

    /// Ctrl (or Cmd) and Shift with a click select several rows. What is done to one of them is done to all, as
    /// one step, and the engines show it.
    #[test]
    fn several_rows_are_picked_and_changed_together() {
        use iced::keyboard::Modifiers;
        let d = tempfile::tempdir().unwrap();
        let mut app = with_engines(d.path());
        let line = |layer: &str, color: &str, y: u32| {
            let inv = Invocation::new("brush.stroke").arg("layer", text(layer)).arg("points", text(&format!("20,{y},1 180,{y},1")));
            inv.arg("brush", text(&format!("size=30 hardness=1 color={color}")))
        };
        for inv in [
            Invocation::new("tyrian.new").arg("width", Value::Int(200)).arg("height", Value::Int(200)),
            Invocation::new("layout.select_tab").arg("panel", text("layers")),
            line("1", "1,1,1", 100),
            Invocation::new("tyrian.add_layer"),
            line("2", "1,0,0", 40),
            Invocation::new("tyrian.add_layer"),
            line("3", "0,1,0", 100),
            Invocation::new("tyrian.add_layer"),
            line("4", "0,0,1", 160),
        ] {
            app.shell.run(&inv).unwrap_or_else(|e| panic!("{inv:?}: {e}"));
        }
        app.sync_layout();

        // What the pointer does, with the commands it runs to their end.
        fn send(app: &mut App, events: &[(Point, Option<Mouse>)]) {
            let mut ui = window(app);
            for (at, event) in events {
                ui.point_at(*at);
                ui.simulate([iced::Event::Mouse(Mouse::CursorMoved { position: *at })]);
                ui.simulate(event.map(iced::Event::Mouse));
            }
            for m in ui.into_messages().collect::<Vec<_>>() {
                let task = app.update(m);
                finish(app, task);
            }
        }
        fn let_go(app: &mut App) {
            let task = app.update(Message::LeftButton(false));
            finish(app, task);
            assert!(!app.status_error, "{}", app.status);
        }
        fn button(app: &mut App, label: &str) {
            let at = bounds(app, label).center();
            send(app, &[(at, Some(Mouse::ButtonPressed(Button::Left))), (at, Some(Mouse::ButtonReleased(Button::Left)))]);
        }
        let press = |app: &mut App, at: Point| send(app, &[(at, Some(Mouse::ButtonPressed(Button::Left)))]);
        let pick = |app: &mut App, name: &str, held: Modifiers| {
            let _ = app.update(Message::Modifiers(held));
            let at = bounds(app, name).center();
            press(app, at);
            let_go(app);
            let _ = app.update(Message::Modifiers(Modifiers::empty()));
        };
        let undo = |app: &mut App| drop(app.shell.run(&Invocation::new("history.undo")).unwrap());
        let picked = |app: &App| list(app).rows.iter().filter(|r| r.selected).map(|r| r.id).collect::<Vec<_>>();
        // The colour in the middle of each stroke.
        let seen = |app: &App| {
            let image = &app.shell.active_doc().unwrap().image().expect("pixels").pyramid;
            [40, 100, 160].map(|y| image.pixel(0, 100, y))
        };
        let (red, green, blue, white, none) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4], [0; 4]);
        let edits = last(&app).0;
        assert_eq!((tree(&app).len(), seen(&app)), (4, [red, green, blue]));

        pick(&mut app, "Layer 2", Modifiers::empty());
        pick(&mut app, "Layer 4", Modifiers::SHIFT);
        assert_eq!(picked(&app), [4, 3, 2]);
        pick(&mut app, "Layer 3", Modifiers::COMMAND);
        assert_eq!((picked(&app), shows(&app, "2 layers selected")), (vec![4, 2], true));
        // A click on one of several leaves only that one.
        pick(&mut app, "Layer 4", Modifiers::empty());
        assert_eq!(picked(&app), [4]);
        pick(&mut app, "Layer 3", Modifiers::COMMAND);
        assert_eq!((picked(&app), last(&app).0), (vec![4, 3], edits), "selecting is no edit");

        let one_step = |app: &App, id: &str| {
            assert!(!app.status_error, "{id}: {}", app.status);
            assert_eq!((last(app).0, last(app).1.id.as_str()), (edits + 1, id));
        };
        button(&mut app, "Delete");
        one_step(&app, "tyrian.remove_layers");
        assert_eq!(seen(&app), [red, white, none]);
        undo(&mut app);
        assert_eq!((picked(&app), seen(&app)), (vec![4, 3], [red, green, blue]));

        // The topmost row's dot.
        button(&mut app, "●");
        one_step(&app, "tyrian.set_layers_visible");
        assert_eq!(seen(&app), [red, white, none]);
        undo(&mut app);

        button(&mut app, "Group");
        one_step(&app, "tyrian.group_layers");
        assert_eq!((tree(&app), seen(&app)), (vec![(5, 0), (4, 1), (3, 1), (2, 0), (1, 0)], [red, green, blue]));
        undo(&mut app);

        // Dragged by one of them to under the lowest row, so the white stroke is over the green one.
        let (from, row) = (bounds(&app, "Layer 3").center(), bounds(&app, "Background"));
        press(&mut app, from);
        let to = Point::new(row.center_x(), row.center_y() + 12.0);
        send(&mut app, &[(Point::new(to.x + 1.0, to.y), None), (to, None)]);
        let_go(&mut app);
        one_step(&app, "tyrian.move_layers");
        assert_eq!((tree(&app), seen(&app)), (vec![(2, 0), (1, 0), (4, 0), (3, 0)], [red, white, blue]));
        undo(&mut app);

        button(&mut app, "Merge");
        one_step(&app, "tyrian.merge_layers");
        assert_eq!((tree(&app), seen(&app)), (vec![(3, 0), (2, 0), (1, 0)], [red, green, blue]));
        // On with the one that is left: copied, locked, and all made one.
        button(&mut app, "Duplicate");
        assert_eq!((tree(&app).len(), picked(&app)), (4, vec![5]));
        button(&mut app, "Lock");
        assert!(shows(&app, "Locked"));
        button(&mut app, "Delete");
        assert!(app.status_error && app.status.contains("is locked"), "{}", app.status);
        assert_eq!(tree(&app).len(), 4);
        button(&mut app, "Lock");
        button(&mut app, "Lock alpha");
        assert!(shows(&app, "Alpha"));
        button(&mut app, "Flatten");
        assert_eq!((tree(&app).len(), seen(&app)), (1, [red, green, blue]));
    }

    #[test]
    fn an_opacity_drag_is_one_edit() {
        let mut app = app();
        let edits = last(&app).0;
        let label = bounds(&app, "100%");
        let at = |x: f32| Point::new(label.x - x, label.center_y());
        let (down, up) = (Mouse::ButtonPressed(Button::Left), Mouse::ButtonReleased(Button::Left));
        pointer(&mut app, &[(at(20.0), Some(down)), (at(30.0), None), (at(40.0), None)]);
        let shown = app.panels.sliding.clone().expect("the slider moved").1;
        assert!((1..99).contains(&shown) && shows(&app, &format!("{shown}%")));
        assert_eq!((last(&app).0, opacity(&app)), (edits, 100), "no edit until it is let go");
        // iced's slider starts again with each view here, so this is the whole drag.
        pointer(&mut app, &[(at(20.0), Some(down)), (at(30.0), None), (at(40.0), Some(up)), (at(400.0), None)]);
        assert_eq!((last(&app).0, opacity(&app)), (edits + 1, shown));
        assert_eq!(last(&app).1.id, "tyrian.set_layer_opacity");

        let slide = |app: &mut App, p| {
            let fill = Fill::new(on_layer("tyrian.set_layer_opacity", 4), "opacity");
            drop(app.update(Message::Panels(Msg::Slide(fill, p))))
        };
        // Keys and the wheel move it without letting go: one edit too, when the pointer leaves.
        for p in [shown + 1, shown + 2] {
            slide(&mut app, p);
        }
        pointer(&mut app, &[(at(40.0), None), (at(400.0), None)]);
        assert_eq!((last(&app).0, opacity(&app)), (edits + 2, shown + 2));
        // Another command first: the slider goes back.
        slide(&mut app, 7);
        run(&mut app, "history.undo", &[]);
        let _ = app.update(Message::Panels(Msg::SlideDone));
        assert_eq!((last(&app).0, opacity(&app)), (edits + 1, shown));
    }

    #[test]
    fn the_blend_mode_is_picked_from_a_list() {
        let mut app = app();
        // The list's own text cannot be found, so this goes by place: the field is under the first
        // button, and the open list under the field. The window is tall, or the list would open upwards.
        let pick = |app: &mut App, nth: f32| {
            let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(1600.0, 4800.0), app.view());
            let mut place = |label: &str| ui.find(label).unwrap().bounds();
            let field = Point::new(place("Add layer").center_x(), place("100%").center_y());
            let line = app.look.t.type_.ui.size * 1.3 + 2.0 * app.look.t.space.s2;
            for at in [field, Point::new(field.x, field.y + line * (nth + 1.0))] {
                ui.point_at(at);
                ui.simulate([Mouse::CursorMoved { position: at }, Mouse::ButtonPressed(Button::Left)].map(iced::Event::Mouse));
            }
            for m in ui.into_messages().collect::<Vec<_>>() {
                let _ = app.update(m);
            }
        };
        pick(&mut app, 1.0);
        assert_eq!((last(&app).1.id.as_str(), blend(&app).1), ("tyrian.set_layer_blend", text("multiply")));
        let edits = last(&app).0;
        let _ = app.update(Message::Panels(Msg::Pick(blend(&app).0, text("multiply"))));
        assert_eq!(last(&app).0, edits, "the same mode is no edit");
        // A group has one more, at the top.
        click(&mut app, "Group 3");
        pick(&mut app, 1.0);
        assert_eq!((selected(&app), blend(&app).1), (3, text("normal")));
    }

    #[test]
    fn a_double_click_renames() {
        let mut app = app();
        let edits = last(&app).0;
        let begin = |app: &mut App| {
            let at = bounds(app, "Layer 2").center();
            let down = Some(Mouse::ButtonPressed(Button::Left));
            pointer(app, &[(at, down), (at, Some(Mouse::ButtonReleased(Button::Left))), (at, down)]);
            assert!(app.panels.renaming.is_some() && app.panels.dragging.is_none());
        };
        begin(&mut app);
        let mut ui = window(&app);
        ui.click(iced::widget::Id::new(NAME_FIELD)).unwrap();
        ui.typewrite("!");
        let typed: Vec<_> = ui.into_messages().collect();
        for m in typed {
            let _ = app.update(m);
        }
        assert!(app.panels.renaming.as_ref().unwrap().draft.contains('!'));
        let _ = app.update(Message::Panels(Msg::Name(" Ink ".into())));
        let mut ui = window(&app);
        ui.click(iced::widget::Id::new(NAME_FIELD)).unwrap();
        ui.tap_key(iced::keyboard::key::Named::Enter);
        for m in ui.into_messages().collect::<Vec<_>>() {
            let _ = app.update(m);
        }
        assert_eq!((last(&app).0, entry(&app, 2).name.as_str()), (edits + 1, "Ink"));
        run(&mut app, "history.undo", &[]);

        // Escape gives up, and a click on another row finishes.
        begin(&mut app);
        let _ = app.update(Message::Panels(Msg::Name("No".into())));
        let _ = app.update(Message::NavKey("escape"));
        assert!(app.panels.renaming.is_none() && shows(&app, "Layer 2"));
        begin(&mut app);
        let _ = app.update(Message::Panels(Msg::Name("Yes".into())));
        click(&mut app, "Background");
        assert_eq!((entry(&app, 2).name.as_str(), selected(&app)), ("Yes", 1));
    }

    #[test]
    fn a_dragged_row_moves_its_layer() {
        let mut app = app();
        let drag = |app: &mut App, from: &str, to: Point| {
            let from = bounds(app, from).center();
            pointer(app, &[(from, Some(Mouse::ButtonPressed(Button::Left)))]);
            // The first move enters the row, the next is over it.
            pointer(app, &[(Point::new(to.x + 1.0, to.y), None), (to, None)]);
            let _ = app.view();
            let _ = app.update(Message::LeftButton(false));
            assert_eq!((app.panels.dragging, app.panels.over), (None, None));
        };
        let upper = |b: Rectangle| Point::new(b.center_x(), b.center_y() - 12.0);
        let lower = |b: Rectangle| Point::new(b.center_x(), b.center_y() + 12.0);
        let edits = last(&app).0;

        let to = upper(bounds(&app, "Group 3"));
        drag(&mut app, "Background", to);
        assert_eq!((tree(&app), selected(&app)), (vec![(1, 0), (3, 0), (4, 1), (2, 0)], 1));
        let to = lower(bounds(&app, "Group 3"));
        drag(&mut app, "Layer 2", to);
        assert_eq!(tree(&app), [(1, 0), (3, 0), (2, 1), (4, 1)]);
        // Under the last row.
        let row = bounds(&app, "Layer 4");
        drag(&mut app, "Layer 2", Point::new(row.center_x(), row.center_y() + 40.0));
        assert_eq!(tree(&app), [(1, 0), (3, 0), (4, 1), (2, 0)]);
        assert_eq!((last(&app).0, last(&app).1.id.as_str()), (edits + 3, "tyrian.move_layer"));

        // Out of the list, and Escape: nothing.
        drag(&mut app, "Layer 2", Point::new(5.0, 5.0));
        let from = bounds(&app, "Layer 2").center();
        pointer(&mut app, &[(from, Some(Mouse::ButtonPressed(Button::Left)))]);
        let _ = app.update(Message::Panels(Msg::Over(Over::Above(1))));
        let _ = app.update(Message::NavKey("escape"));
        let _ = app.update(Message::LeftButton(false));
        assert_eq!(last(&app).0, edits + 3);
    }

    #[test]
    fn a_drop_names_the_place_or_does_nothing() {
        let app = app();
        let layers = list(&app);
        // Top to bottom: group 3 with 4 in it, 2, 1.
        for (layer, over, want) in [
            (1, Over::Above(2), Some((2, None))),
            (1, Over::Above(4), Some((4, None))),
            (1, Over::Below(4), Some((0, Some(3)))),
            (1, Over::Into(3), Some((4, None))),
            (4, Over::Above(2), Some((2, None))),
            (4, Over::Below(2), Some((1, None))),
            (4, Over::End(1), Some((0, Some(0)))),
            (3, Over::Below(1), Some((0, Some(0)))),
            // Where it is already.
            (2, Over::Above(2), None),
            (2, Over::Below(2), None),
            (2, Over::Above(1), None),
            (1, Over::Below(2), None),
            (1, Over::End(1), None),
            (4, Over::Into(3), None),
            // Into itself.
            (3, Over::Into(3), None),
            (3, Over::Above(4), None),
            // Gone since.
            (9, Over::End(1), None),
            (1, Over::End(9), None),
            // Nothing can be in a layer.
            (1, Over::Into(4), None),
            (1, Over::Above(9), None),
        ] {
            let want = want.map(|(above, group)| {
                let inv = on_layer("tyrian.move_layer", layer as i64).arg("above", Value::Int(above));
                group.map_or(inv.clone(), |g| inv.arg("group", Value::Int(g)))
            });
            assert_eq!(place(layers, layer, over), want, "{layer} {over:?}");
        }
    }

    /// An app whose panels hold what Tyrian's and the stub's do not: two of a kind, controls that newer apps
    /// have, and rows that can do nothing.
    struct Other;

    impl abyss_hadal_app::App for Other {
        type Doc = [f64; 2];

        fn id(&self) -> &'static str {
            "other"
        }
        fn commands(&self, r: &mut Commands<[f64; 2]>) {
            for (i, id) in ["other.first", "other.second"].into_iter().enumerate() {
                let to = ParamSpec::required("to", ParamKind::Float { min: None, max: None }, "To");
                r.register(CommandSpec::new(id, "Set", Kind::Edit).needs_document().param(to), move |d, a| {
                    d[i] = a.float("to");
                    Ok(())
                });
            }
        }
        fn file_types(&self) -> &'static [&'static str] {
            &["other"]
        }
        fn new_doc(&self, _: &std::path::Path) -> [f64; 2] {
            [0.2, 0.6]
        }
        fn show(&self, doc: &[f64; 2]) -> Shown {
            // As it would come from another program.
            let sent = format!(
                r#"{{"panels": [
                    {{"id": "properties", "controls": [
                        {{"name": "First", "shows": {{"kind": "slider", "value": {}, "on": true, "fill": {{"run": {{"id": "other.first"}}, "arg": "to"}}}}}},
                        {{"name": "Tone curve", "shows": {{"kind": "curve", "points": [0, 1]}}}},
                        {{"name": "Both", "shows": {{"kind": "row", "controls": [
                            {{"name": "Colour wheels", "shows": {{"kind": "wheels"}}}},
                            {{"name": "Second", "shows": {{"kind": "slider", "value": {}, "on": true, "fill": {{"run": {{"id": "other.second"}}, "arg": "to"}}}}}}
                        ]}}}}
                    ]}},
                    {{"id": "layers", "controls": [{{"name": "Rows", "shows": {{"kind": "list", "rows": [{{"id": 1, "name": "Up"}}, {{"id": 2, "name": "Down"}}]}}}}]}}
                ]}}"#,
                doc[0], doc[1]
            );
            serde_json::from_str(&sent).unwrap()
        }
    }

    fn other() -> App {
        let mut app = app_with(Config::default());
        app.shell = Shell::new(Config::default(), vec![link(Other)]).0;
        open(&mut app, "in.other");
        run(&mut app, "layout.select_tab", &[("panel", text("layers"))]);
        app
    }

    #[test]
    fn a_panel_with_unknown_controls_opens_and_says_what_is_missing() {
        let mut app = other();
        for name in ["Tone curve", "Colour wheels"] {
            assert!(shows(&app, &format!("This version of Hadal cannot show \u{201C}{name}\u{201D}.")), "{name}");
        }
        // The controls around them work, each on its own.
        assert!(shows(&app, "20%") && shows(&app, "60%"));
        let label = bounds(&app, "60%");
        let at = |x: f32| Point::new(label.x - x, label.center_y());
        pointer(&mut app, &[(at(20.0), Some(Mouse::ButtonPressed(Button::Left))), (at(30.0), None)]);
        assert!(shows(&app, "20%") && !shows(&app, "60%"), "only the one that moves");
        let shown = app.panels.sliding.clone().unwrap().1;
        let _ = app.update(Message::Panels(Msg::SlideDone));
        assert_eq!(last(&app), (1, Invocation::new("other.second").arg("to", Value::Float(f64::from(shown) / 100.0))));
    }

    #[test]
    fn rows_without_commands_do_nothing() {
        let mut app = other();
        click(&mut app, "Down");
        assert_eq!((app.status_error, app.shell.history().0.len()), (false, 0));
        let _ = app.update(Message::Panels(Msg::Over(Over::Above(1))));
        let _ = app.view();
        let _ = app.update(Message::LeftButton(false));
        let _ = app.update(Message::Panels(Msg::Rename(1)));
        assert!(app.panels.renaming.is_none() && !app.status_error && app.shell.history().0.is_empty());
    }

    /// #23: a drag on the picker previews in the hex field and lands as one undo step, and the
    /// picker follows undo.
    #[test]
    fn a_drag_on_the_tint_picker_is_one_command() {
        use colour_widgets::{Input, Point};
        let mut app = app_with(Config::default());
        let dir = open_stub(&mut app);
        let fill = Fill::new(Invocation::new("stub.set_tint"), "color");
        let now = |app: &App| {
            let c = app.panels.colours.iter().find(|c| c.fill == fill).unwrap();
            (c.draft.clone(), c.picker.rgb8())
        };
        assert_eq!(now(&app), ("#FF8800".into(), [255, 136, 0]), "where it starts");
        let pick = |app: &mut App, i| drop(app.update(Message::Panels(Msg::Colour(fill.clone(), i))));
        let _ = app.update(Message::Run(Invocation::new("stub.set_tint").arg("color", Value::Text("#0000FF".into()))));
        assert_eq!(now(&app), ("#0000FF".into(), [0, 0, 255]));

        // The square's top left corner is white, its bottom black.
        pick(&mut app, Input::Press(Point::new(40.0, 40.0)));
        pick(&mut app, Input::Move(Point::new(0.0, 0.0)));
        assert_eq!(now(&app).0, "#FFFFFF");
        assert_eq!(history(&app).0.len(), 1, "a drag records nothing until it ends");
        pick(&mut app, Input::Release);
        assert_eq!(history(&app).0, ["stub.set_tint", "stub.set_tint"]);
        assert_eq!(app.shell.active_doc().unwrap().shown().summary, "invert=false tint=#FFFFFF");

        // The same colour again is no edit; a cancelled drag is none either.
        pick(&mut app, Input::Press(Point::new(0.0, 0.0)));
        pick(&mut app, Input::Release);
        pick(&mut app, Input::Press(Point::new(0.0, 100.0)));
        pick(&mut app, Input::Cancel);
        assert_eq!((history(&app).0.len(), now(&app).0.as_str()), (2, "#FFFFFF"));

        let _ = app.update(Message::Run(Invocation::new("history.undo")));
        assert_eq!(now(&app), ("#0000FF".into(), [0, 0, 255]));
        let _ = app.update(Message::Panels(Msg::Hex(fill.clone(), "#00FF00".into())));
        assert_eq!(now(&app).1, [0, 255, 0], "typing moves the picker");
        let _ = std::fs::remove_dir_all(dir);
    }
}
