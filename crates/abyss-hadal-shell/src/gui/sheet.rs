// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The component sheet (`hadal --components`): every shared component in every state
//! `design-system.md` lists, drawn from `design-components` and the token file, laid out like
//! the design canvas's "Shared components and states" board. It is for token review: change a
//! value in a token file, run `HADAL_TOKENS=FILE hadal --components`, and compare. Interactive
//! widgets on it do nothing.
//!
//! [`SHEET`] is the list of sections. `hadal --gallery DIR` (`gallery.rs`) draws them one at a
//! time and saves an image of each, so a section added here is in the gallery too.

use super::{App, Message, colour};
use colour_widgets::{Curve, CurveEditor, Histogram, Input, Levels, LevelsEditor, LevelsLayout, Picker, Point, Space};
use design_components as dc;
use iced::widget::{Container, button, checkbox, column, container, pick_list, row, scrollable, slider, stack, text, text_input, toggler};
use iced::{Alignment, Background, Border, Color, Element, Length};

/// One framed block of the sheet.
pub struct Section {
    /// Its image in the gallery: `<file>.png`.
    pub file: &'static str,
    title: &'static str,
    /// The components it draws, by their name in `design_components::catalogue` (the part before
    /// the first dot).
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the test that every component has a section"))]
    components: &'static [&'static str],
    body: fn(&App) -> Element<'_, Message>,
}

/// The sheet's sections, row by row. A test fails when a component in the state table is in none.
const SHEET: &[&[Section]] = &[
    &[
        Section { file: "button", title: "Button · 3 variants × 5 states", components: &["button"], body: buttons },
        Section { file: "step", title: "Workflow step · 7 states", components: &["step"], body: steps },
    ],
    &[
        Section { file: "number-field", title: "Number field · scrub, focus, invalid", components: &["number-field"], body: fields },
        Section { file: "layer-row", title: "Layer row · 4 states", components: &["layer-row"], body: rows },
        Section { file: "colour-picker", title: "Colour picker · compact", components: &["colour-picker"], body: picker },
    ],
    &[
        Section { file: "colour-wheel", title: "Colour picker · wheel", components: &["colour-picker"], body: wheel },
        Section { file: "curves", title: "Curves", components: &["graph-editor"], body: curves },
        Section { file: "levels", title: "Levels", components: &["graph-editor"], body: levels },
    ],
    &[Section {
        file: "controls",
        title: "Controls · select, toggle, checkbox, slider, tabs, tooltip",
        components: &["select", "toggle", "checkbox", "slider", "tab", "tooltip"],
        body: controls,
    }],
    &[
        Section { file: "panel", title: "Panel · raised surface", components: &["panel"], body: panel },
        Section { file: "menu-item", title: "Menu item · 4 states", components: &["menu-item"], body: menu_items },
        Section { file: "drop-target", title: "Drop target · tab, split", components: &["drop-target"], body: drop_targets },
    ],
];

/// Every section, in sheet order.
pub fn sections() -> impl Iterator<Item = &'static Section> {
    SHEET.iter().copied().flatten()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let grid = column(SHEET.iter().map(|r| row(r.iter().map(|sec| section(app, sec).into())).spacing(s.s6).into())).spacing(s.s6);
    let page = column![
        app.label("Shared components and states", &l.t.type_.display).color(l.text),
        app.label(
            "Drawn from design-components and the token file (HADAL_TOKENS to load another). Hover and press the live widgets to compare.",
            &l.t.type_.body
        )
        .color(l.text_secondary),
        grid,
    ]
    .spacing(s.s6)
    .padding(s.s8);
    container(scrollable(page).width(Length::Fill).height(Length::Fill)).style(l.fill(l.bg_app)).into()
}

pub fn section<'a>(app: &'a App, s: &Section) -> Container<'a, Message> {
    let l = &app.look;
    container(column![app.label(s.title, &l.t.type_.heading).color(l.text), (s.body)(app)].spacing(l.t.space.s4))
        .padding(l.t.space.s6)
        .style(l.boxed(dc::Look {
            fill: Some(l.t.color.surface_1),
            text: l.t.color.text_primary,
            border: Some(dc::Stroke { color: l.t.color.border_subtle, width: 1.0 }),
            radius: l.t.radius.lg,
            ring: None,
        }))
}

