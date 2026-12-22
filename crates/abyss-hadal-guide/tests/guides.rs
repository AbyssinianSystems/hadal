// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The guides in `docs/guide`, run headless: a change to a command that breaks one fails here.

#[path = "../../abyss-hadal-tide/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::{Command, Output};

fn check(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hadal-guide")).arg("check").arg(dir).env("HADAL_BIN", common::hadal()).output().unwrap()
}

#[test]
fn every_guide_runs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide");
    let o = check(&dir);
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success(), "{err}");
    // An empty run must not pass.
    assert!(out.contains("ok   first-edit") && out.contains("ok   command-palette"), "{out}");
}

#[test]
fn a_broken_guide_fails_and_is_named() {
    let dir = common::TempDir::new("guides");
    let write = |name: &str, text: &str| std::fs::write(dir.0.join(name), text).unwrap();
    let header = "```hadal-guide\nhadal {\n  required_commands {\n    hadal = 1\n  }\n}\n```\n";
    write("SUMMARY.md", "- [Bad](bad.md)\n- [Gone](gone.md)\n");
    write("bad.md", &format!("# Undo nothing\n{header}```hadal-step\ncommand \"history.undo\" {{}}\n```\n"));
    write("extra.md", "# Not listed\n");
    let err = |o: Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let e = err(check(&dir.0));
    assert!(e.contains("does not list extra.md") && e.contains("lists gone.md"), "{e}");

    write("SUMMARY.md", "- [Bad](bad.md)\n- [Extra](extra.md)\n");
    let o = check(&dir.0);
    assert_eq!(o.status.code(), Some(1));
    let e = err(o);
    assert!(e.starts_with("bad.md: ") && e.contains("history.undo"), "{e}");
}
