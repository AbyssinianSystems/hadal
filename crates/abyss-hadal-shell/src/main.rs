// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal`: the shell. One binary, two front ends over the same commands.
//!
//! ```text
//! hadal [--open FILE] [--run FILE] [--palette QUERY] [--menu NAME] [--shot PNG] [--bench]   GUI
//! hadal run FILE                                                    headless: run a command file
//! hadal commands                                                    list every command
//! ```
//!
//! The headless paths return before any window or GPU code runs, so they work with no display.
//!
//! Environment: `HADAL_CONFIG_DIR` overrides where the layout file lives; `HADAL_TOKENS` loads a
//! token file from disk instead of the built-in dark set.

mod gui;
mod headless;

use abyss_hadal_core::Config;
use design_tokens::Tokens;
use std::path::PathBuf;
use std::process::ExitCode;

const BUILTIN_TOKENS: &str = include_str!("../../../assets/tokens/dark.toml");

fn config() -> Config {
    let dir = std::env::var_os("HADAL_CONFIG_DIR").map(PathBuf::from).or_else(|| dirs::config_dir().map(|d| d.join("Hadal")));
    Config { layout_path: dir.map(|d| d.join("layout.toml")) }
}

fn tokens() -> Result<Tokens, String> {
    match std::env::var_os("HADAL_TOKENS") {
        Some(p) => Tokens::load(p.as_ref()).map_err(|e| e.to_string()),
        None => Tokens::parse(BUILTIN_TOKENS).map_err(|e| format!("built-in tokens: {e}")),
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  hadal [--open FILE] [--run FILE] [--palette QUERY] [--menu NAME] [--shot PNG] [--bench]\n  hadal run FILE\n  hadal commands"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => match args.get(1) {
            Some(f) if args.len() == 2 => headless::run(config(), f.as_ref()),
            _ => usage(),
        },
        Some("commands") if args.len() == 1 => headless::list(config()),
        Some("-h" | "--help") => {
            let _ = usage();
            ExitCode::SUCCESS
        }
        _ => {
            let mut opts = gui::Options::default();
            let mut it = args.into_iter();
            while let Some(a) = it.next() {
                let mut val = || it.next().ok_or(());
                let r = match a.as_str() {
                    "--open" => val().map(|v| opts.open = Some(v.into())),
                    "--run" => val().map(|v| opts.run = Some(v.into())),
                    "--palette" => val().map(|v| opts.palette = Some(v)),
                    "--shot" => val().map(|v| opts.shot = Some(v.into())),
                    "--menu" => val().map(|v| opts.menu = Some(v)),
                    "--bench" => {
                        opts.bench = true;
                        Ok(())
                    }
                    _ => Err(()),
                };
                if r.is_err() {
                    return usage();
                }
            }
            let tokens = match tokens() {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("hadal: {e}");
                    return ExitCode::FAILURE;
                }
            };
            match gui::run(config(), tokens, opts) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("hadal: {e}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
