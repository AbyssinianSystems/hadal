// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal-adapter-raster`: spawned by the host with `--socket NAME --parent PID [--debug-ops]`.
//! `hadal-adapter-raster --version` prints the build line and exits.
//!
//! The adapter is sandboxed and writes no files: a panic prints the build line and a backtrace
//! on stderr, which the host copies into its log tagged with this adapter and pid (ADR-004).

fn main() -> std::process::ExitCode {
    const NAME: &str = "hadal-adapter-raster";
    let args: Vec<String> = std::env::args().skip(1).collect();
    if abyss_hadal_log::wants_version(&args) {
        println!("{}", abyss_hadal_log::build_line(NAME));
        return std::process::ExitCode::SUCCESS;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        eprintln!("{}\n{}", abyss_hadal_log::build_line(NAME), std::backtrace::Backtrace::force_capture());
    }));
    port_harness::adapter::adapter_main_checked::<abyss_hadal_port_raster::RasterPort, _>(
        abyss_hadal_adapter_raster::RasterEngine::from_args,
    )
}
