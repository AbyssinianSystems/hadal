// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings page (`settings.open`): the device every engine runs on (ADR-049). A click sends
//! `device.use` with `save`; the only state kept here is the draft of the thread count. Not on
//! the design canvas yet: it is built from the palette's panel, list rows and field.

use super::{App, Message};
use abyss_hadal_core::{Device, DeviceChoice, DeviceKind, EngineStatus, Invocation, Value};
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, text_input};
use iced::{Alignment, Element, Length};

/// Saves `id` as the setting. `threads` 0: the engine decides.
fn choose(id: &str, threads: u32) -> Message {
    Message::Run(
        Invocation::new("device.use")
            .arg("device", Value::Text(id.into()))
            .arg("threads", Value::Int(threads.into()))
            .arg("save", Value::Bool(true)),
    )
}

/// The thread field's text as the command takes it: empty means the engine decides.
fn threads(draft: &str) -> Option<u32> {
    if draft.trim().is_empty() { Some(0) } else { draft.trim().parse().ok() }
}

fn about(d: &Device) -> String {
    let kind = match d.kind {
        DeviceKind::Cpu => return format!("CPU, {} threads", d.threads),
        DeviceKind::DiscreteGpu => "Discrete GPU",
        DeviceKind::IntegratedGpu => "Integrated GPU",
        DeviceKind::OtherGpu => "GPU",
    };
    if d.driver.is_empty() { kind.into() } else { format!("{kind}, driver {}", d.driver) }
}

/// What one engine makes of the setting, and whether that needs a look.
fn engine_line(e: &EngineStatus) -> (String, bool) {
    match &e.health.device {
        _ if !e.has_devices => ("ignores this setting: it has no choice of device".into(), false),
        Some(d) => match &d.fell_back {
            Some(why) => (format!("on {}: {why}", d.device.name), true),
            None => (format!("on {}", d.device.name), false),
        },
        None => ("not running; follows the setting when it starts".into(), false),
    }
}

/// Status bar: the devices in use, and each engine that is not on the chosen one.
pub fn status_cells(app: &App) -> Vec<Element<'_, Message>> {
    let l = &app.look;
    let ty = &l.t.type_;
    let mut names: Vec<String> = vec![];
    let mut out = vec![];
    for e in app.shell.engines() {
        let Some(d) = e.health.device else { continue };
        if let Some(why) = &d.fell_back {
            out.push(app.label(format!("{} engine on {}: {why}", e.port, d.device.name), &ty.ui).color(l.warn).into());
        } else if !names.contains(&d.device.name) {
            names.push(d.device.name);
        }
    }
    if !names.is_empty() {
        out.insert(0, app.label(names.join(", "), &ty.mono).color(l.text_secondary).into());
    }
    out
}

