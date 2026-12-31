// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The programs of the apps, for the tests in the crate and beside it.

use port_harness::conformance::AdapterBinary;
use std::path::PathBuf;
use std::process::Command;

static STUB: AdapterBinary = AdapterBinary::new("abyss-hadal-stub", "hadal-app-stub", "HADAL_APP_STUB_BIN", env!("CARGO_MANIFEST_DIR"));

/// The folder with every app: the stub, which this builds, and those of `apps.toml`, which
/// `scripts/build-apps` puts beside it.
pub fn folder() -> PathBuf {
    let folder = STUB.path().unwrap().parent().unwrap().to_path_buf();
    // Each app by its name, with its commit.
    let apps = include_str!("../../../../apps.toml").split("\n[").skip(1).map(|app| {
        let rev = app.split_once("rev = \"").unwrap().1.split('"').next().unwrap();
        (app.split(']').next().unwrap(), rev)
    });
    for (name, rev) in apps {
        let program = folder.join(format!("hadal-app-{name}{}", std::env::consts::EXE_SUFFIX));
        let line = Command::new(&program).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        // `dev`: from a checkout, with `--from`.
        let is_right = line.as_ref().is_ok_and(|l| l.contains(&format!("commit {rev},")) || l.contains("commit dev,"));
        assert!(is_right, "{} is not the one that apps.toml names: run scripts/build-apps first ({line:?})", program.display());
    }
    folder
}
