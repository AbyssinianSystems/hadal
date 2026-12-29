// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! App 0: the shell 0.1 stub app, behind the [`App`] trait (ADR-003, "Proof").
//!
//! It opens stub files (`.hstb`), keeps the stub port's desired state per document
//! ([`StubState`]: `invert`, `tint`), and gets pixels from the stub engine, out of process
//! ([`engine::StubEngine`]). Its command ids are the 0.1 ones (`stub.invert`, `stub.set_tint`,
//! `stub.clear_tint`), so existing workflow files and recipes still run.
//!
//! It uses only `abyss-hadal-core`'s public API, as an app in its own repo would.

mod engine;

pub use engine::{EngineLaunch, StubEngine};

use abyss_hadal_core::{App, AppCommands, CommandSpec, DocState, Kind, ParamKind, ParamSpec, PortEngine};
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
    fn id(&self) -> &'static str {
        "stub"
    }

    fn commands(&self, r: &mut AppCommands<'_>) {
        r.register(CommandSpec::new("stub.invert", "Invert", Kind::Edit).needs_document().menu("Image").shortcut("Mod+I"), |ctx, _| {
            ctx.edit_active(|s: &mut StubState| {
                s.invert = !s.invert;
                Box::new(|s: &mut StubState| s.invert = !s.invert)
            })
        });
        r.register(
            CommandSpec::new("stub.set_tint", "Set tint", Kind::Edit).needs_document().menu("Image").param(ParamSpec::required(
                "color",
                ParamKind::Color,
                "Tint colour, sRGB RRGGBB, with or without #",
            )),
            |ctx, a| {
                let c = Rgba::parse(a.text("color")).ok_or("bad colour")?;
                ctx.edit_active(move |s: &mut StubState| {
                    let before = s.tint.replace(c);
                    Box::new(move |s: &mut StubState| s.tint = before)
                })
            },
        );
        r.register(CommandSpec::new("stub.clear_tint", "Clear tint", Kind::Edit).needs_document().menu("Image"), |ctx, _| {
            ctx.edit_active(|s: &mut StubState| {
                let before = s.tint.take();
                Box::new(move |s: &mut StubState| s.tint = before)
            })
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

    fn new_doc(&self, _source: &Path) -> Box<dyn DocState> {
        Box::new(StubState::default())
    }

    fn engines(&mut self) -> Vec<Box<dyn PortEngine>> {
        self.launch.take().map(|l| Box::new(StubEngine::new(l)) as Box<dyn PortEngine>).into_iter().collect()
    }
}
