// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The suite on the programs that are here: the stub app, with an adapter of its own, and the probe.

use abyss_hadal_app::{Invocation, Value};
use abyss_hadal_app_conformance::Subject;
use port_harness::conformance::AdapterBinary;
use std::path::Path;

const HERE: &str = env!("CARGO_MANIFEST_DIR");
static ADAPTER: AdapterBinary = AdapterBinary::new("abyss-hadal-adapter-stub", "hadal-adapter-stub", "HADAL_ADAPTER_STUB_BIN", HERE);
static STUB: AdapterBinary = AdapterBinary::new("abyss-hadal-stub", "hadal-app-stub", "HADAL_APP_STUB_BIN", HERE);

#[test]
fn the_stub_app() {
    // The program looks for it in its own folder.
    let (adapter, program) = (ADAPTER.path().unwrap(), STUB.path().unwrap());
    assert_eq!(adapter.parent(), program.parent());
    let tint = |c: &str| Invocation::new("stub.set_tint").arg("color", Value::Text(c.into()));
    let edits = vec![tint("ff8800"), Invocation::new("stub.invert"), tint("102030")];
    Subject { program, document: Path::new(HERE).join("../../examples/stub/photo.hstb"), edits, images: None }.check();
}

#[test]
fn the_probe() {
    let dir = tempfile::tempdir().unwrap();
    let document = dir.path().join("a.probe");
    std::fs::write(&document, "").unwrap();
    let edits = vec![Invocation::new("probe.up"), Invocation::new("probe.up")];
    Subject { program: env!("CARGO_BIN_EXE_app-probe").into(), document, edits, images: None }.check();
}
