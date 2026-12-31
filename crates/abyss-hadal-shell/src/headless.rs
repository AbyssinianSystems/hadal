// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Headless front end. No window, no GPU.

use abyss_hadal_core::schema::Schema;
use abyss_hadal_core::{Config, recipe};
use abyss_hadal_stub::StubState;
use abyss_hadal_tyrian::Layers;
use std::path::Path;
use std::process::ExitCode;

/// Runs a command file and prints one line per command, then the state of each open document.
pub fn run(config: Config, file: &Path) -> ExitCode {
    let (mut shell, warning) = crate::shell(config);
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
        // App state: the stub's fields, how many layers a Tyrian document has.
        let state = if let Some(s) = d.state_as::<StubState>() {
            format!("invert={} tint={}", s.invert, s.tint.map(|c| c.hex()).unwrap_or_else(|| "none".into()))
        } else if let Some(l) = d.state_as::<Layers>() {
            format!("layers={}", l.entries().len())
        } else {
            // Documents the shell opened have no app.
            "state=()".into()
        };
        println!("doc {} {} ({}): {state} zoom={} pixels={size}", d.id().0, d.name(), d.app(), d.zoom_label(shell.viewport()));
    }
    code
}

/// `hadal check FILE`: checks every command in a command file (`-`: stdin) against the registry
/// without running any: the command set versions it pins, then each command as this build has it
/// (upgraded if the pin is older): the id, and each argument's name and type. Prints one line per
/// problem: `pins: reason`, or `command N: reason` (N from 1, in file order). Bad pins hide the
/// commands' own problems. Exits 0 when every command passes and 1 when any is refused or the file does not parse (that error goes to
/// stderr). Tide's `validate`, `plan` and `build` call this (issue #101), so the line format is
/// read by a program.
///
/// Not checked, because they depend on what is open when the command runs: whether a document
/// is open, a command's own precondition, and values a handler looks up (a panel id, a path
/// that must exist).
pub fn check(config: Config, file: &str) -> ExitCode {
    let src = if file == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map(|_| s).map_err(|e| format!("stdin: {e}"))
    } else {
        std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))
    };
    let file = match src.and_then(|s| recipe::parse(&s).map_err(|e| format!("{file}:\n{e}"))) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let (shell, _) = crate::shell(config);
    let reg = shell.registry();
    let mut refused: Vec<String> =
        reg.check_pins(&file.pins, &file.commands).iter().map(|e| format!("pins: {}", recipe::pin_error(e))).collect();
    if refused.is_empty() {
        let check = |inv| reg.upgrade(&file.pins, inv).and_then(|c| reg.validate(&c).map(|_| ()));
        refused = file.commands.iter().enumerate().filter_map(|(i, c)| Some(format!("command {}: {}", i + 1, check(c).err()?))).collect();
    }
    if refused.is_empty() {
        return ExitCode::SUCCESS;
    }
    println!("{}", refused.join("\n"));
    ExitCode::FAILURE
}

/// `hadal commands --json [--engines]`: the shell's schema for other programs
/// ([`abyss_hadal_core::schema`]). `--engines` starts every engine to report its version.
pub fn list_json(config: Config, engines: bool) -> ExitCode {
    let (shell, _) = crate::shell(config);
    println!("{}", Schema::of(&shell, &abyss_hadal_log::build_id(), engines).to_json());
    ExitCode::SUCCESS
}

/// Prints every command: id, set, kind, shortcut, parameters. Then the header that pins every set at
/// its current version, to paste into a file.
pub fn list(config: Config) -> ExitCode {
    let (shell, _) = crate::shell(config);
    for s in shell.registry().specs() {
        let params: Vec<String> =
            s.params.iter().map(|p| format!("{}: {}{}", p.name, p.kind.name(), if p.default.is_some() { "?" } else { "" })).collect();
        let sc = s.shortcut.as_ref().map(|s| s.to_string()).unwrap_or_default();
        let set = shell.registry().set_of(s.id).map_or("", |s| s.name);
        println!("{:<24} {:<8} {:<5} {:<14} {}", s.id, set, format!("{:?}", s.kind), sc, params.join(", "));
    }
    let pins = shell.registry().sets().map(|s| (s.name.to_string(), s.version)).collect();
    println!("\n# Command sets. A file pins the ones it uses:\n{}", recipe::encode_pins(&pins).trim_end());
    ExitCode::SUCCESS
}
