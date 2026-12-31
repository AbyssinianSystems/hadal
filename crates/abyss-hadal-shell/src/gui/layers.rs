// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Layers panel: a Tyrian document's layers and groups from the top down with their masks, and the
//! blend mode, opacity and mask of the selected one. Every change is a `tyrian.*` command. Only what is not finished yet
//! lives here: a drag, a slider on its way, a name being typed.
//!
//! The panel names Tyrian's types, as the Properties panel names the stub's: apps cannot describe a
//! panel of their own yet (ADR-003).

use super::style::{Look, color};
use super::{App, Message};
use abyss_hadal_core::{DocId, Document, Invocation, Thumbnail, Value};
use abyss_hadal_port_raster::{Content, LayerId, Plane};
use abyss_hadal_tyrian::{Entry, Layers, Row, blend_label, blend_modes};
use brush_model::commands::Target;
use design_components as dc;
use design_tokens::Rgba;
use iced::widget::image::Handle;
use iced::widget::{Space, button, column, container, mouse_area, pick_list, row, scrollable, slider, stack, text_input};
use iced::{Alignment, Background, Border, ContentFit, Element, Length, Task, mouse};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

const NAME_FIELD: &str = "layer-name";

#[derive(Debug, Default)]
pub struct Panel {
    /// The layer whose row is under the pointer.
    hover: Option<u64>,
    /// The layer whose row the button went down on, until it goes up.
    dragging: Option<u64>,
    over: Option<Over>,
    /// The opacity the slider shows, in percent, until its command runs. Any other command drops it.
    pub opacity: Option<u8>,
    renaming: Option<Renaming>,
    pictures: Pictures,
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
    layer: u64,
    draft: String,
}

/// Where the pointer is during a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Over {
    /// The upper part of a layer's row: the dragged one goes right above it.
    Above(u64),
    /// The lower part: right below it.
    Below(u64),
    /// Most of a group's row: into the group, on top.
    Into(u64),
    /// The empty part of the list: to the bottom of the document.
    End,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Enter(u64),
    Leave(u64),
    /// The left button went down on a row.
    Press(u64),
    /// A click on what the brush should paint on: a layer, or its mask.
    PaintOn {
        layer: u64,
        mask: bool,
    },
    Over(Over),
    /// The pointer left the list.
    Out,
    Opacity(u8),
    /// The slider was let go, or the pointer left it after a key or the wheel moved it.
    OpacityDone,
    Blend(Blend),
    Rename(u64),
    Name(String),
    NameDone,
}

/// A blend mode in the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blend(&'static str);

impl std::fmt::Display for Blend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&blend_label(self.0))
    }
}

impl Panel {
    /// Gives up a drag or a rename; whether there was one.
    pub fn escape(&mut self) -> bool {
        self.over = None;
        self.dragging.take().is_some() | self.renaming.take().is_some()
    }
}

fn active(app: &App) -> Option<&Layers> {
    app.shell.active_doc()?.state_as()
}

fn int(id: u64) -> Value {
    Value::Int(i64::try_from(id).expect("ids count up from 1"))
}

fn on_layer(id: &str, layer: u64) -> Invocation {
    Invocation::new(id).arg("layer", int(layer))
}

fn percent(e: &Entry) -> u8 {
    (e.layer.opacity * 100.0).round() as u8
}

/// The command a new layer or group comes from: into the selected group, else above the selected layer.
fn add(id: &str, selected: Option<&Entry>) -> Invocation {
    let inv = Invocation::new(id);
    match selected {
        Some(e) if e.is_group() => inv.arg("group", int(e.layer.id.0)),
        Some(e) => inv.arg("above", int(e.layer.id.0)),
        None => inv,
    }
}

