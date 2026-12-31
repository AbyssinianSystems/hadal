// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The questions about unsaved edits (ADR-045): before a document closes or the app quits, and at
//! start after a crash. Every answer runs commands that a script could run; scripts are never asked.
//! Not on the design canvas yet: built from the settings page's panel and the shared buttons.

use super::doctabs::on_tab;
use super::{App, Message};
use abyss_hadal_core::{DocId, Invocation};
use iced::widget::{Space, button, column, container, mouse_area, row};
use iced::{Element, Length, Task};

/// What the user asked for, to do once no unsaved edits stand in its way.
#[derive(Clone, Debug, PartialEq)]
pub enum Goal {
    Close(DocId),
    /// Every document but this one; then as for `Quit`.
    CloseOthers(DocId, Vec<DocId>),
    /// With the documents whose edits the user has let go.
    Quit(Vec<DocId>),
}

#[derive(Clone, Copy, Debug)]
pub enum Msg {
    Save,
    /// Go on without saving.
    Drop,
    Cancel,
    Recover,
    Discard,
    Later,
}

#[derive(Debug, Default)]
pub struct Asks {
    /// The question on screen: about this document, on the way to the goal.
    asking: Option<(DocId, Goal)>,
    /// The user chose to save: the goal waits for the file dialog, then for the save.
    pub waiting: Option<Goal>,
    /// The save job the goal waits for.
    pub job: Option<(u64, Goal)>,
    /// Offer the edits a crash left.
    pub offer: bool,
}

impl Asks {
    /// A question is on screen.
    pub fn open(&self) -> bool {
        self.asking.is_some() || self.offer
    }
}

/// Runs `goal`, or asks about the first document that would lose edits by it.
pub fn leave(app: &mut App, goal: Goal) -> Task<Message> {
    let ask = app.shell.docs().iter().map(|d| d.id()).find(|id| {
        app.shell.unsaved(*id)
            && match &goal {
                Goal::Close(closing) => id == closing,
                Goal::CloseOthers(keep, dropped) => id != keep && !dropped.contains(id),
                Goal::Quit(dropped) => !dropped.contains(id),
            }
    });
    let Some(id) = ask else { return go(app, goal) };
    // The one asked about is the one on screen, and the one `file.save` saves.
    let show = (app.shell.docs().active_id() != ask).then(|| tab_command(app, "doc.select", id)).flatten();
    app.asks.asking = Some((id, goal));
    // A menu is drawn instead of the question, and the window's close button works under one.
    app.menu_open = None;
    app.tab_menu = None;
    show.map_or_else(Task::none, |inv| app.run_now(inv))
}

/// `command` on the tab `id` has now; `None` once it has closed.
fn tab_command(app: &App, command: &str, id: DocId) -> Option<Invocation> {
    app.shell.docs().iter().position(|d| d.id() == id).map(|i| on_tab(command, i))
}

/// Runs `goal` without asking.
fn go(app: &mut App, goal: Goal) -> Task<Message> {
    let inv = match goal {
        Goal::Close(id) => tab_command(app, "doc.close", id),
        Goal::CloseOthers(keep, _) => tab_command(app, "doc.close_others", keep),
        Goal::Quit(_) => Some(Invocation::new("app.quit")),
    };
    inv.map_or_else(Task::none, |inv| app.run_now(inv))
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    let asked = app.asks.asking.take();
    let offered = std::mem::take(&mut app.asks.offer);
    match (m, asked) {
        (Msg::Save, Some((_, goal))) => {
            app.asks.waiting = Some(goal);
            app.command("file.save")
        }
        (Msg::Drop, Some((id, Goal::Quit(mut dropped)))) => {
            dropped.push(id);
            leave(app, Goal::Quit(dropped))
        }
        (Msg::Drop, Some((id, Goal::CloseOthers(keep, mut dropped)))) => {
            dropped.push(id);
            leave(app, Goal::CloseOthers(keep, dropped))
        }
        (Msg::Drop, Some((_, goal @ Goal::Close(_)))) => go(app, goal),
        (Msg::Recover, _) if offered => app.command("doc.recover"),
        (Msg::Discard, _) if offered => app.command("doc.discard_recovery"),
        _ => Task::none(),
    }
}

