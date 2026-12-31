// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Command palette: filter every registered command, run one, or fill in its parameters from
//! the command's typed schema. Each row shows the title, the shortcut and the command id that
//! workflow files call. Parameters whose spec names a list of choices get a picker that shows
//! labels (panel titles, group places) and fills in the stable value the command takes.

use super::{App, Message};
use abyss_hadal_core::{Choice, Choices, CommandSpec, Invocation, ParamKind, Shell, Value};
use command_registry::{ParamSpec, filter};
use iced::advanced::widget::operation::{Focusable, Outcome};
use iced::advanced::widget::{Id, Operation};
use iced::widget::{Space, button, column, container, pick_list, row, text, text_input};
use iced::{Alignment, Element, Length, Task};
use std::path::PathBuf;

pub const INPUT_ID: &str = "palette-input";
const MAX_ROWS: usize = 10;

pub fn field_id(i: usize) -> String {
    format!("palette-field-{i}")
}

#[derive(Debug, Default)]
pub struct Palette {
    pub query: String,
    pub selected: usize,
    pub form: Option<Form>,
}

/// Parameters for one command, as text drafts until submitted.
#[derive(Debug)]
pub struct Form {
    id: &'static str,
    title: &'static str,
    params: Vec<ParamSpec>,
    drafts: Vec<String>,
    /// Per parameter: the values a picker offers, or `None` for a text field. Taken when the
    /// form opens; the layout cannot change while the palette is up.
    choices: Vec<Option<Vec<Choice>>>,
    error: Option<String>,
}

impl Form {
    pub fn new(spec: &CommandSpec, shell: &Shell) -> Form {
        let choices: Vec<_> = spec.params.iter().map(|p| p.choices.map(|src| shell.choices(src)).unwrap_or_default()).collect();
        let start = |(p, c): (&ParamSpec, &Choices)| p.default.as_ref().or(c.picked.as_ref()).map(draft).unwrap_or_default();
        Form {
            id: spec.id,
            title: spec.title,
            drafts: spec.params.iter().zip(&choices).map(start).collect(),
            // An empty list would leave nothing to pick, so it falls back to a text field.
            choices: choices.into_iter().map(|c| Some(c.list).filter(|l| !l.is_empty())).collect(),
            params: spec.params.clone(),
            error: None,
        }
    }

    /// Fills in a field.
    pub fn set(&mut self, name: &str, draft: String) {
        if let Some(i) = self.params.iter().position(|p| p.name == name) {
            self.drafts[i] = draft;
        }
    }

    /// Does not ask for the parameters `out` names, which keep their defaults.
    pub fn leave_out(&mut self, out: impl Fn(&str) -> bool) {
        let keep: Vec<bool> = self.params.iter().map(|p| p.default.is_none() || !out(p.name)).collect();
        let mut kept = keep.iter();
        self.params.retain(|_| *kept.next().expect("one each"));
        let mut kept = keep.iter();
        self.drafts.retain(|_| *kept.next().expect("one each"));
        let mut kept = keep.iter();
        self.choices.retain(|_| *kept.next().expect("one each"));
    }

    /// The picked choice of parameter `i`, if it has a picker and its draft matches one.
    fn picked(&self, i: usize) -> Option<&Choice> {
        self.choices[i].as_ref()?.iter().find(|c| draft(&c.value) == self.drafts[i])
    }

    /// Drafts to typed values. Empty drafts of optional parameters fall back to the default.
    fn invocation(&self) -> Result<Invocation, String> {
        let mut inv = Invocation::new(self.id);
        for ((p, d), choices) in self.params.iter().zip(&self.drafts).zip(&self.choices) {
            let d = d.trim();
            if d.is_empty() {
                if p.default.is_some() {
                    continue;
                }
                return Err(match p.kind {
                    _ if choices.is_some() => format!("choose a {}", p.name),
                    ParamKind::Color => format!("{} is required: enter a colour such as #FF8800", p.name),
                    _ => format!("{} is required", p.name),
                });
            }
            let v = match p.kind {
                ParamKind::Bool => Value::Bool(d.parse().map_err(|_| format!("{}: enter true or false", p.name))?),
                ParamKind::Int { .. } => Value::Int(d.parse().map_err(|_| format!("{}: enter a whole number", p.name))?),
                ParamKind::Float { .. } => Value::Float(d.parse().map_err(|_| format!("{}: enter a number", p.name))?),
                ParamKind::Text | ParamKind::Color | ParamKind::Path => Value::Text(d.to_string()),
            };
            inv.args.insert(p.name.to_string(), v);
        }
        Ok(inv)
    }
}