/// The command that puts `layer` where `over` says. `None` if it is there already, or would go into
/// itself.
fn place(layers: &Layers, layer: u64, over: Over) -> Option<Invocation> {
    // A place is the group, and the layer in it that is right below.
    let below = |parent: Option<LayerId>, of: Option<u64>| {
        let mut within = layers.entries().iter().rev().filter(|e| e.layer.parent == parent).map(|e| e.layer.id.0);
        match of {
            Some(id) => within.skip_while(|e| *e != id).nth(1),
            None => within.next(),
        }
    };
    let parent = |id: u64| layers.entry(id).map(|e| e.layer.parent);
    let (group, mut under) = match over {
        Over::Above(id) => (parent(id)?, Some(id)),
        Over::Below(id) => (parent(id)?, below(parent(id)?, Some(id))),
        Over::Into(id) => (Some(LayerId(id)), below(Some(LayerId(id)), None)),
        Over::End => (None, None),
    };
    let from = parent(layer)?;
    if under == Some(layer) {
        under = below(from, Some(layer));
    }
    if (group, under) == (from, below(from, Some(layer))) {
        return None;
    }
    let mut outer = group;
    while let Some(id) = outer {
        if id.0 == layer {
            return None;
        }
        outer = parent(id.0)?;
    }
    let inv = on_layer("tyrian.move_layer", layer);
    Some(match under {
        Some(id) => inv.arg("above", int(id)),
        None => inv.arg("above", Value::Int(0)).arg("group", int(group.map_or(0, |g| g.0))),
    })
}

/// The left button went up, wherever the pointer is.
pub fn release(app: &mut App) -> Task<Message> {
    let (from, over) = (app.layers.dragging.take(), app.layers.over.take());
    let inv = from.zip(over).and_then(|(layer, over)| place(active(app)?, layer, over));
    inv.map_or_else(Task::none, |inv| app.run(inv))
}