/// Escape, or a click beside the question: change nothing.
pub fn dismiss(app: &App) -> Msg {
    if app.asks.asking.is_some() { Msg::Cancel } else { Msg::Later }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let s = &l.t.space;
    let line = |t: String| app.label(t, &ty.body).color(l.text_secondary);
    let press = |t: &'static str, m| button(app.label(t, &ty.ui)).padding([s.s2, s.s4]).on_press(Message::Unsaved(m));
    let (title, lines, buttons) = match app.asks.asking.as_ref().and_then(|(id, goal)| Some((app.shell.docs().get(*id)?, goal))) {
        Some((d, goal)) => {
            let (save, about) = match d.file() {
                Some(_) => ("Save", "It has edits that are not in the file yet.".to_string()),
                None => (
                    "Save a copy",
                    format!(
                        "Its edits and undo history are only in this window. A copy keeps them in a Hadal document; {} stays as it is.",
                        d.name()
                    ),
                ),
            };
            let before = if matches!(goal, Goal::Quit(_)) { "quitting" } else { "closing" };
            let drop = if matches!(goal, Goal::Quit(_)) { "Quit without saving" } else { "Close without saving" };
            (
                format!("Save {} before {before}?", d.name()),
                vec![line(about)],
                row![
                    press(save, Msg::Save).style(l.primary()),
                    press(drop, Msg::Drop).style(l.secondary()),
                    Space::new().width(Length::Fill),
                    press("Cancel", Msg::Cancel).style(l.ghost())
                ],
            )
        }
        None => {
            let found = app.shell.recoveries();
            let about = found.iter().map(|r| match &r.problem {
                None => line(r.path.display().to_string()),
                Some(why) => line(format!("{}: {why}", r.path.display())),
            });
            let intro = line("These documents had edits that were not saved:".into());
            (
                "Hadal did not close properly last time".into(),
                std::iter::once(intro).chain(about).collect(),
                row![
                    press("Recover", Msg::Recover).style(l.primary()),
                    press("Discard the edits", Msg::Discard).style(l.secondary()),
                    Space::new().width(Length::Fill),
                    press("Later", Msg::Later).style(l.ghost())
                ],
            )
        }
    };
    let page = column![app.label(title, &ty.title).color(l.text)]
        .extend(lines.into_iter().map(Into::into))
        .push(buttons.spacing(s.s3))
        .spacing(s.s4);
    // Clicks inside must not reach the scrim, which dismisses.
    mouse_area(container(page).width(s.s8 * 12.0).padding(s.s5).style(l.raised())).on_press(Message::Noop).into()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app_with, click, shows};
    use super::*;
    use abyss_hadal_core::{Config, Value};
    use std::path::{Path, PathBuf};

    fn dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("hadal-gui-unsaved-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn config(dir: &Path) -> Config {
        Config { documents_dir: Some(dir.join("state")), journal: true, ..Config::default() }
    }

    fn path(id: &str, p: &Path) -> Invocation {
        Invocation::new(id).arg("path", Value::Text(p.display().to_string()))
    }

    /// Opens `name` with one edit. No adapter runs here, so its engine work is left undone.
    fn edited(app: &mut App, dir: &Path, name: &str) {
        std::fs::write(dir.join(name), b"not read here").unwrap();
        let _ = app.update(Message::Run(path("file.open", &dir.join(name))));
        let _ = app.update(Message::Run(Invocation::new("stub.invert")));
    }

    fn close_window(app: &mut App) {
        let _ = app.update(Message::CloseRequested);
    }

    #[test]
    fn closing_asks_only_when_edits_would_be_lost() {
        let d = dir("close");
        let mut app = app_with(config(&d));
        edited(&mut app, &d, "one.hstb");
        let _ = app.update(Message::Command("file.close"));
        assert!(shows(&app, "Save one.hstb before closing?"));
        let _ = app.update(Message::NavKey("escape"));
        assert!(!app.asks.open() && app.shell.docs().len() == 1);
        let _ = app.update(Message::Command("file.close"));
        assert_eq!(click(&mut app, "Close without saving"), 1);
        assert!(app.shell.docs().is_empty());
        // Undone back to the file: nothing to lose.
        edited(&mut app, &d, "one.hstb");
        let _ = app.update(Message::Command("history.undo"));
        let _ = app.update(Message::Command("file.close"));
        assert!(!app.asks.open() && app.shell.docs().is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn quitting_asks_about_each_document_and_cancel_keeps_them_all() {
        let d = dir("quit");
        let mut app = app_with(config(&d));
        edited(&mut app, &d, "one.hstb");
        edited(&mut app, &d, "two.hstb");
        close_window(&mut app);
        assert_eq!((shows(&app, "Save one.hstb before quitting?"), app.shell.active_doc().unwrap().name()), (true, "one.hstb"));
        click(&mut app, "Quit without saving");
        assert!(shows(&app, "Save two.hstb before quitting?"));
        click(&mut app, "Cancel");
        assert_eq!((app.shell.docs().len(), app.shell.quit_requested()), (2, false));
        close_window(&mut app);
        click(&mut app, "Quit without saving");
        click(&mut app, "Quit without saving");
        assert!(app.shell.quit_requested());
        drop(app);
        assert!(app_with(config(&d)).shell.recoveries().is_empty(), "let go on purpose");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The window's close button works under an open menu, which would be drawn instead of the question.
    #[test]
    fn a_question_closes_the_menu_it_would_be_hidden_behind() {
        let d = dir("menu");
        let mut app = app_with(config(&d));
        edited(&mut app, &d, "one.hstb");
        let tab = super::super::doctabs::Menu { doc: app.shell.docs().active_id().unwrap(), at: iced::Point::ORIGIN };
        for open in [Message::MenuToggle(0), Message::TabMenu(tab)] {
            let _ = app.update(open);
            close_window(&mut app);
            assert!(shows(&app, "Save one.hstb before quitting?"));
            click(&mut app, "Cancel");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// Saving on the way out finishes what the user asked for, and only if it worked.
    #[test]
    fn a_save_goes_on_to_close_once_it_has_finished() {
        let d = dir("save");
        let mut app = app_with(config(&d));
        edited(&mut app, &d, "one.hstb");
        let saved = |app: &mut App, to: &Path| {
            let _ = app.update(Message::Command("file.close"));
            click(app, "Save a copy");
            assert!(app.asks.waiting.is_some(), "the file dialog is up");
            // The dialog's answer, with the save it starts run here instead of on a thread.
            let (r, jobs) = app.shell.submit(&path("file.save_as", to));
            r.unwrap();
            let job = jobs.into_iter().find(|j| j.is_save()).unwrap();
            app.asks.job = Some((7, app.asks.waiting.take().unwrap()));
            let _ = app.update(Message::Done(7, job.run()));
        };
        let _ = app.update(Message::Command("file.close"));
        click(&mut app, "Save a copy");
        let _ = app.update(Message::PathChosen("file.save_as", None));
        assert_eq!((app.asks.waiting.clone(), app.shell.docs().len()), (None, 1), "no file chosen: nothing closes");

        std::fs::create_dir(d.join("taken.hstubdoc")).unwrap();
        saved(&mut app, &d.join("taken.hstubdoc"));
        assert!(app.status_error && app.shell.docs().len() == 1, "a failed save closes nothing");
        saved(&mut app, &d.join("kept.hstubdoc"));
        assert!(app.shell.docs().is_empty() && d.join("kept.hstubdoc").is_file(), "{}", app.status);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_start_after_a_crash_offers_the_edits() {
        let d = dir("crash");
        let mut app = app_with(config(&d));
        edited(&mut app, &d, "one.hstb");
        assert!(!app.asks.open());
        drop(app); // Not quit: as a crash leaves it.
        let mut app = app_with(config(&d));
        assert!(shows(&app, "Hadal did not close properly last time"));
        click(&mut app, "Later");
        assert_eq!((app.asks.open(), app.shell.recoveries().len()), (false, 1), "still there, from the File menu");
        drop(app);
        let mut app = app_with(config(&d));
        click(&mut app, "Recover");
        assert_eq!(app.shell.history().0.len(), 1, "{}", app.status);
        assert!(!app.asks.open());
        drop(app);
        let mut app = app_with(config(&d));
        click(&mut app, "Discard the edits");
        assert!(app.shell.recoveries().is_empty());
        drop(app);
        let headless = crate::shell(Config { journal: false, ..config(&d) }).0;
        assert!(headless.recoveries().is_empty());
        let _ = std::fs::remove_dir_all(d);
    }
}
