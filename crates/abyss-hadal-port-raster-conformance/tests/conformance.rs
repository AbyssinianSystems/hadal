// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The suite passes on a correct adapter (the fake), out of process and in process.

mod common;

use abyss_hadal_port_raster_conformance::{all_cases, part, suite_in_parts};
use port_harness::conformance::{Transport, run};
use std::sync::Arc;

async fn passes(transport: Transport, n: usize) {
    let cases = part(all_cases(Arc::new(|t| common::launch(t, true))), n);
    let report = run(&cases, &(Arc::new(|t| common::launch(t, false)) as _), &[transport]).await;
    println!("{}", report.to_text());
    assert!(report.passed(), "conformance failed:\n{}", report.to_text());
}

suite_in_parts!(the_fake_conforms_out_of_process, super::passes, port_harness::conformance::Transport::Process);
suite_in_parts!(the_fake_conforms_in_process, super::passes, port_harness::conformance::Transport::InProcess);
