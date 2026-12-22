// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `harbor` binary on a real folder.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[&str]) -> Dir {
        let d = std::env::temp_dir().join(format!("harbor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"pixels").unwrap();
        }
        Dir(d)
    }
    fn p(&self, f: &str) -> PathBuf {
        self.0.join(f)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn harbor(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_harbor")).args(args).output().unwrap()
}

#[test]
fn command_line() {
    let d = Dir::new("cli", &["a.jpg", "b.jpg"]);
    let (dir, a, b) = (d.0.display().to_string(), d.p("a.jpg").display().to_string(), d.p("b.jpg").display().to_string());
    assert!(harbor(&["rate", "4", &a, &b]).status.success());
    assert!(harbor(&["tag", "final", &b]).status.success());
    let o = harbor(&["find", &dir, "-min-rating", "4", "-tag", "final", "-paths"]);
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim_end(), b);
    let o = harbor(&["show", &b]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("rating  4\ntags    final\n"));

    std::fs::write(d.p("a.jpg.xmp"), "<oops").unwrap();
    let o = harbor(&["find", &dir]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("a.jpg.xmp"));
    assert!(String::from_utf8_lossy(&o.stdout).contains("b.jpg"), "the rest is still listed");
    assert_eq!(harbor(&["find", &dir, "-nope", "x"]).status.code(), Some(2));
    assert_eq!(harbor(&["rate", "4"]).status.code(), Some(2));
}