/// Runs the rename being typed, if it changes anything.
fn finish_rename(app: &mut App) -> Task<Message> {
    let Some(r) = app.layers.renaming.take() else { return Task::none() };
    let name = r.draft.trim();
    let same_doc = app.shell.docs().active_id() == Some(r.doc);
    let old = active(app).filter(|_| same_doc).and_then(|l| l.entry(r.layer));
    if name.is_empty() || old.is_none_or(|e| e.name == name) {
        return Task::none();
    }
    app.run(on_layer("tyrian.rename_layer", r.layer).arg("name", Value::Text(name.into())))
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    let selected = active(app).and_then(Layers::selected).map(|e| (e.layer.id.0, percent(e), e.blend_name()));
    match m {
        Msg::Enter(id) => app.layers.hover = Some(id),
        // Leaving one row and entering the next can arrive in either order.
        Msg::Leave(id) => drop(app.layers.hover.take_if(|h| *h == id)),
        Msg::Press(id) => {
            if app.layers.renaming.as_ref().is_some_and(|r| r.layer == id) {
                return Task::none();
            }
            let renamed = finish_rename(app);
            (app.layers.dragging, app.layers.over) = (Some(id), None);
            if selected.is_some_and(|(s, ..)| s == id) {
                return renamed;
            }
            return renamed.chain(app.run(on_layer("tyrian.select_layer", id)));
        }
        Msg::PaintOn { layer, mask } => {
            let renamed = finish_rename(app);
            return renamed.chain(app.run(on_layer("tyrian.select_layer", layer).arg("mask", Value::Bool(mask))));
        }
        Msg::Over(over) => app.layers.over = app.layers.dragging.map(|_| over),
        Msg::Out => app.layers.over = None,
        Msg::Opacity(p) => app.layers.opacity = Some(p),
        Msg::OpacityDone => {
            if let (Some(p), Some((id, now, _))) = (app.layers.opacity.take(), selected)
                && p != now
            {
                return app.run(on_layer("tyrian.set_layer_opacity", id).arg("opacity", Value::Float(f64::from(p) / 100.0)));
            }
        }
        Msg::Blend(Blend(mode)) => {
            if let Some((id, _, now)) = selected
                && mode != now
            {
                return app.run(on_layer("tyrian.set_layer_blend", id).arg("mode", Value::Text(mode.into())));
            }
        }
        Msg::Rename(id) => {
            app.layers.dragging = None;
            let Some(doc) = app.shell.docs().active_id() else { return Task::none() };
            let Some(e) = active(app).and_then(|l| l.entry(id)) else { return Task::none() };
            app.layers.renaming = Some(Renaming { doc, layer: id, draft: e.name.clone() });
            return iced::widget::operation::focus(NAME_FIELD).chain(iced::widget::operation::select_all(NAME_FIELD));
        }
        Msg::Name(s) => {
            if let Some(r) = &mut app.layers.renaming {
                r.draft = s;
            }
        }
        Msg::NameDone => return finish_rename(app),
    }
    Task::none()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let ty = &l.t.type_;
    let Some(doc) = app.shell.active_doc() else { return app.note("No document.") };
    let Some(layers) = doc.state_as::<Layers>() else { return app.note("This document has no layers.") };
    app.layers.pictures.keep(doc);
    let selected = layers.selected();

    let action = |label: &'static str, id: &'static str, inv: Option<Invocation>| {
        app.tip(button(app.label(label, &ty.ui)).padding([s.s2, s.s3]).style(l.secondary()).on_press_maybe(inv.map(Message::Run)), id)
    };
    let actions = row![
        action("Add layer", "tyrian.add_layer", Some(add("tyrian.add_layer", selected))),
        action("Add group", "tyrian.add_group", Some(add("tyrian.add_group", selected))),
        action("Delete", "tyrian.remove_layer", selected.map(|e| on_layer("tyrian.remove_layer", e.layer.id.0))),
    ]
    .spacing(s.s2)
    // In a narrow panel the last button would shrink to nothing.
    .wrap()
    .vertical_spacing(s.s2);

    // Always the same buttons and a line of text, or the rows would jump when another layer is selected,
    // and a double click would miss.
    let masked = selected.filter(|e| e.has_mask());
    let on_mask = |id: &'static str| masked.map(|e| on_layer(id, e.layer.id.0));
    let toggle = masked.map(|e| on_layer("tyrian.set_mask_enabled", e.layer.id.0).arg("enabled", Value::Bool(!e.is_masked())));
    let unmasked = selected.filter(|e| !e.has_mask());
    let mask = row![
        action("Add mask", "tyrian.add_mask", unmasked.map(|e| on_layer("tyrian.add_mask", e.layer.id.0))),
        action("Remove", "tyrian.remove_mask", on_mask("tyrian.remove_mask")),
        action("Invert", "tyrian.invert_mask", on_mask("tyrian.invert_mask")),
        action("On/off", "tyrian.set_mask_enabled", toggle),
    ]
    .spacing(s.s2)
    .wrap()
    .vertical_spacing(s.s2);
    let target = match selected {
        Some(_) if layers.is_on_mask() => "Painting on the mask",
        Some(_) => "Painting on the layer",
        None => "No layer selected",
    };
    let target = app.label(target, &ty.label).color(l.text_secondary).wrapping(iced::widget::text::Wrapping::None);

    // Shown without a selected layer too, or the rows would jump.
    let now = app.layers.opacity.or(selected.map(percent)).unwrap_or(100);
    let modes: Vec<Blend> = selected.into_iter().flat_map(|e| blend_modes(e.is_group())).map(Blend).collect();
    let blend = pick_list(modes, selected.map(|e| Blend(e.blend_name())), |b| Message::Layers(Msg::Blend(b)))
        .placeholder("No layer")
        .text_size(ty.ui.size)
        .padding([s.s2, s.s3])
        .width(Length::FillPortion(1))
        .style(l.pick_list())
        .menu_style(l.pick_menu());
    let opacity: Element<'_, Message> = match selected {
        Some(_) => mouse_area(
            slider(0..=100, now, |p| Message::Layers(Msg::Opacity(p))).on_release(Message::Layers(Msg::OpacityDone)).style(l.slider()),
        )
        .on_exit(Message::Layers(Msg::OpacityDone))
        .into(),
        None => Space::new().width(Length::Fill).into(),
    };
    let look = row![
        app.tip(blend, "tyrian.set_layer_blend"),
        row![
            app.tip(opacity, "tyrian.set_layer_opacity"),
            app.label(format!("{now}%"), &ty.mono).color(l.text_secondary).width(s.s7).align_x(Alignment::End),
        ]
        .spacing(s.s3)
        .align_y(Alignment::Center)
        .width(Length::FillPortion(1)),
    ]
    .spacing(s.s4)
    .align_y(Alignment::Center);

    let rows = layers.rows();
    let list: Element<'_, Message> = if rows.is_empty() {
        app.note("No layers.")
    } else {
        let at =
            app.layers.dragging.zip(app.layers.over).filter(|(layer, over)| place(layers, *layer, *over).is_some()).map(|(_, over)| over);
        let last = rows.len() - 1;
        let renaming = app.layers.renaming.as_ref().filter(|r| r.doc == doc.id());
        let rows = rows.iter().enumerate().map(|(i, r)| {
            // The end of the list is under its last row.
            let mark = at.map(|over| if over == Over::End && i == last { Over::Below(r.entry.layer.id.0) } else { over });
            let picked = selected.filter(|e| e.layer.id == r.entry.layer.id).map(|_| layers.is_on_mask());
            layer_row(app, *r, picked, mark, renaming.filter(|n| n.layer == r.entry.layer.id.0))
        });
        let mut rest = mouse_area(Space::new().width(Length::Fill).height(l.t.control.row_height));
        if app.layers.dragging.is_some() {
            rest = rest.on_move(|_| Message::Layers(Msg::Over(Over::End)));
        }
        mouse_area(scrollable(column(rows).push(rest))).on_exit(Message::Layers(Msg::Out)).into()
    };
    column![actions, look, mask, container(target).width(Length::Fill).clip(true), container(list).height(Length::Fill)]
        .spacing(s.s3)
        .padding(s.s5)
        .into()
}