fn draft(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        other => other.to_string(),
    }
}

#[derive(Clone, Debug)]
pub enum Msg {
    Query(String),
    Move(i32),
    Submit,
    Pick(&'static str),
    Field(usize, String),
    Choose(usize, Choice),
    Browse(usize),
    Browsed(usize, Option<PathBuf>),
    Back,
    /// Tab (`false`) or Shift+Tab (`true`) in a form: the field that had focus, if any.
    Step(Option<usize>, bool),
}

fn results(app: &App) -> Vec<&CommandSpec> {
    filter(app.shell.registry().specs(), &app.palette.query).into_iter().take(MAX_ROWS).collect()
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    match m {
        Msg::Query(q) => {
            app.palette.query = q;
            app.palette.selected = 0;
        }
        Msg::Move(d) => {
            let n = results(app).len();
            if n > 0 {
                app.palette.selected = (app.palette.selected as i64 + d as i64).rem_euclid(n as i64) as usize;
            }
        }
        Msg::Submit => {
            if app.palette.form.is_some() {
                return submit_form(app);
            }
            let id = results(app).get(app.palette.selected).map(|s| s.id);
            if let Some(id) = id {
                return update(app, Msg::Pick(id));
            }
        }
        Msg::Pick(id) => {
            let close = app.run(Invocation::new("palette.close"));
            return close.chain(app.command(id));
        }
        Msg::Field(i, s) => {
            if let Some(f) = &mut app.palette.form {
                f.drafts[i] = s;
                f.error = None;
            }
        }
        Msg::Choose(i, c) => {
            if let Some(f) = &mut app.palette.form {
                f.drafts[i] = draft(&c.value);
                f.error = None;
            }
        }
        Msg::Browse(i) => {
            let chosen = move |h: Option<rfd::FileHandle>| Message::Palette(Msg::Browsed(i, h.map(|h| h.path().to_path_buf())));
            let writes = app.palette.form.as_ref().is_some_and(|f| super::SAVE_DIALOG.contains(&f.id));
            let d = rfd::AsyncFileDialog::new();
            return if writes { Task::perform(d.save_file(), chosen) } else { Task::perform(d.pick_file(), chosen) };
        }
        Msg::Browsed(i, Some(p)) => {
            if let Some(f) = &mut app.palette.form {
                f.drafts[i] = p.display().to_string();
            }
        }
        Msg::Browsed(_, None) => {}
        Msg::Back => {
            app.palette.form = None;
            return iced::widget::operation::focus(INPUT_ID);
        }
        Msg::Step(current, back) => {
            if let Some(f) = &app.palette.form {
                return iced::widget::operation::focus(field_id(next_field(current, f.params.len(), back)));
            }
        }
    }
    Task::none()
}

/// Tab and Shift+Tab in a form: find the focused field, then step to the next or previous one,
/// wrapping inside the form. iced's own `focus_next` walks every focusable widget in the window
/// (the inspector inputs too), so the form does its own stepping.
pub fn tab(app: &App, back: bool) -> Task<Message> {
    let Some(f) = &app.palette.form else { return Task::none() };
    let fields = (0..f.params.len()).map(|i| Id::from(field_id(i))).collect();
    iced::advanced::widget::operate(FocusedField { fields, found: None }).map(move |cur| Message::Palette(Msg::Step(cur, back)))
}

/// The field after (or before) `current` in a form of `n` fields, wrapping at both ends. With no
/// field focused, Tab starts at the first field and Shift+Tab at the last.
fn next_field(current: Option<usize>, n: usize, back: bool) -> usize {
    match (current, back) {
        _ if n == 0 => 0,
        (None, false) => 0,
        (None, true) => n - 1,
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
    }
}

/// Finds which form field has focus. Always finishes with an outcome (`None` when no field is
/// focused), so Tab still moves focus into the form after a click elsewhere.
struct FocusedField {
    fields: Vec<Id>,
    found: Option<usize>,
}

impl Operation<Option<usize>> for FocusedField {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Option<usize>>)) {
        operate(self);
    }

    fn focusable(&mut self, id: Option<&Id>, _bounds: iced::Rectangle, state: &mut dyn Focusable) {
        if state.is_focused() {
            self.found = id.and_then(|id| self.fields.iter().position(|f| f == id));
        }
    }

    fn finish(&self) -> Outcome<Option<usize>> {
        Outcome::Some(self.found)
    }
}

