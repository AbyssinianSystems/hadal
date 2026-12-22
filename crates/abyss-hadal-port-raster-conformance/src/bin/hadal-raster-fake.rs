// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake adapter as a process, for the cases that kill one. A test tool: never ship it.

fn main() -> std::process::ExitCode {
    use abyss_hadal_port_raster_conformance::fake::FakeEngine;
    port_harness::adapter::adapter_main_checked::<abyss_hadal_port_raster::RasterPort, _>(FakeEngine::from_args)
}
