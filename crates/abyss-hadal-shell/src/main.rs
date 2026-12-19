// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal`: the shell. One binary, two front ends over the same commands.
//!
//! ```text
//! hadal [--open FILE] [--run FILE] [--palette QUERY] [--menu NAME] [--shot PNG] [--bench]   GUI
//! hadal run FILE                                                    headless: run a command file
//! hadal serve [NAME]                                                headless: run commands sent over local IPC
//! hadal send [--to NAME] FILE                                       send a command file (`-`: stdin) to `hadal serve`
//! hadal commands                                                    list every command
//! ```
//!
//! The headless paths return before any window or GPU code runs, so they work with no display.
//!
//! Environment: `HADAL_CONFIG_DIR` overrides where the layout file lives; `HADAL_TOKENS` loads a
//! token file from disk instead of the built-in dark set; `HADAL_ADAPTER_DIR` is where the stub
//! adapter binary (`hadal-adapter-stub`) lives, by default next to `hadal`.

mod gui;
mod headless;
mod ipc;

use abyss_hadal_core::{Config, EngineLaunch};
use design_tokens::Tokens;
use std::path::PathBuf;
use std::process::ExitCode;

const BUILTIN_TOKENS: &str = include_str!("../../../assets/tokens/dark.toml");

/// The stub adapter's manifest, copied byte for byte next to the adapter binary: the adapter
/// reports this file's hash in its handshake and the supervisor checks it.
const STUB_MANIFEST: &[u8] = include_bytes!("../../abyss-hadal-adapter-stub/stub.toml");
const STUB_MANIFEST_NAME: &str = "hadal-adapter-stub.toml";

fn config() -> Config {
    let dir = std::env::var_os("HADAL_CONFIG_DIR").map(PathBuf::from).or_else(|| dirs::config_dir().map(|d| d.join("Hadal")));
    Config { layout_path: dir.map(|d| d.join("layout.toml")), engine: engine() }
}

/// Out-of-process stub engine from the adapter folder. Problems are reported when a stub file
/// is opened, not at start, so the shell runs without an adapter for everything else.
fn engine() -> EngineLaunch {
    let dir = match std::env::var_os("HADAL_ADAPTER_DIR") {
        Some(d) => PathBuf::from(d),
        None => match std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) {
            Some(d) => d,
            None => return EngineLaunch::Off,
        },
    };
    let manifest = dir.join(STUB_MANIFEST_NAME);
    if std::fs::read(&manifest).ok().as_deref() != Some(STUB_MANIFEST)
        && let Err(e) = std::fs::write(&manifest, STUB_MANIFEST)
    {
        eprintln!("warning: cannot write {}: {e}; stub files will not open", manifest.display());
        return EngineLaunch::Off;
    }
    EngineLaunch::Manifest(manifest)
}

fn tokens() -> Result<Tokens, String> {
    match std::env::var_os("HADAL_TOKENS") {
        Some(p) => Tokens::load(p.as_ref()).map_err(|e| e.to_string()),
        None => Tokens::parse(BUILTIN_TOKENS).map_err(|e| format!("built-in tokens: {e}")),
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  hadal [--open FILE] [--run FILE] [--palette QUERY] [--menu NAME] [--shot PNG] [--bench] [--components]\n  hadal run FILE\n  hadal serve [NAME]\n  hadal send [--to NAME] FILE\n  hadal commands"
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
        Some("serve") => match &args[1..] {
            [] => ipc::serve(config(), ipc::DEFAULT_NAME),
            [n] => ipc::serve(config(), n),
            _ => usage(),
        },
        Some("send") => match &args[1..] {
            [f] => ipc::send(ipc::DEFAULT_NAME, f),
            [to, n, f] if to == "--to" => ipc::send(n, f),
            _ => usage(),
        },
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
                    "--components" => {
                        opts.components = true;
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