fn submit_form(app: &mut App) -> Task<Message> {
    let Some(form) = &mut app.palette.form else { return Task::none() };
    let checked = form.invocation().and_then(|inv| app.shell.registry().validate(&inv).map(|_| inv).map_err(|e| e.to_string()));
    match checked {
        Ok(inv) => {
            let close = app.run(Invocation::new("palette.close"));
            close.chain(app.run(inv))
        }
        Err(e) => {
            form.error = Some(e);
            Task::none()
        }
    }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let width = l.t.space.s8 * 12.0;
    let inner: Element<'_, Message> = match &app.palette.form {
        Some(f) => form_view(app, f),
        None => {
            let input = text_input("Type a command", &app.palette.query)
                .id(INPUT_ID)
                // Read-only during `--shot` and `--bench`, so stray typing cannot change a capture.
                .on_input_maybe((!app.capturing()).then_some(|q| Message::Palette(Msg::Query(q))))
                .on_submit(Message::Palette(Msg::Submit))
                .size(ty.body.size)
                .padding(l.t.space.s3)
                .style(l.input());
            let rows = results(app).into_iter().enumerate().map(|(i, s)| {
                let sc = s.shortcut.as_ref().map(|s| s.label()).unwrap_or_default();
                let dots = if s.params.iter().any(|p| p.default.is_none()) { "..." } else { "" };
                // Disabled rows stay listed, so the command can still be found; Enter on one
                // reports why in the status bar (`App::command`).
                let enabled = app.shell.ready(s.id).is_ok();
                let label = row![
                    app.label(format!("{}{dots}", s.title), &ty.body).color(if enabled { l.text } else { l.text_disabled }),
                    Space::new().width(Length::Fill),
                    app.label(sc, &ty.mono).color(l.text_muted),
                    Space::new().width(l.t.space.s5),
                    app.label(s.id, &ty.mono).color(l.text_muted),
                ]
                .align_y(Alignment::Center);
                let selected = i == app.palette.selected;
                let (sel, hover) = (l.surface_3, l.surface_3);
                button(label)
                    .width(Length::Fill)
                    .padding([l.t.space.s2, l.t.space.s4])
                    .on_press_maybe(enabled.then_some(Message::Palette(Msg::Pick(s.id))))
                    .style(move |_, status| button::Style {
                        background: (selected || status == button::Status::Hovered).then_some(if selected { sel } else { hover }.into()),
                        ..Default::default()
                    })
                    .into()
            });
            let list: Element<'_, Message> = if results(app).is_empty() {
                app.label("No matching command", &ty.body).color(l.text_muted).into()
            } else {
                column(rows).into()
            };
            column![input, list].spacing(l.t.space.s2).into()
        }
    };
    // Clicks inside the panel must not reach the scrim, which closes the palette.
    iced::widget::mouse_area(container(inner).id(super::steps::region("palette")).width(width).padding(l.t.space.s3).style(l.raised()))
        .on_press(Message::Noop)
        .into()
}

