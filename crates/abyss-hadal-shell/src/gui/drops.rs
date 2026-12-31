// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Files dropped on the window. One goes into the active document if its app places such files
//! (`abyss_hadal_app::App::place`), or else it opens.

use super::{App, Message};
use iced::{Task, event, window};
use std::path::{Path, PathBuf};

/// Several files come one by one, without a place in the window. Wayland has no such event: iced's window layer
/// lacks it there.
pub(super) fn dropped(event: iced::Event, _status: event::Status, _window: window::Id) -> Option<Message> {
    match event {
        iced::Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
        _ => None,
    }
}

pub(super) fn update(app: &mut App, path: PathBuf) -> Task<Message> {
    // Behind a question it would change what the question is about.
    if app.asks.open() {
        app.status = format!("Answer the question first, then drop {} again", name(&path));
        return Task::none();
    }
    app.run(app.shell.drop_file(&path))
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app_with, history, shows};
    use super::*;
    use abyss_hadal_app::{self as api, CommandSpec, Commands, Kind, ParamKind, ParamSpec, PortEngine};
    use abyss_hadal_core::{Config, Shell, Value};

    /// An app whose documents are the names of the files put in them.
    struct Album;

    impl api::App for Album {
        type Doc = Vec<String>;

        fn id(&self) -> &'static str {
            "album"
        }
        fn commands(&self, r: &mut Commands<Self::Doc>) {
            let path = ParamSpec::required("path", ParamKind::Path, "Picture").kept("name");
            let name = ParamSpec::optional("name", ParamKind::Text, Value::Text(String::new()), "Its name");
            r.register(CommandSpec::new("album.put", "Put", Kind::Edit).needs_document().param(path).param(name), |doc, a| {
                doc.push(a.text("name").into());
                Ok(())
            });
        }
        fn place(&self) -> Option<&'static str> {
            Some("album.put")
        }
        fn file_types(&self) -> &'static [&'static str] {
            &["pic"]
        }
        fn document_type(&self) -> Option<&'static str> {
            Some("album")
        }
        fn new_doc(&self, _: &Path) -> Self::Doc {
            vec![]
        }
        fn engines(&mut self) -> Vec<Box<dyn PortEngine<Self::Doc>>> {
            vec![]
        }
    }

    #[test]
    fn a_dropped_file_goes_into_the_document_or_opens() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config { documents_dir: Some(dir.path().join("state")), journal: true, ..Config::default() };
        let mut app = app_with(config.clone());
        app.shell = Shell::new(config, vec![api::link(Album)]).0;
        let drop_in = |app: &mut App, file: &str| {
            let path = dir.path().join(file);
            std::fs::write(&path, file).unwrap();
            let event = iced::Event::Window(window::Event::FileDropped(path));
            let message = dropped(event, event::Status::Ignored, window::Id::unique()).expect("the window listens for it");
            let _ = app.update(message);
        };
        drop_in(&mut app, "one.pic");
        assert_eq!((app.shell.docs().len(), history(&app).0.len()), (1, 0), "no document takes it, so it opens");
        drop_in(&mut app, "two.PIC");
        assert_eq!((app.shell.docs().len(), history(&app).0.len()), (1, 1), "{}", app.status);
        assert_eq!(app.shell.history().0[0].invocation.args["name"], Value::Text("two".into()));
        drop_in(&mut app, "three.txt");
        assert_eq!((app.shell.docs().len(), history(&app).0.len()), (1, 1), "nothing opens it");
        assert!(app.status.contains("three.txt"), "{}", app.status);
        // While Hadal asks whether to save, a file waits outside.
        let _ = app.update(Message::Command("file.close"));
        assert!(shows(&app, "Save one.pic before closing?"));
        drop_in(&mut app, "four.pic");
        assert_eq!(history(&app).0.len(), 1);
        assert_eq!(app.status, "Answer the question first, then drop four.pic again");
    }
}
