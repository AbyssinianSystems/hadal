// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal-app-stub`: the stub app as a program of its own (ADR-062). Hadal starts it.

use abyss_hadal_app::{link, program};
use abyss_hadal_stub::{EngineLaunch, StubApp};

/// Copied byte for byte: the adapter reports this file's hash.
const ADAPTER: &[u8] = include_bytes!("../../abyss-hadal-adapter-stub/stub.toml");

fn main() -> std::process::ExitCode {
    let build = abyss_hadal_log::build_line("hadal-app-stub");
    program::main("Stub", env!("CARGO_PKG_VERSION"), &build, |_| {
        let adapter = program::adapter_manifest("hadal-adapter-stub.toml", ADAPTER);
        link(StubApp::new(adapter.map_or_else(EngineLaunch::Off, EngineLaunch::Manifest)))
    })
}