/// Draws a focus ring or glow around `content`: a border `ring.width` wide, `ring.offset` px
/// outside the content's edge.
fn ringed<'a>(content: impl Into<Element<'a, Message>>, ring: Option<dc::Ring>, radius: f32) -> Element<'a, Message> {
    let Some(r) = ring else { return content.into() };
    let pad = r.offset + r.width;
    let c = super::style::color(r.color);
    container(content)
        .padding(pad)
        .style(move |_| container::Style {
            border: Border { color: c, width: r.width, radius: (radius + pad).into() },
            ..Default::default()
        })
        .into()
}

fn mono_note<'a>(app: &'a App, s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a> {
    app.label(s, &app.look.t.type_.label).font(super::style::MONO_FONT).color(c)
}

fn buttons(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let col_w = l.t.space.s8 * 2.0;
    let mut header = row![iced::widget::space().width(col_w)].spacing(s.s4);
    for st in dc::State::ALL {
        header = header.push(container(mono_note(app, st.name(), l.text_muted)).width(col_w));
    }
    let mut out = column![header].spacing(s.s4);
    for (v, label) in [(dc::Variant::Primary, "Export"), (dc::Variant::Secondary, "Plan"), (dc::Variant::Ghost, "Cancel")] {
        let mut r = row![container(mono_note(app, v.name(), l.text_secondary)).width(col_w)].spacing(s.s4).align_y(Alignment::Center);
        for st in dc::State::ALL {
            let look = dc::button(&l.t, v, st);
            let b = button(container(app.label(label, &l.t.type_.ui)).center_y(Length::Fill))
                .height(l.t.control.button_height)
                .padding([0.0, s.s5])
                .style(l.button_in(v, st))
                .on_press(Message::Noop);
            r = r.push(container(ringed(b, look.ring, look.radius)).width(col_w));
        }
        out = out.push(r);
    }
    out.into()
}

fn steps(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let notes = [
        "Not reached yet",
        "In the plan, will run",
        "Working on file 12 of 40",
        "Paused for a person",
        "Outputs written",
        "Inputs unchanged, skipped",
        "Retries used up",
    ];
    let items = dc::Step::ALL.iter().zip(notes).map(|(st, note)| {
        let g = dc::step(&l.t, *st);
        row![
            app.step_dot(*st),
            container(app.label(st.name(), &l.t.type_.ui).color(super::style::color(g.name))).width(l.t.space.s8 * 1.5),
            app.label(note, &l.t.type_.ui).color(super::style::color(g.note)),
        ]
        .spacing(l.t.space.s3)
        .align_y(Alignment::Center)
        .into()
    });
    column(items).spacing(l.t.space.s3).into()
}

fn fields(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let data = [
        (dc::Field::Default, "Exposure", "+0.35", "EV", "Drag the label to scrub"),
        (dc::Field::Focused, "Width", "4096", "px", "Focused · arrow keys step by 1, Shift by 10"),
        (dc::Field::Invalid, "DPI", "72", "dpi", "Print policy needs at least 300"),
    ];
    let items = data.into_iter().map(|(st, label, value, unit, note)| {
        let f = dc::field(&l.t, st);
        let input = text_input("", value)
            .on_input(|_| Message::Noop)
            .size(l.t.type_.mono.size)
            .font(l.font(&l.t.type_.mono))
            .line_height(text::LineHeight::Absolute((f.height - 2.0).into()))
            .padding([0.0, l.t.space.s3])
            .width(l.t.space.s8 * 2.0)
            .style(l.field_in(st));
        let boxed = row![ringed(input, f.input.ring, f.input.radius), mono_note(app, unit, super::style::color(f.unit)),]
            .spacing(l.t.space.s2)
            .align_y(Alignment::Center);
        column![
            row![
                app.label(label.to_uppercase(), &l.t.type_.label).color(super::style::color(f.label)),
                iced::widget::space().width(Length::Fill),
                boxed
            ]
            .align_y(Alignment::Center)
            .width(l.t.space.s8 * 6.0),
            app.label(note, &l.t.type_.label).color(super::style::color(f.note)),
        ]
        .spacing(l.t.space.s2)
        .into()
    });
    column(items).spacing(l.t.space.s5).into()
}