/// `picked` is there for the selected layer: whether the brush paints on its mask.
fn layer_row<'a>(
    app: &'a App,
    r: Row<'_>,
    picked: Option<bool>,
    mark: Option<Over>,
    renaming: Option<&'a Renaming>,
) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let ty = &l.t.type_;
    let e = r.entry;
    let id = e.layer.id.0;
    let visible = e.layer.visible;
    let dragged = app.layers.dragging == Some(id) && app.layers.over.is_some();
    // The states exclude each other on the board, but a hidden layer can be selected or hovered: then
    // the row is the selected or hovered one, with a hidden one's name and thumbnail.
    let state = match picked.is_some() {
        true => dc::Row::Selected,
        false if app.layers.hover == Some(id) || dragged => dc::Row::Hover,
        false => dc::Row::Default,
    };
    let (g, faded) = (dc::row(&l.t, state), dc::row(&l.t, dc::Row::Hidden));
    let (name_colour, opacity) = if visible { (g.look.text, g.thumb_opacity) } else { (faded.look.text, faded.thumb_opacity) };

    let toggle = on_layer("tyrian.set_layer_visible", id).arg("visible", Value::Bool(!visible));
    let eye = button(app.label(if visible { "●" } else { "○" }, &ty.ui)).padding(s.s1).style(l.ghost()).on_press(Message::Run(toggle));
    let name: Element<'_, Message> = match renaming {
        Some(r) => text_input("Name", &r.draft)
            .id(NAME_FIELD)
            .on_input(|t| Message::Layers(Msg::Name(t)))
            .on_submit(Message::Layers(Msg::NameDone))
            .size(ty.ui.size)
            .padding(s.s1)
            .style(l.field(r.draft.trim().is_empty()))
            .into(),
        None => app.label(e.name.clone(), &ty.ui).color(color(name_colour)).wrapping(iced::widget::text::Wrapping::None).into(),
    };
    let mut meta = vec![];
    if e.layer.clip {
        meta.push("Clipped".to_string());
    }
    if !matches!(e.blend_name(), "normal" | "pass-through") {
        meta.push(Blend(e.blend_name()).to_string());
    }
    if percent(e) != 100 {
        meta.push(format!("{}%", percent(e)));
    }
    let body = row![
        Space::new().width(s.s5 * r.depth as f32),
        app.tip(eye, "tyrian.set_layer_visible"),
        thumbs(app, e, picked, g.thumb_border, opacity, faded.thumb_opacity),
        container(name).width(Length::Fill).clip(true),
        app.label(meta.join(" · "), &ty.label).color(color(g.meta)),
    ]
    .spacing(s.s3)
    .align_y(Alignment::Center);
    let body = container(body).width(Length::Fill).height(g.height).center_y(g.height).padding([0.0, s.s3]).style(l.boxed(g.look));

    let (line, thick) = l.drop_line();
    let bar = |at: Alignment| {
        container(container(Space::new()).width(Length::Fill).height(thick).style(l.fill(line)))
            .padding(iced::Padding::ZERO.left(s.s5 * r.depth as f32))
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
        .on_enter(Message::Layers(Msg::Enter(id)))
        .on_exit(Message::Layers(Msg::Leave(id)))
        .on_press(Message::Layers(Msg::Press(id)))
        .on_double_click(Message::Layers(Msg::Rename(id)));
    if app.layers.dragging.is_some() {
        let (group, height) = (e.is_group(), g.height);
        area = area.interaction(mouse::Interaction::Grabbing).on_move(move |p| {
            Message::Layers(Msg::Over(match group {
                true if p.y > height / 4.0 => Over::Into(id),
                false if p.y > height / 2.0 => Over::Below(id),
                _ => Over::Above(id),
            }))
        });
    }
    area.into()
}

