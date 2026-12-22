// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Harbor panel: the open folder's files as a list, a filter, and the selected file's rating
//! and tags. Every change is a `harbor.*` command; only the selected row and half-typed text live
//! here. The layout is a stand-in: Harbor is not on the component board yet, and thumbnails wait
//! for the image codec port (ADR-009).

use super::{App, Message};
use abyss_hadal_core::{Asset, Filter, Invocation, MAX_RATING, Value};
use iced::widget::{button, column, container, row, scrollable, text_input};
use iced::{Alignment, Element, Length, Task};
use std::path::{Path, PathBuf};

/// Rows drawn at most: the list is not virtual, and every row is laid out on every frame.
const MAX_ROWS: usize = 500;

#[derive(Default)]
pub struct Harbor {
    selected: Option<PathBuf>,
    pub tag_draft: String,
    /// A name pattern the filter refused (a `[` being typed), kept so the field shows it.
    pub refused_name: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Select(PathBuf),
    Name(String),
    MinRating(i8),
    TagFilter(String),
    TagDraft(String),
    AddTag(PathBuf),
}

fn filter(f: Filter) -> Invocation {
    Invocation::new("harbor.filter", 1)
        .arg("name", Value::Text(f.name))
        .arg("min_rating", Value::Int(f.min_rating.into()))
        .arg("tag", Value::Text(f.tag))
}

fn on_file(id: &str, p: &Path) -> Invocation {
    Invocation::new(id, 1).arg("path", Value::Text(p.display().to_string()))
}

fn stars(rating: i8) -> String {
    match rating {
        ..0 => "rejected".into(),
        n => (1..=MAX_RATING).map(|i| if i <= n { '★' } else { '☆' }).collect(),
    }
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    let now = app.shell.harbor().filter().clone();
    match m {
        Msg::Select(p) => {
            app.harbor.selected = Some(p);
            app.harbor.tag_draft.clear();
            Task::none()
        }
        Msg::Name(name) => {
            let t = app.run(filter(Filter { name: name.clone(), ..now }));
            app.harbor.refused_name = (app.shell.harbor().filter().name != name).then_some(name);
            t
        }
        Msg::MinRating(min_rating) => app.run(filter(Filter { min_rating, ..now })),
        Msg::TagFilter(tag) => app.run(filter(Filter { tag, ..now })),
        Msg::TagDraft(s) => {
            app.harbor.tag_draft = s;
            Task::none()
        }
        Msg::AddTag(p) => {
            let t = app.run(on_file("harbor.tag", &p).arg("tag", Value::Text(app.harbor.tag_draft.clone())));
            if !app.status_error {
                app.harbor.tag_draft.clear();
            }
            t
        }
    }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let s = &l.t.space;
    let b = app.shell.harbor();
    let small = |label: String, msg: Option<Message>, id: &'static str| {
        app.tip(button(app.label(label, &ty.ui)).padding([s.s2, s.s3]).style(l.secondary()).on_press_maybe(msg), id)
    };
    let browse = small("Browse...".into(), Some(Message::Command("harbor.browse")), "harbor.browse");
    let Some(folder) = b.folder() else {
        return column![browse, app.note("No folder open.")].spacing(s.s3).padding(s.s5).into();
    };
    let go = |p: &Path| Message::Run(on_file("harbor.browse", p));
    let top = row![
        browse,
        small("Up".into(), folder.parent().map(go), "harbor.browse"),
        small("Refresh".into(), Some(Message::Command("harbor.refresh")), "harbor.refresh"),
    ]
    .spacing(s.s2);

    let f = b.filter();
    let refused = app.harbor.refused_name.as_deref();
    let field = |hint: &'static str, value: &str, bad: bool| {
        text_input(hint, value).size(ty.body.size).font(l.font(&ty.body)).padding(s.s2).style(l.field(bad))
    };
    let at_least = |n: i8| {
        // Pressing the current minimum again clears it.
        let to = if f.min_rating == n { 0 } else { n };
        let mark = if n <= f.min_rating { "★" } else { "☆" };
        button(app.label(mark, &ty.ui)).padding(s.s1).style(l.ghost()).on_press(Message::Harbor(Msg::MinRating(to))).into()
    };
    let filters = row![
        field("Filter by name", refused.unwrap_or(&f.name), refused.is_some()).on_input(|t| Message::Harbor(Msg::Name(t))),
        field("Tag", &f.tag, false).on_input(|t| Message::Harbor(Msg::TagFilter(t))).width(s.s8 * 2.0),
        app.tip(row((1..=MAX_RATING).map(at_least)), "harbor.filter"),
    ]
    .spacing(s.s2)
    .align_y(Alignment::Center);

    let list: Element<'_, Message> = match b.listing() {
        None => app.note("Reading..."),
        Some(Err(e)) => container(app.label(e, &ty.body).color(l.error)).padding(s.s5).into(),
        Some(Ok(all)) => {
            let folders = all.folders.iter().map(|p| {
                let name = p.file_name().unwrap_or_default().to_string_lossy();
                item(app, row![app.label(format!("{name}/"), &ty.body)], false, go(p))
            });
            let mut rows: Vec<_> = folders.take(MAX_ROWS).collect();
            let room = MAX_ROWS - rows.len();
            rows.extend(b.shown().take(room).map(|a| asset_row(app, a)));
            let hidden = (all.folders.len() + b.shown().count()).saturating_sub(MAX_ROWS);
            if hidden > 0 {
                rows.push(app.note(format!("{hidden} more. Filter to narrow the list.")));
            } else if b.shown().next().is_none() {
                rows.push(app.note(if all.assets.is_empty() { "No files here." } else { "No file matches the filter." }));
            }
            scrollable(column(rows)).into()
        }
    };
    let mut col =
        column![top, app.label(folder.display().to_string(), &ty.mono).color(l.text_muted), filters, container(list).height(Length::Fill)];
    // Only while it is listed: a filter or another folder can take the selected file away.
    if let Some(a) = b.shown().find(|a| Some(&a.path) == app.harbor.selected.as_ref()) {
        col = col.push(details(app, a));
    }
    col.spacing(s.s3).padding(s.s5).into()
}

