// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data plane (3.4): a host-owned shared-memory pool of fixed-size slots.
//!
//! - The host creates the pool and hands out leases; adapters never allocate.
//! - A lease is `(slot, generation, access)`. The generation bumps on every reuse, so a stale
//!   lease is detected.
//! - Copy-on-write: the adapter writes into slots leased `Write` (fresh, never committed); the
//!   host `seal`s them into readable committed slots and `release`s the ones they replace.
//! - The adapter maps committed (Read) slots read-only, so a stray write faults instead of
//!   corrupting committed pixels.
//! - Pool lifetime: the OS frees it when the last process closes it (anonymous mapping passed
//!   by handle where possible; a named fallback carries the host pid and stale names are swept
//!   at host start).
//!
//! The only module with `unsafe`. Port and adapter code see slices, never pointers. Slice 3.
//! 0.1 has a fixed budget and no eviction to disk (3.14).

use crate::error::PortError;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Access {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Lease {
    pub slot: u32,
    pub generation: u32,
    pub access: Access,
}

/// What an adapter needs to open the pool. Sent in `Frame::Accept`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolSpec {
    /// OS name or inheritable handle value, as the platform implementation needs.
    pub id: String,
    pub slot_bytes: u64,
    pub slots: u32,
}

/// Host side. Thread-safe; shared by the supervisor and the port's host client.
pub struct HostPool {
    _private: (),
}

impl HostPool {
    /// Creates a pool of `slots` slots of `slot_bytes` each (rounded up to the page size).
    pub fn create(slots: u32, slot_bytes: u64) -> Result<HostPool, PortError> {
        let _ = (slots, slot_bytes);
        todo!("slice 3: data plane")
    }

    pub fn spec(&self) -> PoolSpec {
        todo!("slice 3: data plane")
    }

    /// A fresh slot for the adapter to write. `ResourceLimit` when the budget is spent.
    pub fn alloc_write(&self) -> Result<Lease, PortError> {
        todo!("slice 3: data plane")
    }

    /// Turns a written slot into a committed, readable one. Its generation stays; the lease
    /// returned is `Read`. Fails on a stale or non-write lease.
    pub fn seal(&self, lease: Lease) -> Result<Lease, PortError> {
        let _ = lease;
        todo!("slice 3: data plane")
    }

    /// Frees a slot (committed or abandoned write) and bumps its generation, so every lease
    /// on it goes stale.
    pub fn release(&self, lease: Lease) -> Result<(), PortError> {
        let _ = lease;
        todo!("slice 3: data plane")
    }

    /// Whether `lease` still names the slot's current generation.
    pub fn is_current(&self, lease: Lease) -> bool {
        let _ = lease;
        todo!("slice 3: data plane")
    }

    /// Host read of a committed slot (for upload to the GPU, export, tests).
    pub fn read(&self, lease: Lease) -> Result<&[u8], PortError> {
        let _ = lease;
        todo!("slice 3: data plane")
    }

    /// Host write into a write-leased slot (e.g. the host decoding a file itself).
    pub fn write(&self, lease: Lease) -> Result<&mut [u8], PortError> {
        let _ = lease;
        todo!("slice 3: data plane")
    }

    pub fn free_slots(&self) -> u32 {
        todo!("slice 3: data plane")
    }
}

/// Adapter side.
pub struct AdapterPool {
    _private: (),
}

impl AdapterPool {
    pub fn open(spec: &PoolSpec) -> Result<AdapterPool, PortError> {
        let _ = spec;
        todo!("slice 3: data plane")
    }

    /// Read-only view of a `Read` lease (mapped read-only).
    pub fn read(&self, lease: Lease) -> Result<&[u8], PortError> {
        let _ = lease;
        todo!("slice 3: data plane")
    }

    /// Writable view of a `Write` lease. `InvalidRequest` for a `Read` lease.
    pub fn write(&self, lease: Lease) -> Result<&mut [u8], PortError> {
        let _ = lease;
        todo!("slice 3: data plane")
    }

    /// TEST ONLY (robustness case "write to a read lease"): writes through the read-only
    /// mapping. Must fault and kill the process; never returns normally.
    #[doc(hidden)]
    pub fn debug_write_through_read_lease(&self, lease: Lease) {
        let _ = lease;
        todo!("slice 3: data plane")
    }
}
