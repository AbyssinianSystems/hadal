// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal` as a test runs it.

pub mod apps;

use std::process::Command;

/// `hadal`, which finds the apps' programs.
pub fn hadal() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hadal"));
    c.env("HADAL_APP_DIR", apps::folder());
    c
}
