// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! End to end: every shared and image case, out of process and in process.

use abyss_hadal_port_image_conformance::{all_cases, launcher};
use port_harness::conformance::{Transport, run};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn image_port_conforms_on_both_transports() {
    let report = run(&all_cases(), &launcher(), &[Transport::Process, Transport::InProcess]).await;
    println!("{}", report.to_text());
    assert!(report.passed(), "conformance failed:\n{}", report.to_text());
}
