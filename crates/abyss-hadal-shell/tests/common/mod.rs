// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal` as a test runs it.

use port_harness::conformance::AdapterBinary;
use std::process::Command;

static STUB: AdapterBinary = AdapterBinary::new("abyss-hadal-stub", "hadal-app-stub", "HADAL_APP_STUB_BIN", env!("CARGO_MANIFEST_DIR"));

/// `hadal`, which finds the stub app's program.
pub fn hadal() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hadal"));
    c.env("HADAL_APP_DIR", STUB.path().unwrap().parent().unwrap());
    c
}
