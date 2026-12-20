// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Headless front end. No window, no GPU.

use abyss_hadal_core::{Config, Shell};
use abyss_hadal_stub::StubState;
use std::path::Path;
use std::process::ExitCode;

/// Runs a command file and prints one line per command, then the state of each open document.
pub fn run(config: Config, file: &Path) -> ExitCode {
    let (mut shell, warning) = Shell::new(config, crate::apps());
    if let Some(w) = warning {
        tracing::warn!("{w}");
    }
    let result = shell.run_file(file);
    let code = match &result {
        Ok(log) => {
            println!("{}", log.join("\n"));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    };
    for d in shell.docs().iter() {
        let size = d.image().map(|i| format!("{}x{}", i.pyramid.width, i.pyramid.height)).unwrap_or_else(|| "none".into());
        // App state: the stub's fields, any other app's debug form.
        let state = match d.state_as::<StubState>() {
            Some(s) => format!("invert={} tint={}", s.invert, s.tint.map(|c| c.hex()).unwrap_or_else(|| "none".into())),
            None => format!("state={:?}", d.state()),
        };
        println!("doc {} {} ({}): {state} zoom={} pixels={size}", d.id().0, d.name(), d.app(), d.zoom_label(shell.viewport()));
    }
    code
}

/// Prints every command: id, version, kind, shortcut, parameters.
pub fn list(config: Config) -> ExitCode {
    let (shell, _) = Shell::new(config, crate::apps());
    for s in shell.registry().specs() {
        let params: Vec<String> =
            s.params.iter().map(|p| format!("{}: {}{}", p.name, p.kind.name(), if p.default.is_some() { "?" } else { "" })).collect();
        let sc = s.shortcut.as_ref().map(|s| s.to_string()).unwrap_or_default();
        println!("{:<24} v{}  {:<5} {:<14} {}", s.id, s.version, format!("{:?}", s.kind), sc, params.join(", "));
    }
    ExitCode::SUCCESS
}
