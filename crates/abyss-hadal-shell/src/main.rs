// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal`: the shell. One binary, two front ends over the same commands.
//!
//! ```text
//! hadal [--open FILE] [--run FILE] [--palette QUERY] [--menu NAME] [--shot PNG] [--bench] [--bench-paint]   GUI
//! hadal --gallery DIR                                               GUI: save an image of each section of the component sheet, then exit
//! hadal --steps FILE --out DIR                                      GUI: run a step file, save a screenshot after each step, exit
//! hadal run FILE                                                    headless: run a command file
//! hadal serve [NAME] [--exit-on-stdin-eof]                                              headless: run commands sent over local IPC
//! hadal send [--to NAME] FILE                                       send a command file (`-`: stdin) to `hadal serve`
//! hadal check FILE                                                  check a command file (`-`: stdin) without running it
//! hadal commands                                                    list every command
//! hadal commands --json [--engines]                                 the same as JSON, with the build, the apps and (--engines: starts them) engine versions
//! hadal fonts list|show|find|check ...                              headless: fonts from the project, the library and the OS
//! hadal paths                                                       print the config, state, log and cache folders
//! hadal --version                                                   print the version and commit of this build
//! ```
//!
//! The headless paths return before any window or GPU code runs, so they work with no display.
//!
//! Environment: `HADAL_CONFIG_DIR`, `HADAL_STATE_DIR` and `HADAL_CACHE_DIR` override the folders
//! (`abyss_hadal_log::Paths`; `hadal paths` prints them); `HADAL_LOG` (else `RUST_LOG`) sets the
//! log filter; `HADAL_TOKENS` loads a token file from disk instead of the built-in dark set;
//! `HADAL_TRACE` names a file for a timeline of a GUI run (Chrome trace JSON, ADR-030);
//! `HADAL_ADAPTER_DIR` is where the adapter binaries (`hadal-adapter-stub`,
//! `hadal-adapter-image`, `hadal-adapter-raster`) live, by default next to `hadal`.
//!
//! Diagnostics go through `tracing` to stderr (warnings and up by default, plus `hadal serve`'s
//! stop line, ADR-013) and to a daily log
//! file under the state folder (ADR-004). Command output and usage text stay plain stdout and
//! stderr.

mod fonts;
mod gui;
mod headless;
mod ipc;
mod stage;

use abyss_hadal_app::link;
use abyss_hadal_core::{Config, DeviceChoice, Link, Shell, steps};
use abyss_hadal_log::Paths;
use abyss_hadal_port_image_host::ImageHost;
use abyss_hadal_stub::StubApp;
use abyss_hadal_tyrian::Tyrian;
use design_tokens::Tokens;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

const BUILTIN_TOKENS: &str = include_str!("../../../assets/tokens/dark.toml");

/// The adapters' manifests, copied byte for byte next to the adapter binaries: an adapter reports
/// this file's hash in its handshake and the supervisor checks it.
const STUB_MANIFEST: &[u8] = include_bytes!("../../abyss-hadal-adapter-stub/stub.toml");
const STUB_MANIFEST_NAME: &str = "hadal-adapter-stub.toml";
const IMAGE_MANIFEST: &[u8] = include_bytes!("../../abyss-hadal-adapter-image/image.toml");
const IMAGE_MANIFEST_NAME: &str = "hadal-adapter-image.toml";
const RASTER_MANIFEST: &[u8] = include_bytes!("../../abyss-hadal-adapter-raster/raster.toml");
const RASTER_MANIFEST_NAME: &str = "hadal-adapter-raster.toml";

fn config(paths: &Paths) -> Config {
    Config {
        layout_path: paths.layout_file(),
        settings_path: paths.settings_file(),
        device: DeviceChoice::CPU,
        queue_dir: paths.queue_dir(),
        fonts_dir: paths.fonts_dir(),
        documents_dir: paths.documents_dir(),
        journal: false,
        // `shell` gives it the one the apps have.
        images: None,
        frames: None,
    }
}