/// Pen input is a beta and says so. Off leaves pens to the toolkit, as before there was any.
fn pen_section(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let (ty, s) = (&l.t.type_, &l.t.space);
    let on = app.shell.pen_input();
    let state = match &app.pen.reader {
        _ if !on => "Off".into(),
        Some(Err(why)) => format!("On, but {why}"),
        // It answers in the window's first frames.
        Some(Ok(())) | None => "On".into(),
    };
    let switch = Message::Run(Invocation::new("pen.use").arg("on", Value::Bool(!on)));
    let label = if on { "Turn pen off" } else { "Turn pen on" };
    column![
        app.label("PEN (BETA)", &ty.label).color(l.text_muted),
        row![
            // A long reason wraps. It must not push the switch out.
            app.label(state, &ty.ui).color(l.text_secondary).width(Length::Fill),
            app.tip(button(app.label(label, &ty.ui)).padding([s.s2, s.s4]).style(l.secondary()).on_press(switch), "pen.use"),
        ]
        .spacing(s.s3)
        .align_y(Alignment::Center),
        app.label(super::pen::WARNING, &ty.ui).color(l.warn),
        app.label("To make a brush react, press the button after a setting in the Brush panel and add pressure or tilt.", &ty.ui)
            .color(l.text_secondary),
    ]
    .spacing(s.s2)
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let s = &l.t.space;
    let setting = app.shell.device();
    let saved = setting.saved();
    let heading = |t: &str| app.label(t.to_uppercase(), &ty.label).color(l.text_muted);
    let item = |name: String, more: String, on: bool, msg: Message| {
        button(
            row![
                app.label(name, &ty.body).color(l.text),
                Space::new().width(Length::Fill),
                app.label(more, &ty.ui).color(l.text_secondary)
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([s.s2, s.s3])
        .style(l.list_row(on))
        .on_press(msg)
    };

    let devices = setting.devices();
    // `cpu` names no processor. With one processor in the list, that is the one.
    let cpus = devices.iter().filter(|d| !d.kind.is_gpu()).count();
    let is_saved = |d: &Device| d.id == saved.id() || (saved.id() == "cpu" && cpus == 1 && !d.kind.is_gpu());
    let mut list = column![item(
        "Automatic".into(),
        "The fastest GPU that works, else the CPU".into(),
        *saved == DeviceChoice::Auto,
        choose("auto", 0)
    )]
    .spacing(s.s1);
    for d in &devices {
        list = list.push(item(d.name.clone(), about(d), is_saved(d), choose(&d.id, 0)));
    }
    // Kept although no engine lists it (now): the user may plug it back in.
    if *saved != DeviceChoice::Auto && !devices.iter().any(|d| is_saved(d)) {
        let more = if devices.is_empty() {
            ""
        } else if saved.id() == "cpu" {
            "Any processor"
        } else {
            "Not on this machine"
        };
        list = list.push(item(saved.id().into(), more.into(), true, choose(saved.id(), saved.threads().unwrap_or(0))));
    }
    let mut page = column![
        row![
            app.label("Settings", &ty.title).color(l.text),
            Space::new().width(Length::Fill),
            app.tip(
                button(app.label("Close", &ty.ui)).padding([s.s2, s.s4]).style(l.secondary()).on_press(Message::Command("settings.close")),
                "settings.close"
            ),
        ]
        .align_y(Alignment::Center),
        heading("Run engines on"),
        list,
    ]
    .spacing(s.s3);

    if matches!(saved, DeviceChoice::Cpu { .. }) {
        let draft = app.threads_draft.clone().unwrap_or_else(|| saved.threads().map(|n| n.to_string()).unwrap_or_default());
        let set = threads(&draft).map(|n| choose(saved.id(), n));
        page = page.push(
            row![
                app.label("CPU threads, at most", &ty.ui).color(l.text_secondary),
                text_input("No limit", &draft)
                    .on_input(Message::ThreadsDraft)
                    .on_submit_maybe(set.clone())
                    .size(ty.mono.size)
                    .font(l.font(&ty.mono))
                    .padding(s.s2)
                    .width(s.s8 * 2.0)
                    .style(l.field(set.is_none())),
                app.tip(button(app.label("Set", &ty.ui)).padding([s.s2, s.s4]).style(l.primary()).on_press_maybe(set), "device.use"),
            ]
            .spacing(s.s3)
            .align_y(Alignment::Center),
        );
    }
    if setting.for_this_run() {
        let back = Invocation::new("device.use").arg("device", Value::Text("saved".into()));
        page = page.push(
            row![
                app.label(format!("Until Hadal closes, {} is used instead.", setting.choice().id()), &ty.ui).color(l.warn),
                button(app.label("Use the saved one", &ty.ui)).padding([s.s2, s.s4]).style(l.secondary()).on_press(Message::Run(back)),
            ]
            .spacing(s.s3)
            .align_y(Alignment::Center),
        );
    }
    page = page.push(pen_section(app));
    page = page.push(heading("Engines"));
    for e in app.shell.engines() {
        let (line, warn) = engine_line(&e);
        page = page.push(
            row![
                app.label(e.port, &ty.mono).color(l.text).width(s.s8 * 2.0),
                app.label(line, &ty.ui).color(if warn { l.warn } else { l.text_secondary }),
            ]
            .spacing(s.s3),
        );
    }
    for (port, why) in setting.list_errors() {
        page = page.push(app.label(format!("{port} cannot list its devices: {why}"), &ty.ui).color(l.error));
    }
    // Clicks inside the page must not reach the scrim, which closes it.
    mouse_area(
        container(scrollable(page).width(Length::Fill))
            .id(super::steps::region("settings"))
            .width(s.s8 * 12.0)
            .padding(s.s5)
            .style(l.raised()),
    )
    .on_press(Message::Noop)
    .into()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app_with, click, shows};
    use super::*;
    use abyss_hadal_core::Config;

    #[test]
    fn the_page_saves_the_choice_and_the_next_start_reads_it() {
        let dir = std::env::temp_dir().join(format!("hadal-gui-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = || Config { settings_path: Some(dir.join("settings.toml")), ..Config::default() };
        let mut app = app_with(config());
        // The page asks the engines for their devices, which starts them.
        let mut with_devices = app.shell.engines().into_iter().filter(|e| e.has_devices);
        assert!(with_devices.all(|e| engine_line(&e).0 == "not running; follows the setting when it starts"));
        let _ = app.update(Message::Command("settings.open"));
        assert!(shows(&app, "ignores this setting: it has no choice of device") || app.shell.engines().iter().all(|e| e.has_devices));
        assert!(shows(&app, "CPU threads, at most"), "the CPU is what an unset setting means here");

        let _ = app.update(Message::ThreadsDraft("x".into()));
        assert_eq!(threads("x"), None);
        let _ = app.update(Message::ThreadsDraft("3".into()));
        assert_eq!(click(&mut app, "Set"), 1);
        assert_eq!(app.shell.device().saved().threads(), Some(3));
        assert_eq!(app.threads_draft, None, "the field follows the setting again");
        click(&mut app, "Automatic");
        assert!(!shows(&app, "CPU threads, at most"));

        let again = app_with(config());
        assert_eq!(again.shell.device().saved(), &DeviceChoice::Auto);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_pen_says_it_is_a_beta_and_can_be_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let config = || Config { settings_path: Some(dir.path().join("settings.toml")), ..Config::default() };
        let mut app = app_with(config());
        let _ = app.update(Message::Command("settings.open"));
        assert!(shows(&app, "PEN (BETA)") && shows(&app, super::super::pen::WARNING));
        app.pen.reader = Some(Err(pen_input::Unavailable::System));
        assert!(shows(&app, "On, but pen input is not available on this system yet"));
        // Narrow, so that the reason has to wrap whatever the system's font is.
        assert_eq!(super::super::tests::click_in(&mut app, (420.0, 768.0), "Turn pen off"), 1);
        assert!(!app.shell.pen_input() && shows(&app, "Off"));
        assert!(!app_with(config()).shell.pen_input(), "for good");
        assert_eq!(click(&mut app, "Turn pen on"), 1);
        assert!(app_with(config()).shell.pen_input());
    }

    #[test]
    fn a_choice_for_this_run_is_named_and_can_be_dropped() {
        let mut app = app_with(Config { device: DeviceChoice::Auto, ..Config::default() });
        let _ = app.update(Message::Run(Invocation::new("device.use").arg("device", Value::Text("cpu".into()))));
        let _ = app.update(Message::Command("settings.open"));
        assert!(shows(&app, "Until Hadal closes, cpu is used instead."));
        click(&mut app, "Use the saved one");
        assert!(!app.shell.device().for_this_run());
        let _ = app.update(Message::NavKey("escape"));
        assert!(!app.shell.settings_open());
    }
}
