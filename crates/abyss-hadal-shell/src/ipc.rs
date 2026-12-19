// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Headless local IPC front end: `hadal serve` runs commands sent over a local socket; `hadal
//! send` is a small client. The wire format is in `abyss_hadal_core::ipc`.
//!
//! One connection is served at a time; requests on it run in order. Relative paths in a request
//! resolve against the client's folder. `app.quit` ends the server after its response.

use abyss_hadal_core::ipc::{self, Client};
use abyss_hadal_core::{Config, Shell};
use interprocess::local_socket::{ListenerOptions, prelude::*};
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::process::ExitCode;

pub use ipc::DEFAULT_NAME;

/// `hadal serve [NAME]`: serves until `app.quit`.
pub fn serve(config: Config, socket: &str) -> ExitCode {
    let (mut shell, warning) = Shell::new(config);
    if let Some(w) = warning {
        eprintln!("warning: {w}");
    }
    let listener = match ipc::name(socket).and_then(|n| ListenerOptions::new().name(n).create_sync()) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {socket:?}: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Clients wait for this line before connecting.
    println!("listening on {socket}");
    let _ = std::io::stdout().flush();
    for conn in listener.incoming() {
        let conn = match conn {
            Ok(c) => c,
            Err(e) => {
                eprintln!("accept: {e}");
                continue;
            }
        };
        let mut reader = BufReader::new(&conn);
        loop {
            let request = match ipc::read_message(&mut reader) {
                Ok(Some(r)) => r,
                Ok(None) => break,
                Err(e) => {
                    eprintln!("read: {e}");
                    break;
                }
            };
            let (base, text) = ipc::split_request(request);
            let response: Vec<String> = match shell.run_text(&text, base.as_deref()) {
                Ok(log) => std::iter::once("ok".to_string()).chain(log).collect(),
                Err(e) => vec!["error".into(), e],
            };
            if let Err(e) = ipc::write_message(&mut &conn, &response) {
                eprintln!("write: {e}");
                break;
            }
            if shell.ws.quit_requested {
                return ExitCode::SUCCESS;
            }
        }
    }
    ExitCode::SUCCESS
}

/// `hadal send [--to NAME] FILE`: sends a command file (`-` for stdin) and prints the response.
/// Exits non-zero if the server reports an error.
pub fn send(socket: &str, file: &str) -> ExitCode {
    let text = if file == "-" {
        let mut s = String::new();
        if let Err(e) = std::io::stdin().read_to_string(&mut s) {
            eprintln!("stdin: {e}");
            return ExitCode::FAILURE;
        }
        s
    } else {
        match std::fs::read_to_string(file) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{file}: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    // Relative paths resolve against the file's folder, as with `hadal run`; stdin uses the
    // current folder.
    let dir = match file {
        "-" => std::env::current_dir().ok(),
        f => std::path::absolute(f).ok().and_then(|p| p.parent().map(Path::to_path_buf)),
    };
    match Client::connect(socket).and_then(|mut c| c.request(dir.as_deref(), &text)) {
        Ok((ok, lines)) => {
            for l in &lines {
                if ok { println!("{l}") } else { eprintln!("{l}") }
            }
            if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
        Err(e) => {
            eprintln!("{socket}: {e}");
            ExitCode::FAILURE
        }
    }
}