/// The layer's thumbnail and, if it has one, its mask's: white where it shows, black where it hides. What the
/// brush paints on has a frame, and a click picks it. A mask that is off is crossed out.
fn thumbs<'a>(app: &App, e: &Entry, picked: Option<bool>, line: Rgba, opacity: f32, off: f32) -> Element<'a, Message> {
    let l = &app.look;
    let own = thumb(app, e, line, opacity);
    if !e.has_mask() {
        return own;
    }
    let shade = if e.is_masked() { opacity } else { opacity.min(off) };
    let frame = |inner: Element<'a, Message>, mask: bool| {
        let line = if picked == Some(mask) { l.accent } else { iced::Color::TRANSPARENT };
        let radius = l.t.radius.sm;
        let framed = container(inner)
            .padding(l.t.space.s1 / 2.0)
            .style(move |_| container::Style { border: Border { color: line, width: 1.0, radius: radius.into() }, ..Default::default() });
        mouse_area(framed).on_press(Message::Layers(Msg::PaintOn { layer: e.layer.id.0, mask }))
    };
    let cross: Element<'a, Message> = match e.is_masked() {
        true => Space::new().into(),
        false => app.label("×", &l.t.type_.ui).color(l.accent).into(),
    };
    let plane = e.layer.planes().find_map(|p| if let Plane::Mask(id) = p { Some(id) } else { None });
    // Until the engine has shown it: what it is without strokes.
    let plain = iced::Color::from([if e.is_mask_inverted() { 0.0 } else { 1.0 }; 3]);
    let mask = picture(app, Target { layer: e.layer.id.0, mask: plane }, line, shade).unwrap_or_else(|| swatch(app, plain, line, shade));
    let mask = stack![mask, container(cross).center(Length::Fill)];
    let mask = frame(mask.into(), true);
    row![frame(own, false), app.tip(mask, "tyrian.select_layer")].align_y(Alignment::Center).into()
}