fn rows(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let names = ["Curves", "Skin cleanup", "Background fill", "Old crop"];
    let items = dc::Row::ALL.iter().zip(names).map(|(st, name)| {
        let g = dc::row(&l.t, *st);
        // The thumbnail is content; the canvas surround stands in for a layer's pixels.
        let thumb_fill = super::style::color(l.t.color.canvas_surround).scale_alpha(g.thumb_opacity);
        let thumb_line = super::style::color(g.thumb_border).scale_alpha(g.thumb_opacity);
        let thumb =
            container(iced::widget::space()).width(l.t.space.s7 - l.t.space.s1).height(l.t.space.s6 - l.t.space.s1).style(move |_| {
                container::Style {
                    background: Some(Background::Color(thumb_fill)),
                    border: Border { color: thumb_line, width: 1.0, radius: 2.0.into() },
                    ..Default::default()
                }
            });
        container(
            row![
                thumb,
                app.label(name, &l.t.type_.ui).color(super::style::color(g.look.text)),
                iced::widget::space().width(Length::Fill),
                mono_note(app, st.name(), super::style::color(g.meta)),
            ]
            .spacing(l.t.space.s3)
            .align_y(Alignment::Center),
        )
        .height(g.height)
        .width(l.t.space.s8 * 6.0)
        .center_y(g.height)
        .padding([0.0, l.t.space.s3])
        .style(l.boxed(g.look))
        .into()
    });
    column(items).spacing(l.t.space.s2).into()
}

/// The accent, so the sheet shows the picker over a real value.
fn picker(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let [r, g, b, _] = l.t.color.accent.srgb_f32();
    let sample = Picker::new(Space::srgb(), [r, g, b]);
    row![colour::picker(l, &sample, &colour::picker_layout(l), None), picked(app, &sample)].spacing(l.t.space.s4).into()
}

/// A colour sRGB cannot show, for the gamut note.
fn wheel(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let sample = Picker::new(Space::display_p3(), [0.1, 0.9, 0.3]);
    row![colour::picker(l, &sample, &colour::wheel_layout(l), None), picked(app, &sample)].spacing(l.t.space.s4).into()
}

/// Beside a picker: the swatch, the hex field and the gamut note.
fn picked<'a>(app: &'a App, picker: &Picker) -> Element<'a, Message> {
    let l = &app.look;
    let p = dc::picker(&l.t);
    let shown = colour_widgets::Convert::new(picker.space(), &Space::srgb()).show(picker.rgb());
    let [r, g, b] = shown.rgb;
    let (line, fill) = (super::style::color(p.swatch_border.color), Color::from_rgb(r, g, b));
    let swatch = container(iced::widget::space()).width(Length::Fill).height(p.swatch_height).style(move |_| container::Style {
        background: Some(Background::Color(fill)),
        border: Border { color: line, width: p.swatch_border.width, radius: p.radius.into() },
        ..Default::default()
    });
    let [r, g, b] = picker.rgb8();
    let hex = text_input("", &format!("#{r:02X}{g:02X}{b:02X}"))
        .on_input(|_| Message::Noop)
        .size(l.t.type_.mono.size)
        .font(l.font(&l.t.type_.mono))
        .padding([l.t.space.s2, l.t.space.s3])
        .style(l.field_in(dc::Field::Default));
    let gamut = if shown.in_gamut { "in gamut" } else { "outside sRGB" };
    column![
        swatch,
        app.label("Hex", &l.t.type_.label).color(l.text_secondary),
        hex,
        app.label(format!("{} · {gamut}", picker.space().name()), &l.t.type_.label).color(super::style::color(p.note)),
    ]
    .spacing(l.t.space.s2)
    .width(l.t.space.s8 * 3.0)
    .into()
}

