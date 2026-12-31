// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! ADR-062: an app does without Hadal's own core, so that it can become a program of its own.

use std::process::Command;

/// The packages that `package` is built from, itself included.
fn built_from(package: &str) -> Vec<String> {
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo.args(["tree", "--offline", "--locked", "--edges", "normal,build", "--prefix", "none", "--format", "{p}", "--package", package]);
    let out = cargo.current_dir(env!("CARGO_MANIFEST_DIR")).output().expect("cargo runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().lines().filter_map(|l| Some(l.split_whitespace().next()?.to_string())).collect()
}

#[test]
fn no_app_depends_on_the_shell_core() {
    for app in ["abyss-hadal-app", "abyss-hadal-stub", "abyss-hadal-tyrian"] {
        let all = built_from(app);
        assert!(all[0] == app && all.iter().any(|p| p == "command-registry"), "{app}: {all:?}");
        assert!(!all.iter().any(|p| p == "abyss-hadal-core"), "{app} depends on the shell core");
    }
    assert!(built_from("abyss-hadal-shell").iter().any(|p| p == "abyss-hadal-core"), "the check can see it");
}

/// Only `abyss-hadal-apps` names the apps, so nothing in the shell can be written for one of them (#309).
#[test]
fn the_shell_depends_on_no_app_directly() {
    let shell = include_str!("../../abyss-hadal-shell/Cargo.toml");
    assert!(shell.contains("\nabyss-hadal-apps."), "the check can see dependencies");
    for app in ["abyss-hadal-stub", "abyss-hadal-tyrian"] {
        assert!(!shell.contains(app), "the shell depends on {app}");
    }
}
