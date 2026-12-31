// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Other processes, by their id. Only for those that a test started.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Ends a process at once, as a crash would.
pub fn kill(pid: u32) {
    let pid = pid.to_string();
    let mut command = if cfg!(windows) { Command::new("taskkill") } else { Command::new("kill") };
    command.args(if cfg!(windows) { ["/F", "/PID", &pid] } else { ["-s", "KILL", &pid] });
    let status = command.stdout(Stdio::null()).status().expect("the system's kill command");
    assert!(status.success(), "could not kill {pid}");
}

/// Whether a process is there. One that has ended and that nobody has asked about yet is not.
pub fn is_running(pid: u32) -> bool {
    if cfg!(windows) {
        let filter = format!("PID eq {pid}");
        let list = Command::new("tasklist").args(["/NH", "/FO", "CSV", "/FI", &filter]).output().expect("tasklist");
        return String::from_utf8_lossy(&list.stdout).contains(&format!("\"{pid}\""));
    }
    let state = Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().expect("ps");
    let state = String::from_utf8_lossy(&state.stdout).trim().to_string();
    !state.is_empty() && !state.starts_with('Z')
}

/// Waits for `done`, up to `within`.
pub fn wait_until(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + within;
    while !done() {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}