/// A made-up histogram: two humps.
fn histogram() -> Histogram {
    let hump = |x: f32, at: f32, wide: f32| (-((x - at) / wide).powi(2)).exp();
    let counts: Vec<u32> =
        (0..256).map(|i| i as f32 / 255.0).map(|x| (900.0 * hump(x, 0.3, 0.14) + 500.0 * hump(x, 0.7, 0.1)) as u32).collect();
    Histogram::from_counts(&counts)
}

fn curves(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let curve = Curve::new(vec![[0.0, 0.0], [0.28, 0.18], [0.72, 0.84], [1.0, 1.0]]).expect("rising points");
    let look = colour::graph_look(l);
    let (w, h) = dc::graph(&l.t).size;
    let margin = look.handle_radius + 1.0;
    let graph = colour_widgets::Rect::new(margin, margin, w, h);
    let mut editor = CurveEditor::new(curve);
    // Selects the third point, to show both handle colours.
    editor.input(Input::Press(Point::new(margin + w * 0.72, margin + h * 0.16)), graph);
    editor.input(Input::Release, graph);
    colour::surface(editor.shapes(graph, Some(&histogram()), &look), (w + margin * 2.0, h + margin * 2.0), Space::srgb(), None)
}

fn levels(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let g = dc::graph(&l.t);
    let layout = LevelsLayout::new(g.size, g.row_height, l.t.space.s2, g.handle_size / 2.0 + 1.0);
    let editor = LevelsEditor::new(Levels { black: 0.08, white: 0.9, gamma: 1.2, ..Levels::default() });
    colour::surface(editor.shapes(&layout, Some(&histogram()), &colour::graph_look(l)), layout.size(), Space::srgb(), None)
}

fn controls(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let ty = &l.t.type_;
    const MODES: [&str; 3] = ["Normal", "Multiply", "Screen"];
    // Select: a live pick list, then the open state drawn statically (an open iced list is an
    // overlay that closes when the pointer leaves).
    let live = pick_list(&MODES[..], Some("Multiply"), |_| Message::Noop)
        .text_size(ty.ui.size)
        .padding([s.s2, s.s3])
        .width(s.s8 * 4.0)
        .style(l.pick_list())
        .menu_style(l.pick_menu());
    let open = dc::select(&l.t, dc::Select::Open);
    let open_btn = container(
        row![
            app.label("Multiply", &ty.ui).color(super::style::color(open.look.text)),
            iced::widget::space().width(Length::Fill),
            app.label("▾", &ty.ui).color(super::style::color(open.handle))
        ]
        .align_y(Alignment::Center),
    )
    .height(open.height)
    .center_y(open.height)
    .width(s.s8 * 4.0)
    .padding([0.0, s.s3])
    .style(l.boxed(open.look));
    // Every menu item state, as on the canvas board: idle, selected, hover, disabled.
    let states = [
        ("Normal", dc::MenuItem::Idle),
        ("Multiply", dc::MenuItem::Selected),
        ("Screen", dc::MenuItem::Hover),
        ("Dissolve", dc::MenuItem::Disabled),
    ];
    let list = states.iter().map(|(m, state)| {
        let item = dc::menu_item(&l.t, *state);
        container(app.label(*m, &ty.ui).color(super::style::color(item.text)))
            .width(Length::Fill)
            .padding([s.s2, s.s3])
            .style(l.boxed(item))
            .into()
    });
    let menu = container(column(list)).padding(s.s2).width(s.s8 * 4.0).style(l.raised());
    let select = column![
        app.label("Blend mode", &ty.label).color(l.text_secondary),
        live,
        app.label("open", &ty.label).font(super::style::MONO_FONT).color(l.text_muted),
        open_btn,
        menu,
    ]
    .spacing(s.s2);

    let tg = |on: bool, enabled: bool, label: &'static str| {
        let t = toggler(on).label(label).size(l.t.control.toggle_height).text_size(ty.ui.size).spacing(s.s3).style(l.toggler());
        if enabled { t.on_toggle(|_| Message::Noop) } else { t }
    };
    let cb = |on: bool, enabled: bool, label: &'static str| {
        let c = checkbox(on).label(label).size(l.t.control.checkbox_size).text_size(ty.ui.size).spacing(s.s3).style(l.checkbox());
        if enabled { c.on_toggle(|_| Message::Noop) } else { c }
    };
    let switches = column![
        tg(true, true, "Snap to pixels"),
        tg(false, true, "Show guides"),
        tg(false, false, "Disabled"),
        cb(true, true, "Strip GPS on export"),
        cb(false, true, "Keep metadata"),
        cb(false, false, "Disabled"),
        slider(0..=100, 60, |_| Message::Noop).width(s.s8 * 4.0).style(l.slider()),
    ]
    .spacing(s.s4);

    let tabs = app.tab_bar(
        [("Layers", true), ("History", false), ("Recipe", false)]
            .into_iter()
            .map(|(n, a)| (n.to_string(), a, Message::Noop, super::TabOf::Sample)),
        None,
    );
    let chip = container(
        row![app.label("Brush", &ty.ui), app.label("B · raster.tool.brush", &ty.mono).color(l.tooltip_meta())]
            .spacing(s.s3)
            .align_y(Alignment::Center),
    )
    .padding([s.s2, s.s3])
    .style(l.tooltip());
    let right = column![
        container(tabs).width(s.s8 * 5.0),
        chip,
        app.label("Tooltips always show the shortcut and command id.", &ty.label).color(l.text_muted),
    ]
    .spacing(s.s4);

    row![select, switches, right].spacing(s.s7).into()
}