/// The shell with every app of the suite. They share one image adapter with it.
fn shell(config: Config) -> (Shell, Option<String>) {
    let images = Arc::new(images());
    Shell::new(Config { images: Some(images.clone()), ..config }, apps(images))
}

/// Every app the suite links, in link order (ADR-062). App 0 is the stub.
fn apps(images: Arc<ImageHost>) -> Vec<Arc<dyn Link>> {
    let stub = match adapter_manifest(STUB_MANIFEST_NAME, STUB_MANIFEST) {
        Ok(manifest) => abyss_hadal_stub::EngineLaunch::Manifest(manifest),
        Err(why) => abyss_hadal_stub::EngineLaunch::Off(why),
    };
    let raster = match adapter_manifest(RASTER_MANIFEST_NAME, RASTER_MANIFEST) {
        Ok(manifest) => abyss_hadal_tyrian::EngineLaunch::Manifest(manifest),
        Err(why) => abyss_hadal_tyrian::EngineLaunch::Off(why),
    };
    vec![link(StubApp::new(stub)), link(Tyrian::new(raster, images))]
}

/// The image codec port, for the apps and for `file.open` on image files none of them claims.
fn images() -> ImageHost {
    match adapter_manifest(IMAGE_MANIFEST_NAME, IMAGE_MANIFEST) {
        Ok(manifest) => ImageHost::from_manifest(manifest),
        Err(why) => ImageHost::new(move || Err(why.clone())),
    }
}

/// Puts an adapter's manifest in the adapter folder and returns its path. Problems are reported
/// when a file needs the engine, not at start, so the shell runs without an adapter for
/// everything else.
fn adapter_manifest(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = match std::env::var_os("HADAL_ADAPTER_DIR") {
        Some(d) => PathBuf::from(d),
        None => std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(PathBuf::from))
            .ok_or("cannot find the hadal binary's folder; set HADAL_ADAPTER_DIR")?,
    };
    let manifest = dir.join(name);
    if std::fs::read(&manifest).ok().as_deref() != Some(bytes)
        && let Err(e) = std::fs::write(&manifest, bytes)
    {
        let why = format!("cannot write the adapter manifest {}: {e}", manifest.display());
        tracing::warn!("{why}; files that need this adapter will not open");
        return Err(why);
    }
    Ok(manifest)
}

fn tokens() -> Result<Tokens, String> {
    match std::env::var_os("HADAL_TOKENS") {
        Some(p) => Tokens::load(p.as_ref()).map_err(|e| e.to_string()),
        None => Tokens::parse(BUILTIN_TOKENS).map_err(|e| format!("built-in tokens: {e}")),
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  hadal [--open FILE] [--run FILE] [--palette QUERY] [--menu NAME] [--shot PNG] [--bench] [--bench-paint] [--components] [--gallery DIR]\n  hadal --steps FILE --out DIR\n  hadal run FILE\n  hadal serve [NAME] [--exit-on-stdin-eof]\n  hadal send [--to NAME] FILE\n  hadal check FILE\n  hadal commands [--json [--engines]]\n  hadal fonts list [--project DIR]\n  hadal fonts show FAMILY [--project DIR]\n  hadal fonts find FAMILY [--weight N] [--style STYLE] [--width WIDTH] [--project DIR]\n  hadal fonts check FILE\n  hadal paths\n  hadal --version"
    );
    ExitCode::from(2)
}

/// Whether these arguments open the window (or fail as bad GUI flags): no subcommand.
fn starts_gui(args: &[String]) -> bool {
    args.first().is_none_or(|a| a.starts_with("--") && a != "--help")
}

