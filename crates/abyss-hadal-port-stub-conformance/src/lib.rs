// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stub port conformance: `Fixtures` for the shared cases, the stub's functional cases
//! (open, set_state, delta, render tolerance, export round trip, malformed file), and launches
//! for out-of-process (built `hadal-adapter-stub` plus a test manifest with `--debug-ops`) and
//! in-process runs. Slice 5.

use abyss_hadal_port_stub::Stub;
use port_harness::conformance::{Case, Fixtures};
use std::sync::Arc;

pub fn fixtures() -> Arc<dyn Fixtures<Stub>> {
    todo!("slice 5: conformance")
}

/// Shared cases plus the stub's own.
pub fn all_cases() -> Vec<Box<dyn Case<Stub>>> {
    todo!("slice 5: conformance")
}