fn form_view<'a>(app: &'a App, f: &'a Form) -> Element<'a, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let mut col = column![
        row![app.label(f.title, &ty.title).color(l.text), Space::new().width(Length::Fill), app.label(f.id, &ty.mono).color(l.text_muted)]
            .align_y(Alignment::Center)
    ]
    .spacing(l.t.space.s3);
    for (i, p) in f.params.iter().enumerate() {
        let req = if p.default.is_none() { "" } else { " (optional)" };
        if let Some(options) = &f.choices[i] {
            // The help text names the raw value (a panel id); the picker shows labels instead.
            let picker = pick_list(options.as_slice(), f.picked(i), move |c| Message::Palette(Msg::Choose(i, c)))
                .placeholder(format!("Choose a {}", p.name))
                .text_size(ty.body.size)
                .padding(l.t.space.s3)
                .width(Length::Fill)
                .style(l.pick_list())
                .menu_style(l.pick_menu());
            col = col.push(app.label(format!("{}{req}", capitalise(p.name)), &ty.ui).color(l.text_secondary)).push(picker);
            continue;
        }
        let mut input_row = row![
            text_input(p.kind.name(), &f.drafts[i])
                .id(field_id(i))
                .on_input(move |s| Message::Palette(Msg::Field(i, s)))
                .on_submit(Message::Palette(Msg::Submit))
                .size(ty.body.size)
                .padding(l.t.space.s3)
                .style(l.input())
        ]
        .spacing(l.t.space.s2);
        if p.kind == ParamKind::Path {
            input_row = input_row.push(
                button(app.label("Browse", &ty.ui))
                    .padding([l.t.space.s3, l.t.space.s4])
                    .style(l.secondary())
                    .on_press(Message::Palette(Msg::Browse(i))),
            );
        }
        col = col.push(app.label(format!("{}{req}: {}", p.name, p.help), &ty.ui).color(l.text_secondary)).push(input_row);
    }
    if let Some(e) = &f.error {
        col = col.push(text(e).size(ty.ui.size).color(l.error));
    }
    col.push(row![
        button(app.label("Back", &ty.ui)).padding([l.t.space.s2, l.t.space.s4]).style(l.ghost()).on_press(Message::Palette(Msg::Back)),
        Space::new().width(Length::Fill),
        button(app.label("Run", &ty.ui)).padding([l.t.space.s2, l.t.space.s5]).style(l.primary()).on_press(Message::Palette(Msg::Submit)),
    ])
    .into()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use abyss_hadal_app::{Commands, link};
    use abyss_hadal_core::Kind;

    fn form(kind: ParamKind, draft: &str) -> Form {
        Form {
            id: "t.cmd",
            title: "T",
            params: vec![ParamSpec::required("color", kind, "")],
            drafts: vec![draft.into()],
            choices: vec![None],
            error: None,
        }
    }

    #[test]
    fn pickers_fill_stable_values() {
        let (shell, _) = abyss_hadal_core::Shell::new(abyss_hadal_core::Config::default(), vec![]);
        let spec = shell.registry().spec("layout.move_tab").unwrap();
        let mut f = Form::new(spec, &shell);
        assert!(f.choices.iter().all(Option::is_some), "panel and group both get pickers");
        assert_eq!(f.invocation().unwrap_err(), "choose a panel");
        let layers = f.choices[0].as_ref().unwrap().iter().find(|c| c.label == "Layers").unwrap().clone();
        let group = f.choices[1].as_ref().unwrap().iter().find(|c| c.label.starts_with("Right, top")).unwrap().clone();
        f.drafts = vec![draft(&layers.value), draft(&group.value)];
        assert_eq!(f.picked(0), Some(&layers));
        let inv = f.invocation().unwrap();
        assert_eq!(inv.args["panel"], Value::Text("layers".into()));
        assert_eq!(inv.args["group"], Value::Int(1));
    }

    /// An app whose one command takes a value from a list its document fills.
    struct Listed;
    impl abyss_hadal_app::App for Listed {
        type Doc = ();

        fn id(&self) -> &'static str {
            "listed"
        }
        fn commands(&self, r: &mut Commands<()>) {
            let text = |name, source| ParamSpec::required(name, ParamKind::Text, "").choices(source);
            let kept = ParamSpec::optional("kept", ParamKind::Text, Value::Text("one".into()), "").choices("listed.some");
            let spec = CommandSpec::new("listed.take", "Take", Kind::App).needs_document();
            r.register(spec.param(text("some", "listed.some")).param(text("none", "listed.none")).param(kept), |_, _| Ok(()));
        }
        fn file_types(&self) -> &'static [&'static str] {
            &["listed"]
        }
        fn new_doc(&self, _: &std::path::Path) {}
        fn choices(&self, _: &(), source: &str) -> Choices {
            if source != "listed.some" {
                return Choices::default();
            }
            let choice = |v: &str| Choice { value: Value::Text(v.into()), label: v.to_uppercase() };
            Choices { list: vec![choice("one"), choice("two")], picked: Some(Value::Text("two".into())) }
        }
    }

    #[test]
    fn a_form_starts_with_what_the_app_picked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.listed");
        std::fs::write(&path, b"").unwrap();
        let (mut shell, _) = Shell::new(abyss_hadal_core::Config::default(), vec![link(Listed)]);
        shell.run(&Invocation::new("file.open").arg("path", Value::Text(path.display().to_string()))).unwrap();
        let f = Form::new(shell.registry().spec("listed.take").unwrap(), &shell);
        assert_eq!(f.drafts, ["two", "", "one"], "a default stays");
        assert_eq!(f.picked(0).unwrap().label, "TWO");
        assert!(f.choices[1].is_none(), "nothing to pick: a text field");
    }

    #[test]
    fn enter_runs_a_form_of_pickers() {
        use iced::keyboard::{self, key};
        let mut app = super::super::tests::app_with(abyss_hadal_core::Config::default());
        let enter = |app: &mut App, repeat| {
            let _ = app.update(Message::Key(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key::Named::Enter),
                modified_key: keyboard::Key::Named(key::Named::Enter),
                physical_key: key::Physical::Code(key::Code::Enter),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat,
            }));
        };
        let _ = app.command("layout.select_tab");
        enter(&mut app, false);
        assert_eq!(app.palette.form.as_ref().unwrap().error.as_deref(), Some("choose a panel"));
        let queue = app.palette.form.as_ref().unwrap().choices[0].as_ref().unwrap().iter().find(|c| c.label == "Queue").unwrap().clone();
        let _ = app.update(Message::Palette(Msg::Choose(0, queue)));
        enter(&mut app, true);
        assert!(app.shell.palette_open(), "the key that opened the form, held down");
        enter(&mut app, false);
        assert!(!app.shell.palette_open());
        let group = app.shell.layout().group_of("queue").unwrap();
        assert_eq!(app.shell.layout().groups()[group].active_tab(), "queue");
    }

    #[test]
    fn empty_required_field_says_required() {
        assert_eq!(form(ParamKind::Color, "  ").invocation().unwrap_err(), "color is required: enter a colour such as #FF8800");
        assert_eq!(form(ParamKind::Text, "").invocation().unwrap_err(), "color is required");
        assert!(form(ParamKind::Color, "#FF8800").invocation().is_ok());
    }

    #[test]
    fn tab_steps_through_fields_and_wraps() {
        assert_eq!(next_field(Some(0), 2, false), 1);
        assert_eq!(next_field(Some(1), 2, false), 0);
        assert_eq!(next_field(Some(0), 2, true), 1);
        assert_eq!(next_field(Some(1), 3, true), 0);
        assert_eq!(next_field(Some(0), 1, false), 0);
        assert_eq!(next_field(None, 3, false), 0);
        assert_eq!(next_field(None, 3, true), 2);
        assert_eq!(next_field(None, 0, true), 0);
    }

    struct Fake(bool);
    impl Focusable for Fake {
        fn is_focused(&self) -> bool {
            self.0
        }
        fn focus(&mut self) {}
        fn unfocus(&mut self) {}
    }

    fn focused(widgets: &[(Option<&str>, bool)]) -> Option<usize> {
        let mut op = FocusedField { fields: (0..2).map(|i| Id::from(field_id(i))).collect(), found: None };
        for (id, f) in widgets {
            let id = id.map(|s| Id::from(s.to_string()));
            op.focusable(id.as_ref(), iced::Rectangle::default(), &mut Fake(*f));
        }
        match op.finish() {
            Outcome::Some(v) => v,
            _ => panic!("FocusedField must always finish with an outcome"),
        }
    }

    #[test]
    fn finds_the_focused_form_field() {
        assert_eq!(focused(&[(Some("palette-field-0"), false), (Some("palette-field-1"), true)]), Some(1));
        // Focus outside the form (an inspector input, or none) reads as no field.
        assert_eq!(focused(&[(Some("palette-field-0"), false), (Some("inspector"), true)]), None);
        assert_eq!(focused(&[(None, true), (Some("palette-field-1"), false)]), None);
        assert_eq!(focused(&[]), None);
    }
}