/// The raised surface behind menus, open lists, the palette and dialogs.
fn panel(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let text = column![
        app.label("Raised surface", &l.t.type_.ui),
        app.label("Menus, open lists, the command palette, dialogs", &l.t.type_.label).color(l.text_secondary),
    ]
    .spacing(s.s2);
    // Room around it for the shadow, which is drawn outside the panel's edge.
    container(container(text).padding(s.s5).style(l.raised())).padding(s.s6).into()
}

fn menu_items(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let items = dc::MenuItem::ALL.iter().map(|st| {
        let look = dc::menu_item(&l.t, *st);
        let item = container(app.label("Multiply", &l.t.type_.ui).color(super::style::color(look.text)))
            .width(s.s8 * 4.0)
            .padding([s.s2, s.s3])
            .style(l.boxed(look));
        row![item, mono_note(app, st.name(), l.text_muted)].spacing(s.s4).align_y(Alignment::Center).into()
    });
    column(items).spacing(s.s2).into()
}

/// Where a dragged tab would land: between two tabs, and on the right half of a panel's body.
fn drop_targets(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let bar = |insert| {
        let tabs = [("Layers", true), ("History", false)].into_iter().map(|(n, a)| (n.to_string(), a, Message::Noop, super::TabOf::Sample));
        container(app.tab_bar(tabs, insert)).style(l.fill(l.bg_app))
    };
    let body = || {
        container(app.label("Panel content", &l.t.type_.ui)).padding(s.s4).width(Length::Fill).height(s.s8 * 2.0).style(l.fill(l.surface_1))
    };
    let split = stack![body(), container(app.drop_cover(Some(dock_layout::Side::Right))).height(s.s8 * 2.0)];
    let one = |bar, body| container(column![bar, body]).width(s.s8 * 4.0);
    row![one(bar(Some(1)), Element::from(body())), one(bar(None), split.into())].spacing(s.s5).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The gallery (#160): a component in the state table that no section draws would have no image.
    #[test]
    fn every_component_in_the_state_table_has_a_section() {
        let t = crate::tokens().unwrap();
        let table: BTreeSet<String> = dc::catalogue(&t).iter().map(|e| e.name.split('.').next().unwrap().to_string()).collect();
        let sheet: BTreeSet<String> = sections().flat_map(|s| s.components).map(|c| c.to_string()).collect();
        let missing: Vec<_> = table.difference(&sheet).collect();
        assert!(missing.is_empty(), "in the state table but in no section of the sheet: {missing:?}");
        let unknown: Vec<_> = sheet.difference(&table).collect();
        assert!(unknown.is_empty(), "named by a section but not in the state table: {unknown:?}");
        let files: BTreeSet<_> = sections().map(|s| s.file).collect();
        assert_eq!(files.len(), sections().count(), "two sections share a file name");
    }
}
