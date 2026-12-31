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

use abyss_hadal_app::panel::{Button, Control, Fill, Role, Shows};
use abyss_hadal_app::{App, CommandSpec, Commands, ExportType, Invocation, Kind, Panel, ParamKind, ParamSpec, PortEngine, Shown};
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

    fn exports(&self) -> &'static [ExportType] {
        const STUB: ExportType = ExportType::new("Stub", &[STUB_EXT]);
        &[STUB]
    }

    fn new_doc(&self, _source: &Path) -> StubState {
        StubState::default()
    }

    fn show(&self, s: &StubState) -> Shown {
        let on_off = if s.invert { "on" } else { "off" };
        let tint = s.tint.map(|c| c.hex());
        let named = tint.as_deref().unwrap_or("none");
        let summary = format!("invert={} tint={named}", s.invert);
        let clear = Button::new("Clear", Invocation::new("stub.clear_tint")).on(tint.is_some());
        let canvas = vec![
            Control::text("State", Role::Values, format!("invert {on_off}   tint {named}")),
            Control::text("Why", Role::Note, "No pixels: stub file. Open a PNG, or run doc.new_test."),
        ];
        let properties = vec![
            Control::text("Invert title", Role::Heading, "Invert"),
            Control::buttons("Invert", vec![Button::new(format!("Invert: {on_off}"), Invocation::new("stub.invert"))]),
            Control::text("Tint title", Role::Heading, "Tint"),
            Control::new(
                "Tint",
                Shows::Colour {
                    value: tint,
                    start: "#FF8800".into(),
                    fill: Fill::new(Invocation::new("stub.set_tint"), "color"),
                    clear: Some(clear),
                },
            ),
        ];
        Shown { summary, panels: vec![Panel::new(Panel::CANVAS, canvas), Panel::new(Panel::PROPERTIES, properties)] }
    }

    fn engines(&mut self) -> Vec<Box<dyn PortEngine<StubState>>> {
        self.launch.take().map(|l| Box::new(StubEngine::new(l)) as Box<dyn PortEngine<StubState>>).into_iter().collect()
    }
}
