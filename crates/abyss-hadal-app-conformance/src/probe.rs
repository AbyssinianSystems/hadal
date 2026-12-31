// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `app-probe`: an app that can be told to crash or hang, for the tests of how Hadal copes.

use abyss_hadal_app::{
    App, CommandSpec, Commands, DocId, EngineDocs, ExportTo, ExportType, Images, Kind, ParamKind, ParamSpec, PortEngine, Pyramid, Shown,
    link, program,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
struct Doc {
    level: u8,
    /// The engine crashes for as long as this file is there, and removes it if it is not empty.
    trap: Option<PathBuf>,
    source: PathBuf,
}

struct Probe {
    images: Arc<dyn Images>,
}

/// Whether the file is there. It takes the name off so that one crash is all.
fn springs(trap: &Path) -> bool {
    match std::fs::read(trap) {
        Ok(text) if text.is_empty() => true,
        Ok(_) => std::fs::remove_file(trap).is_ok(),
        Err(_) => false,
    }
}

impl App for Probe {
    type Doc = Doc;

    fn id(&self) -> &'static str {
        "probe"
    }

    fn commands(&self, r: &mut Commands<Doc>) {
        let edit = |id, title| CommandSpec::new(id, title, Kind::Edit).needs_document();
        let file = || ParamSpec::required("file", ParamKind::Path, "A file");
        r.register(edit("probe.up", "Up"), |d, _| {
            d.level += 1;
            Ok(())
        });
        let view = CommandSpec::new("probe.look", "Look", Kind::View).needs_document();
        r.register(view, |d, _| {
            d.level += 100;
            Ok(())
        });
        r.register(edit("probe.crash", "Crash"), |_, _| std::process::abort());
        r.register(edit("probe.hang", "Hang"), |_, _| {
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        // Works once. A new process that is taken to the same state does it again.
        r.register(edit("probe.crash_later", "Crash later").param(file()), |d, a| {
            if std::fs::File::create_new(a.text("file")).is_err() {
                std::process::abort();
            }
            d.level += 50;
            Ok(())
        });
        r.register(edit("probe.crash_if", "Crash if").param(file()), |d, a| {
            if springs(Path::new(a.text("file"))) {
                std::process::abort();
            }
            d.level += 1;
            Ok(())
        });
        let images = self.images.clone();
        r.register(edit("probe.measure", "Measure an image").param(file()), move |d, a| {
            d.level = images.size(Path::new(a.text("file")))?.0 as u8;
            Ok(())
        });
        r.register(edit("probe.trap", "Trap the engine").param(file()), |d, a| {
            d.trap = Some(a.text("file").into());
            d.level += 1;
            Ok(())
        });
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["probe"]
    }

    fn document_type(&self) -> Option<&'static str> {
        Some("probedoc")
    }

    fn exports(&self) -> &'static [ExportType] {
        const TEXT: ExportType = ExportType::new("Text", &["txt"]);
        &[TEXT]
    }

    fn new_doc(&self, source: &Path) -> Doc {
        Doc { source: source.into(), ..Doc::default() }
    }

    fn show(&self, d: &Doc) -> Shown {
        Shown { summary: format!("level={}", d.level), panels: vec![] }
    }

    fn engines(&mut self) -> Vec<Box<dyn PortEngine<Doc>>> {
        vec![Box::new(Levels(vec![]))]
    }
}

/// Shows a document as one grey.
struct Levels(Vec<(DocId, u8)>);

impl PortEngine<Doc> for Levels {
    fn port(&self) -> &'static str {
        "levels"
    }

    fn sync(&mut self, docs: &mut EngineDocs<Doc>) -> Result<(), String> {
        let gone: Vec<_> = docs.iter().filter(|d| !d.state().source.is_file()).map(|d| d.id()).collect();
        for id in &gone {
            docs.refuse(*id);
        }
        if !gone.is_empty() {
            return Err("the file is not there".into());
        }
        if docs.iter().any(|d| d.state().trap.as_ref().is_some_and(|t| springs(t))) {
            std::process::abort();
        }
        self.0 = docs.iter().map(|d| (d.id(), d.state().level)).collect();
        for (id, level) in &self.0 {
            docs.set_pixels(*id, Pyramid::from_rgba8(300, 10, &[*level; 300 * 10 * 4]));
        }
        Ok(())
    }

    fn export(&mut self, doc: DocId, to: &mut ExportTo) -> Result<u64, String> {
        let level = self.0.iter().find(|(id, _)| *id == doc).ok_or("no such document")?.1.to_string();
        std::fs::write(to.path(), &level).map_err(|e| e.to_string())?;
        Ok(level.len() as u64)
    }
}

fn main() -> std::process::ExitCode {
    // With this file next to it, it connects late and then says nothing.
    let slow = std::env::current_exe().unwrap().with_extension("slow");
    let is_slow = slow.exists() && std::env::args().any(|a| a == "--connect");
    if is_slow {
        std::thread::sleep(Duration::from_secs(3));
    }
    program::main("Probe", "1.0.0", "app-probe 1.0.0", |images| {
        if is_slow {
            std::thread::sleep(Duration::from_secs(60));
        }
        link(Probe { images })
    })
}
