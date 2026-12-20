// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal-adapter-stub`: spawned by the host with `--socket NAME --parent PID [--debug-ops]`.

fn main() -> std::process::ExitCode {
    port_harness::adapter::adapter_main_checked::<abyss_hadal_port_stub::Stub, _>(abyss_hadal_adapter_stub::StubEngine::from_args)
}
