// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! App 0: the shell 0.1 stub app, behind the [`App`] trait (ADR-062).
//!
//! It opens stub files (`.hstb`), keeps the stub port's desired state per document
//! ([`StubState`]: `invert`, `tint`), and gets pixels from the stub engine, out of process
//! ([`engine::StubEngine`]). Its command ids are the 0.1 ones (`stub.invert`, `stub.set_tint`,
//! `stub.clear_tint`), so existing workflow files and recipes still run.
//!
//! It uses `abyss-hadal-app` and not `abyss-hadal-core`, as an app in its own repo would.

mod engine;

pub use engine::{EngineLaunch, StubEngine};

use abyss_hadal_app::{App, CommandSpec, Commands, Kind, ParamKind, ParamSpec, PortEngine};
use design_tokens::Rgba;
use std::path::Path;

/// Stub file extension.
pub const STUB_EXT: &str = "hstb";

/// Extension of a saved stub document: a stub file with its edits.
pub const STUB_DOC_EXT: &str = "hstubdoc";

/// The stub port's desired state (`design-engine-ports.md` 3.13): the stub app's document state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StubState {
    pub invert: bool,
    pub tint: Option<Rgba>,
}

/// The stub app. Its engine starts on the first stub file, as `launch` says.
pub struct StubApp {
    launch: Option<EngineLaunch>,
}

impl StubApp {
    pub fn new(launch: EngineLaunch) -> StubApp {
        StubApp { launch: Some(launch) }
    }
}

impl App for StubApp {
    type Doc = StubState;

    fn id(&self) -> &'static str {
        "stub"
    }

    fn commands(&self, r: &mut Commands<StubState>) {
        let edit = |id, title| CommandSpec::new(id, title, Kind::Edit).needs_document().menu("Image");
        r.register(edit("stub.invert", "Invert").shortcut("Mod+I"), |s, _| {
            s.invert = !s.invert;
            Ok(())
        });
        let color = ParamSpec::required("color", ParamKind::Color, "Tint colour, sRGB RRGGBB, with or without #");
        r.register(edit("stub.set_tint", "Set tint").param(color), |s, a| {
            s.tint = Some(Rgba::parse(a.text("color")).ok_or("bad colour")?);
            Ok(())
        });
        r.register(edit("stub.clear_tint", "Clear tint"), |s, _| {
            s.tint = None;
            Ok(())
        });
    }

    fn file_types(&self) -> &'static [&'static str] {
        &[STUB_EXT]
    }

    fn document_type(&self) -> Option<&'static str> {
        Some(STUB_DOC_EXT)
    }

    fn export_type(&self) -> Option<&'static str> {
        Some(STUB_EXT)
    }

    fn new_doc(&self, _source: &Path) -> StubState {
        StubState::default()
    }

    fn engines(&mut self) -> Vec<Box<dyn PortEngine<StubState>>> {
        self.launch.take().map(|l| Box::new(StubEngine::new(l)) as Box<dyn PortEngine<StubState>>).into_iter().collect()
    }
}