/// One selectable list row.
fn item<'a>(app: &'a App, content: iced::widget::Row<'a, Message>, selected: bool, msg: Message) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    button(content.spacing(s.s3).align_y(Alignment::Center))
        .width(Length::Fill)
        .padding([s.s2, s.s3])
        .style(l.list_row(selected))
        .on_press(msg)
        .into()
}

fn asset_row<'a>(app: &'a App, a: &Asset) -> Element<'a, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let meta = match &a.problem {
        Some(_) => app.label("sidecar unreadable", &ty.ui).color(l.warn),
        None if a.meta.rating == 0 => app.label("", &ty.ui),
        None => app.label(stars(a.meta.rating), &ty.ui).color(l.text_secondary),
    };
    let content = row![app.label(a.name(), &ty.body).width(Length::Fill), meta];
    item(app, content, app.harbor.selected.as_ref() == Some(&a.path), Message::Harbor(Msg::Select(a.path.clone())))
}

fn details<'a>(app: &'a App, a: &Asset) -> Element<'a, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let s = &l.t.space;
    let head = row![
        app.label(a.name(), &ty.heading).color(l.text).width(Length::Fill),
        app.tip(
            button(app.label("Open", &ty.ui))
                .padding([s.s2, s.s4])
                .style(l.primary())
                .on_press(Message::Run(on_file("file.open", &a.path))),
            "file.open"
        ),
    ]
    .align_y(Alignment::Center);
    let size = app.label(format!("{} bytes", a.size), &ty.mono).color(l.text_muted);
    if let Some(p) = &a.problem {
        return column![head, size, app.label(p.clone(), &ty.body).color(l.warn)].spacing(s.s3).into();
    }
    let rate = |n: i8| {
        // Pressing the current rating again clears it.
        let to = if a.meta.rating == n { 0 } else { n };
        let mark = if n <= a.meta.rating { "★" } else { "☆" };
        button(app.label(mark, &ty.title))
            .padding(s.s1)
            .style(l.ghost())
            .on_press(Message::Run(on_file("harbor.rate", &a.path).arg("rating", Value::Int(to.into()))))
            .into()
    };
    let chip = |t: &String| {
        let remove = Message::Run(on_file("harbor.untag", &a.path).arg("tag", Value::Text(t.clone())));
        app.tip(button(app.label(format!("{t} ×"), &ty.ui)).padding([s.s1, s.s3]).style(l.secondary()).on_press(remove), "harbor.untag")
    };
    let add = Message::Harbor(Msg::AddTag(a.path.clone()));
    let can_add = !app.harbor.tag_draft.trim().is_empty();
    column![
        head,
        size,
        app.tip(row((1..=MAX_RATING).map(rate)), "harbor.rate"),
        row(a.meta.tags.iter().map(chip)).spacing(s.s2).wrap(),
        row![
            text_input("Add a tag", &app.harbor.tag_draft)
                .on_input(|t| Message::Harbor(Msg::TagDraft(t)))
                .on_submit_maybe(can_add.then(|| add.clone()))
                .size(ty.body.size)
                .font(l.font(&ty.body))
                .padding(s.s2)
                .style(l.input()),
            app.tip(
                button(app.label("Add", &ty.ui)).padding([s.s2, s.s4]).style(l.secondary()).on_press_maybe(can_add.then_some(add)),
                "harbor.tag"
            ),
        ]
        .spacing(s.s2)
        .align_y(Alignment::Center),
    ]
    .spacing(s.s3)
    .into()
}
