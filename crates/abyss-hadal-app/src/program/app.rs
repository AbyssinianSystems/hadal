// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The program of an app, seen from inside.

use super::{manifest, memory};
use crate::images::Images;
use crate::link::Link;
use crate::wire::{FarImages, serve};
use port_harness::program::{CONNECT, join};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

/// The whole `main` of an app's program:
///
/// ```text
/// hadal-app-NAME --version          print `build`
/// hadal-app-NAME --manifest FILE    write the app's manifest
/// hadal-app-NAME --connect SOCKET   run for the Hadal that started it
/// ```
///
/// `app` makes the app, and gets the image files that Hadal reads and writes for it. `name` and `version` are the app's, for the user, and `build` is a line that names this build. What is
/// logged goes to stderr, from where Hadal takes it into its own log.
pub fn main(name: &str, version: &str, build: &str, app: impl FnOnce(Arc<dyn Images>) -> Arc<dyn Link>) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--version"] => {
            println!("{build}");
            return ExitCode::SUCCESS;
        }
        ["--manifest", file] => manifest::write(Path::new(file), &*app(Arc::new(FarImages::default())), name, version)
            .map_err(|e| format!("cannot write {file}: {e}")),
        [CONNECT, socket] => {
            log(build);
            memory::keep();
            join(socket)
                .map_err(|e| format!("cannot connect to Hadal: {e}"))
                .and_then(|(from, to)| serve(std::io::BufReader::new(from), to, app, name, version))
        }
        _ => {
            eprintln!("{name} is an app of Hadal, which starts it. Open its documents in Hadal.");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("ERROR {why}");
            ExitCode::FAILURE
        }
    }
}

fn log(build: &str) {
    // Hadal's own filter decides what is kept. This only saves it what nobody wants.
    let filter = EnvFilter::try_from_env("HADAL_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    // The level comes first, which is how Hadal finds it.
    let to_hadal = tracing_subscriber::fmt().with_writer(std::io::stderr).without_time().with_ansi(false).with_env_filter(filter);
    let _ = to_hadal.try_init();
    let (previous, build) = (std::panic::take_hook(), build.to_string());
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        eprintln!("{build}\n{}", std::backtrace::Backtrace::force_capture());
    }));
}
