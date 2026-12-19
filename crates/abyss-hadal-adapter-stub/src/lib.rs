// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub engine as a [`Handler`], usable out of process (`main.rs`) and in process
//! (`Launch::InProcess`, conformance baseline). Slice 4.
//!
//! - Pixels: stub files (`HSTB` header); a malformed file is `EngineError`.
//! - Render: invert, then multiply by the tint, per tile into the write lease.
//! - Debug ops only with `--debug-ops`; `--fake-major N` reports port major N (rejection test).

use abyss_hadal_port_stub::{Reply, Request, Stub};
use port_harness::PortError;
use port_harness::adapter::{AdapterArgs, Handler, RequestCtx};
use port_harness::wire::Hello;

pub struct StubEngine {
    pub debug_ops: bool,
    pub fake_major: Option<u32>,
}

impl StubEngine {
    pub fn from_args(args: &AdapterArgs) -> StubEngine {
        let _ = args;
        todo!("slice 4: stub adapter")
    }
}

impl Handler<Stub> for StubEngine {
    fn hello(&self) -> Hello {
        todo!("slice 4: stub adapter")
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, Stub>) -> Result<Reply, PortError> {
        let _ = (req, ctx);
        todo!("slice 4: stub adapter")
    }
}

/// Writes a stub file (for fixtures and tests).
pub fn write_stub_file(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    let _ = (path, width, height, rgba);
    todo!("slice 4: stub adapter")
}
