// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tide` as a process: behaviour the library tests cannot see.

mod common;

use common::{TempDir, stub_file};
use std::io::Read as _;
use std::process::{Command, Stdio};

/// Issue #92: `tide plan | head` closed the pipe and `print!` panicked. A reader that went
/// away is not an error.
#[test]
fn plan_into_a_closed_pipe_exits_quietly() {
    let dir = TempDir::new("cli-pipe");
    std::fs::create_dir_all(dir.0.join("in")).unwrap();
    stub_file(&dir.0.join("in/a.hstb"), 4, 4, 1);
    let workflow = r#"
source "folder" "in" {
  path = "in"
  glob = "*.hstb"
}
build "b" {
  sources = ["source.folder.in"]
  step "stub" "invert" {
    command "stub.invert" {
      version = 1
    }
  }
  post-processor "export" {
    path = "out/${input.stem}.hstb"
  }
}
"#;
    std::fs::write(dir.0.join("w.tide.hcl"), workflow).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tide"))
        .args(["plan", "w.tide.hcl"])
        .current_dir(&dir.0)
        .env("HADAL_STATE_DIR", dir.0.join("state"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run tide");
    // The reader leaves before tide has anything to say.
    drop(child.stdout.take());
    let mut stderr = String::new();
    child.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    let status = child.wait().unwrap();
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(status.success(), "{status}: {stderr}");
}