/// A fill shows its colour and a group has a mark. Another layer shows its pixels, or the canvas surround
/// until the engine has handed over a picture of them.
fn thumb<'a>(app: &App, e: &Entry, line: Rgba, opacity: f32) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let fill = match e.layer.content {
        Content::Group { .. } => {
            let mark = app.label("▾", &l.t.type_.ui).color(l.text_secondary.scale_alpha(opacity));
            return container(mark).center_x(s.s7 - s.s1).center_y(s.s6 - s.s1).into();
        }
        Content::Fill([r, g, b, a]) => iced::Color { r, g, b, a },
        _ => {
            let own = Target { layer: e.layer.id.0, mask: None };
            return picture(app, own, line, opacity).unwrap_or_else(|| swatch(app, l.canvas_surround, line, opacity));
        }
    };
    swatch(app, fill, line, opacity)
}

/// What the engine last showed of a layer or a mask of the active document, whole, in the middle of a swatch.
fn picture<'a>(app: &App, of: Target, line: Rgba, opacity: f32) -> Option<Element<'a, Message>> {
    let l = &app.look;
    let doc = app.shell.active_doc()?;
    let ready = app.layers.pictures.get(doc.id(), of, doc.thumbnail(of)?, l);
    let shown = iced::widget::image(ready).width(Length::Fill).height(Length::Fill).content_fit(ContentFit::Contain).opacity(opacity);
    Some(swatch_with(app, shown.into(), l.canvas_surround, line, opacity))
}

fn swatch<'a>(app: &App, fill: iced::Color, line: Rgba, opacity: f32) -> Element<'a, Message> {
    swatch_with(app, Space::new().into(), fill, line, opacity)
}

