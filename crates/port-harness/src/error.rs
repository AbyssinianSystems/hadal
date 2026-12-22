// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The error model (3.7). Travels on the wire inside replies.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema, thiserror::Error)]
pub enum PortError {
    /// The host sent something the port spec forbids. A bug: fail loudly in debug builds.
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// Capability not offered by this adapter.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The engine refused or failed this input.
    #[error("engine error: {0}")]
    EngineError(String),
    /// Out of memory, size limit, pool exhausted.
    #[error("resource limit: {0}")]
    ResourceLimit(String),
    /// Superseded or cancelled.
    #[error("cancelled")]
    Cancelled,
    /// Crash, hang or deadline; restarts exhausted if returned to the caller.
    #[error("adapter lost: {0}")]
    AdapterLost(String),
}
