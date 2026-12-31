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
    for app in ["abyss-hadal-app", "abyss-hadal-stub"] {
        let all = built_from(app);
        assert!(all[0] == app && all.iter().any(|p| p == "command-registry"), "{app}: {all:?}");
        assert!(!all.iter().any(|p| p == "abyss-hadal-core"), "{app} depends on the shell core");
    }
    assert!(built_from("abyss-hadal-shell").iter().any(|p| p == "abyss-hadal-core"), "the check can see it");
}

/// Apps are programs that Hadal finds, so nothing in Hadal can be written for one of them (ADR-062).
#[test]
fn hadal_is_built_without_any_app() {
    let shell = built_from("abyss-hadal-shell");
    for app in ["abyss-hadal-stub", "abyss-hadal-tyrian"] {
        assert!(!shell.iter().any(|p| p == app), "the shell depends on {app}");
    }
}