fn swatch_with<'a>(app: &App, inside: Element<'a, Message>, fill: iced::Color, line: Rgba, opacity: f32) -> Element<'a, Message> {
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
    use super::super::tests::{app_with, click, shows};
    use super::*;
    use abyss_hadal_app::link;
    use abyss_hadal_core::{Config, Shell};
    use abyss_hadal_port_image_host::ImageHost;
    use abyss_hadal_tyrian::{EngineLaunch, Tyrian};
    use iced::mouse::{Button, Event as Mouse};
    use iced::{Point, Rectangle};
    use port_harness::conformance::AdapterBinary;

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

    fn tree(app: &App) -> Vec<(u64, usize)> {
        active(app).unwrap().rows().iter().map(|r| (r.entry.layer.id.0, r.depth)).collect()
    }
    fn selected(app: &App) -> u64 {
        active(app).unwrap().selected().unwrap().layer.id.0
    }
    fn entry(app: &App, id: u64) -> &Entry {
        active(app).unwrap().entry(id).unwrap()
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
            for label in ["Add layer", "Add group", "Delete", "Add mask", "Remove", "Invert", "On/off"] {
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
        for width in [700.0, 1024.0, 1600.0] {
            let mut top = [true, false].map(|masked| {
                click(&mut app, if masked { "Layer 2" } else { "Background" });
                let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(width, 1000.0), app.view());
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
        assert_eq!((entry(&app, 3).layer.visible, selected(&app)), (false, 4), "the selection stays");
        assert_eq!(last(&app).1.id, "tyrian.set_layer_visible");
        click(&mut app, "○");
        assert!(entry(&app, 3).layer.visible);
    }

    #[test]
    fn masks_are_made_and_changed_with_buttons() {
        let mut app = app();
        let mask = |app: &App| {
            let e = entry(app, 2);
            (e.has_mask(), e.is_masked(), e.is_mask_inverted())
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
        let on_mask = |app: &App| (selected(app), active(app).unwrap().is_on_mask());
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
            assert_eq!(app.layers.dragging, None);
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

    /// Where the adapter `name` is, with the manifest that hadal gives it.
    fn adapter(name: &'static str, bin: &'static str, variable: &'static str, (file, manifest): (&str, &[u8])) -> std::path::PathBuf {
        let built = AdapterBinary::new(name, bin, variable, env!("CARGO_MANIFEST_DIR")).path().unwrap();
        let path = built.parent().unwrap().join(file);
        if std::fs::read(&path).ok().as_deref() != Some(manifest) {
            std::fs::write(&path, manifest).unwrap();
        }
        path
    }

    /// The only test here with engines: what is painted reaches the panel.
    #[test]
    fn thumbnails_show_what_is_painted() {
        let raster = (crate::RASTER_MANIFEST_NAME, crate::RASTER_MANIFEST);
        let raster = adapter("abyss-hadal-adapter-raster", "hadal-adapter-raster", "HADAL_ADAPTER_RASTER_BIN", raster);
        let images = (crate::IMAGE_MANIFEST_NAME, crate::IMAGE_MANIFEST);
        let images = adapter("abyss-hadal-adapter-image", "hadal-adapter-image", "HADAL_ADAPTER_IMAGE_BIN", images);
        let tyrian = Tyrian::new(EngineLaunch::Manifest(raster), Arc::new(ImageHost::from_manifest(images)));
        let d = tempfile::tempdir().unwrap();
        let mut app = app_with(Config::default());
        app.shell = Shell::new(Config { documents_dir: Some(d.path().into()), ..Config::default() }, vec![link(tyrian)]).0;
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
            let all = app.layers.pictures.0.borrow();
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
            app.layers.pictures.0.borrow().iter().map(|(k, (_, h))| (k.1, h.id())).collect::<BTreeMap<_, _>>()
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

    #[test]
    fn an_opacity_drag_is_one_edit() {
        let mut app = app();
        let edits = last(&app).0;
        let label = bounds(&app, "100%");
        let at = |x: f32| Point::new(label.x - x, label.center_y());
        let (down, up) = (Mouse::ButtonPressed(Button::Left), Mouse::ButtonReleased(Button::Left));
        pointer(&mut app, &[(at(20.0), Some(down)), (at(30.0), None), (at(40.0), None)]);
        let shown = app.layers.opacity.expect("the slider moved");
        assert!((1..99).contains(&shown) && shows(&app, &format!("{shown}%")));
        assert_eq!((last(&app).0, entry(&app, 4).layer.opacity), (edits, 1.0), "no edit until it is let go");
        // iced's slider starts again with each view here, so this is the whole drag.
        pointer(&mut app, &[(at(20.0), Some(down)), (at(30.0), None), (at(40.0), Some(up)), (at(400.0), None)]);
        assert_eq!((last(&app).0, percent(entry(&app, 4))), (edits + 1, shown));
        assert_eq!(last(&app).1.id, "tyrian.set_layer_opacity");

        // Keys and the wheel move it without letting go: one edit too, when the pointer leaves.
        for p in [shown + 1, shown + 2] {
            let _ = app.update(Message::Layers(Msg::Opacity(p)));
        }
        pointer(&mut app, &[(at(40.0), None), (at(400.0), None)]);
        assert_eq!((last(&app).0, percent(entry(&app, 4))), (edits + 2, shown + 2));
        // Another command first: the slider goes back.
        let _ = app.update(Message::Layers(Msg::Opacity(7)));
        run(&mut app, "history.undo", &[]);
        let _ = app.update(Message::Layers(Msg::OpacityDone));
        assert_eq!((last(&app).0, percent(entry(&app, 4))), (edits + 1, shown));
    }

    #[test]
    fn the_blend_mode_is_picked_from_a_list() {
        let mut app = app();
        // The list's own text cannot be found, so this goes by place: the field is under the first
        // button, and the open list under the field. The window is tall, or the list would open upwards.
        let pick = |app: &mut App, nth: f32| {
            let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(1600.0, 2400.0), app.view());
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
        assert_eq!((last(&app).1.id.as_str(), entry(&app, 4).blend_name()), ("tyrian.set_layer_blend", "multiply"));
        let edits = last(&app).0;
        let _ = app.update(Message::Layers(Msg::Blend(Blend("multiply"))));
        assert_eq!(last(&app).0, edits, "the same mode is no edit");
        // A group has one more, at the top.
        click(&mut app, "Group 3");
        pick(&mut app, 1.0);
        assert_eq!(entry(&app, 3).blend_name(), "normal");
        assert_eq!(Blend("soft-light").to_string(), "Soft light");
    }

    #[test]
    fn a_double_click_renames() {
        let mut app = app();
        let edits = last(&app).0;
        let begin = |app: &mut App| {
            let at = bounds(app, "Layer 2").center();
            let down = Some(Mouse::ButtonPressed(Button::Left));
            pointer(app, &[(at, down), (at, Some(Mouse::ButtonReleased(Button::Left))), (at, down)]);
            assert!(app.layers.renaming.is_some() && app.layers.dragging.is_none());
        };
        begin(&mut app);
        let mut ui = window(&app);
        ui.click(iced::widget::Id::new(NAME_FIELD)).unwrap();
        ui.typewrite("!");
        let typed: Vec<_> = ui.into_messages().collect();
        for m in typed {
            let _ = app.update(m);
        }
        assert!(app.layers.renaming.as_ref().unwrap().draft.contains('!'));
        let _ = app.update(Message::Layers(Msg::Name(" Ink ".into())));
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
        let _ = app.update(Message::Layers(Msg::Name("No".into())));
        let _ = app.update(Message::NavKey("escape"));
        assert!(app.layers.renaming.is_none() && shows(&app, "Layer 2"));
        begin(&mut app);
        let _ = app.update(Message::Layers(Msg::Name("Yes".into())));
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
            assert_eq!((app.layers.dragging, app.layers.over), (None, None));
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
        let _ = app.update(Message::Layers(Msg::Over(Over::Above(1))));
        let _ = app.update(Message::NavKey("escape"));
        let _ = app.update(Message::LeftButton(false));
        assert_eq!(last(&app).0, edits + 3);
    }

    #[test]
    fn a_drop_names_the_place_or_does_nothing() {
        let app = app();
        let layers = active(&app).unwrap();
        // Top to bottom: group 3 with 4 in it, 2, 1.
        for (layer, over, want) in [
            (1, Over::Above(2), Some((2, None))),
            (1, Over::Above(4), Some((4, None))),
            (1, Over::Below(4), Some((0, Some(3)))),
            (1, Over::Into(3), Some((4, None))),
            (4, Over::Above(2), Some((2, None))),
            (4, Over::Below(2), Some((1, None))),
            (4, Over::End, Some((0, Some(0)))),
            (3, Over::Below(1), Some((0, Some(0)))),
            // Where it is already.
            (2, Over::Above(2), None),
            (2, Over::Below(2), None),
            (2, Over::Above(1), None),
            (1, Over::Below(2), None),
            (1, Over::End, None),
            (4, Over::Into(3), None),
            // Into itself.
            (3, Over::Into(3), None),
            (3, Over::Above(4), None),
            // Gone since.
            (9, Over::End, None),
            (1, Over::Above(9), None),
        ] {
            let want = want.map(|(above, group)| {
                let inv = on_layer("tyrian.move_layer", layer).arg("above", Value::Int(above));
                group.map_or(inv.clone(), |g| inv.arg("group", Value::Int(g)))
            });
            assert_eq!(place(layers, layer, over), want, "{layer} {over:?}");
        }
    }
}