/// `hadal --steps FILE --out DIR` (ADR-037). Everything that can be refused without a window is.
fn capture_steps(file: &Path, out: &Path) -> Result<(), String> {
    let src = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let parsed = steps::parse(&src)?;
    let steps = parsed.current(shell(Config::default()).0.registry())?;
    let tokens = tokens()?;
    let base = file.parent().unwrap_or(Path::new(""));
    let files: Vec<PathBuf> = parsed.files.iter().map(|f| base.join(f)).collect();
    // Before `_log`, so the log file is closed when the folders go.
    let stage = stage::Stage::set(&files)?;
    let plan = gui::steps::Plan::new(steps, stage.project.clone(), out.to_path_buf())?;
    std::fs::create_dir_all(out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    let paths = stage.paths();
    let (extras, frames) = gui::frames::watch();
    let _log = abyss_hadal_log::init_with("hadal", &paths, extras);
    let opts = gui::Options { steps: Some(plan.clone()), ..Default::default() };
    gui::run(Config { frames: Some(frames), device: DeviceChoice::Auto, ..config(&paths) }, tokens, opts)?;
    plan.outcome()
}

fn main() -> ExitCode {
    let paths = Paths::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == "paths" {
        // Before logging starts, so printing the folders never creates or writes to them.
        println!("{}", paths.report());
        return ExitCode::SUCCESS;
    }
    if abyss_hadal_log::wants_version(&args) {
        println!("{}", abyss_hadal_log::build_line("hadal"));
        return ExitCode::SUCCESS;
    }
    if let [flag, file, out_flag, out] = args.as_slice()
        && flag == "--steps"
        && out_flag == "--out"
    {
        return match capture_steps(file.as_ref(), out.as_ref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{file}: {e}");
                ExitCode::FAILURE
            }
        };
    }
    // Held until main returns: dropping it flushes the log file.
    let (_log, frames) = if starts_gui(&args) {
        let (extras, frames) = gui::frames::watch();
        (abyss_hadal_log::init_with("hadal", &paths, extras), Some(frames))
    } else {
        (abyss_hadal_log::init("hadal", &paths), None)
    };
    let config = || config(&paths);
    match args.first().map(String::as_str) {
        Some("run") => match args.get(1) {
            Some(f) if args.len() == 2 => headless::run(config(), f.as_ref()),
            _ => usage(),
        },
        Some("check") => match args.get(1) {
            Some(f) if args.len() == 2 => headless::check(config(), f),
            _ => usage(),
        },
        Some("commands") => match args[1..].iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            [] => headless::list(config()),
            ["--json"] => headless::list_json(config(), false),
            ["--json", "--engines"] => headless::list_json(config(), true),
            _ => usage(),
        },
        Some("fonts") => fonts::run(paths.fonts_dir(), &args[1..]).unwrap_or_else(usage),
        Some("serve") => {
            // `--exit-on-stdin-eof`: stop when stdin closes, so a parent that holds the pipe
            // takes the server down with it, even if it is killed.
            let eof = args[1..].iter().any(|a| a == "--exit-on-stdin-eof");
            let rest: Vec<&String> = args[1..].iter().filter(|a| *a != "--exit-on-stdin-eof").collect();
            match rest.as_slice() {
                [] => ipc::serve(config(), ipc::DEFAULT_NAME, eof),
                [n] => ipc::serve(config(), n, eof),
                _ => usage(),
            }
        }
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
                    "--gallery" => val().map(|v| opts.gallery = Some(v.into())),
                    "--shot" => val().map(|v| opts.shot = Some(v.into())),
                    "--menu" => val().map(|v| opts.menu = Some(v)),
                    "--bench" => {
                        opts.bench = true;
                        Ok(())
                    }
                    "--bench-paint" => {
                        opts.bench_paint = true;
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
                    tracing::error!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            // Reports from earlier runs: say once where they are (issue #51).
            opts.crash_reports = abyss_hadal_log::take_unseen_crash_reports(&paths);
            // A capture or a bench ends by itself, with edits nobody means to keep.
            let journal = opts.shot.is_none() && !opts.bench && !opts.bench_paint && opts.gallery.is_none();
            match gui::run(Config { frames, device: DeviceChoice::Auto, journal, ..config() }, tokens, opts) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    tracing::error!("{e}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
