// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The engine port harness (`docs/design-engine-ports.md`). Standalone: no suite imports.
//!
//! Shape:
//! - A port is a [`PortDescriptor`]: its name, version, message types and per-request policy.
//! - Host and adapter exchange [`wire::Frame`]s over a link: a local socket ([`link`]) or
//!   in-process channels ([`link::in_process`]). Both give the same [`HostLink`] / [`AdapterLink`].
//! - The host runs a tokio [`supervisor::Supervisor`] that spawns, pings, restarts and exposes a
//!   [`supervisor::Client`] with `call`. Adapters run [`adapter::serve`] on plain threads.
//! - Pixels go through the shared-memory [`pool`], never the control link.
//! - [`conformance`] runs shared protocol and robustness cases plus each port's own cases.
//!
//! SKELETON (2026-12-18): types and signatures are the contract between the five slices. Bodies
//! marked `todo!("slice N")` belong to that slice. Change a public signature only by agreement.

#![allow(unsafe_code)]

pub mod adapter;
pub mod conformance;
pub mod descriptor;
pub mod device;
pub mod device_client;
pub mod error;
pub mod grant;
pub mod link;
pub mod manifest;
pub mod pool;
pub mod program;
#[cfg_attr(unix, path = "program_stream_unix.rs")]
#[cfg_attr(windows, path = "program_stream_windows.rs")]
mod program_stream;
pub mod runtime;
pub mod sandbox;
pub mod supervisor;
pub mod wire;

pub use descriptor::{Lane, MAX_PREFIX_LEN, PortDescriptor, Version, fnv1a64, valid_prefix};
pub use error::PortError;
pub use link::{AdapterLink, HostLink, LinkError};
pub use wire::{Frame, Hello, RequestId, Revision};

/// Boxed future, used where trait objects need async methods.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
