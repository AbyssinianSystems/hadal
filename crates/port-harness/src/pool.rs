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
//!
//! # Region layout
//!
//! One shared region: a header, then `slots` slots of `slot_bytes` each. Header and slots both
//! start on the mapping granularity (the page on Unix, 64 KiB on Windows, where a view must
//! start on the allocation granularity), so every slot can be mapped as its own view.
//!
//! ```text
//! offset 0                 header: magic u64, layout version u32, slots u32,
//!                                  slot_bytes u64, then one AtomicU64 per slot
//! offset header_bytes      slot 0
//! + slot_bytes             slot 1 ...
//! ```
//!
//! Each per-slot word holds `generation` in the low 32 bits and the slot state (free, write,
//! read) in the high 32. Only the host writes it, under its lock, with `Release`. The adapter
//! maps the header read-only and loads the word with `Acquire`, so it can refuse stale and
//! wrong-access leases itself (an adapter that holds an old lease after a restart, or a
//! buggy one, gets `InvalidRequest` instead of scribbling over a reused slot). The check is
//! advisory against a racing host: the protocol (3.4) says the host does not release a slot
//! while a request that names it is in flight, and the table cannot enforce that.
//!
//! # Lifetime per OS (3.2 "App death")
//!
//! - Windows: a named section `Local\hadal-<pid>-<n>`. Sections are reference counted by the
//!   kernel: the name disappears with the last handle or view, in any process. Host crash: the
//!   section lives on while the adapter still has it open, and goes away when the adapter
//!   exits (the supervisor's job object kills it with the host). Nothing leaks.
//!   An anonymous section duplicated into the child would avoid the name, but needs either the
//!   child's process handle at spawn time (slice 2) or `PROCESS_DUP_HANDLE` on the host for
//!   the adapter, which is a far wider right than opening one section. Names for 0.1.
//! - Linux: an anonymous `memfd`, never in `/dev/shm`. `PoolSpec::id` is `memfd:<pid>:<fd>`
//!   and the adapter opens `/proc/<pid>/fd/<fd>` (same user; needs `/proc`, which a future
//!   sandbox must keep). Restarted adapters reopen it the same way. Host crash: the fd dies
//!   with the host, the memory with the last adapter mapping. Nothing to sweep.
//! - Other Unix (macOS): POSIX `shm_open("/hadal-<pid>-<n>")`, unlinked when the `HostPool`
//!   drops. Host crash: the name leaks until reboot; macOS cannot list shm names, so no sweep
//!   is possible. Untested (no macOS run yet). A Mach-port or fd-passing transport is the fix.
//!
//! # Unmapping
//!
//! `AdapterPool` maps each `(slot, access)` on first use and keeps the view until it drops,
//! including views whose generation went stale. Deferred on purpose: slices handed out by
//! `read` / `write` borrow `&self`, so a view may only be unmapped when no borrow exists, and
//! the borrow checker gives that only at drop. Cost: at most `2 * slots` views per adapter.

use crate::error::PortError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

#[cfg(windows)]
#[path = "pool_windows.rs"]
mod sys;

#[cfg(unix)]
#[path = "pool_unix.rs"]
mod sys;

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

const MAGIC: u64 = u64::from_le_bytes(*b"HADALPL\0");
const LAYOUT_VERSION: u32 = 1;
/// Byte offset of the per-slot table inside the header.
const TABLE_OFFSET: usize = 24;

const STATE_FREE: u64 = 0;
const STATE_WRITE: u64 = 1;
const STATE_READ: u64 = 2;

fn pack(generation: u32, state: u64) -> u64 {
    (state << 32) | u64::from(generation)
}

fn unpack(word: u64) -> (u32, u64) {
    (word as u32, word >> 32)
}

fn state_of(access: Access) -> u64 {
    match access {
        Access::Read => STATE_READ,
        Access::Write => STATE_WRITE,
    }
}

fn round_up(n: u64, to: u64) -> Option<u64> {
    n.checked_add(to - 1).map(|v| v / to * to)
}

fn invalid(msg: impl Into<String>) -> PortError {
    PortError::InvalidRequest(msg.into())
}

/// Sizes of one pool, computed the same way on both sides.
#[derive(Clone, Copy, Debug)]
struct Layout {
    slots: u32,
    slot_bytes: usize,
    header_bytes: usize,
    total: usize,
}

impl Layout {
    fn new(slots: u32, slot_bytes: u64) -> Result<Layout, PortError> {
        let too_big = || PortError::ResourceLimit("pool size overflows the address space".into());
        if slots == 0 || slot_bytes == 0 {
            return Err(invalid("pool needs at least one slot of at least one byte"));
        }
        let gran = sys::granularity() as u64;
        let slot_bytes = round_up(slot_bytes, gran).ok_or_else(too_big)?;
        let table = TABLE_OFFSET as u64 + 8 * u64::from(slots);
        let header_bytes = round_up(table, gran).ok_or_else(too_big)?;
        let total = slot_bytes.checked_mul(u64::from(slots)).and_then(|s| s.checked_add(header_bytes)).ok_or_else(too_big)?;
        let to_usize = |v: u64| usize::try_from(v).map_err(|_| too_big());
        Ok(Layout { slots, slot_bytes: to_usize(slot_bytes)?, header_bytes: to_usize(header_bytes)?, total: to_usize(total)? })
    }

    fn slot_offset(&self, slot: u32) -> usize {
        self.header_bytes + slot as usize * self.slot_bytes
    }
}

/// The per-slot table, viewed through a header mapping.
struct Table<'a> {
    words: &'a [AtomicU64],
}

impl<'a> Table<'a> {
    /// # Safety
    /// `header` must point to a live mapping of at least `layout.header_bytes` bytes, aligned
    /// to the mapping granularity, that outlives `'a`.
    unsafe fn new(header: *const u8, layout: &Layout) -> Table<'a> {
        // SAFETY: the caller guarantees the mapping is live for 'a and holds the table:
        // TABLE_OFFSET + 8 * slots <= header_bytes by construction in Layout::new. The base is
        // page aligned and TABLE_OFFSET is a multiple of 8, so the AtomicU64s are aligned.
        // AtomicU64 has the same layout as u64 and is fine to view over shared memory that
        // other processes access atomically.
        let words = unsafe { std::slice::from_raw_parts(header.add(TABLE_OFFSET) as *const AtomicU64, layout.slots as usize) };
        Table { words }
    }

    fn load(&self, slot: u32) -> (u32, u64) {
        unpack(self.words[slot as usize].load(Ordering::Acquire))
    }

    fn store(&self, slot: u32, generation: u32, state: u64) {
        self.words[slot as usize].store(pack(generation, state), Ordering::Release);
    }

    /// Ok when `lease` names the slot's current generation in the state its access implies.
    fn check(&self, lease: Lease, slots: u32) -> Result<(), PortError> {
        if lease.slot >= slots {
            return Err(invalid(format!("lease slot {} outside pool of {slots}", lease.slot)));
        }
        let (generation, state) = self.load(lease.slot);
        if generation != lease.generation || state == STATE_FREE {
            return Err(invalid(format!("stale lease {lease:?}")));
        }
        if state != state_of(lease.access) {
            return Err(invalid(format!("lease {lease:?} does not match the slot state")));
        }
        Ok(())
    }
}

static NEXT_POOL: AtomicUsize = AtomicUsize::new(0);

/// Host side. Thread-safe; shared by the supervisor and the port's host client.
///
/// # Why `&mut [u8]` from `&self` is sound here
///
/// `write` hands out a mutable slice from a shared reference. The pool never gives the same
/// bytes to two holders at once under the lease rules:
/// - a slot is in exactly one state; only a `Write` lease that names the current generation
///   gets a mutable slice, and `alloc_write` gives each fresh slot to one caller;
/// - `seal` and `release` end write access (the generation or state changes), after which
///   `write` refuses the lease;
/// - `read` only serves `Read` (sealed) slots, which nobody may write.
///
/// What the types cannot stop: calling `write` twice on the same lease and holding both
/// slices, or holding a slice across `seal` / `release`. Both break the lease rule "one
/// writer per write lease, and no access after you give the lease back", and are caller bugs.
/// The memory is also shared with another process, which Rust's aliasing model cannot see in
/// any case; the protocol, not the borrow checker, keeps host and adapter off the same slot
/// at the same time. A guard type returned from `write` would close the in-process hole and is
/// the change to make if this ever bites.
pub struct HostPool {
    layout: Layout,
    id: String,
    /// One read-write view of the whole region. Declared before `region` so it unmaps first.
    view: sys::View,
    _region: sys::Region,
    /// Free slots, popped from the end. The table lives in shared memory; this lock serialises
    /// every change to it.
    free: Mutex<Vec<u32>>,
}

// SAFETY: HostPool owns its mapping and OS handle; the raw pointer inside `view` is only
// dereferenced through slices whose access the lease table and the `free` lock coordinate
// (see the type docs). Handles and mappings are valid from any thread on all targets.
unsafe impl Send for HostPool {}
// SAFETY: as above; every `&self` method either reads the atomic table, takes the lock, or
// hands out a slice for a lease whose exclusivity the lease rules guarantee.
unsafe impl Sync for HostPool {}

impl HostPool {
    /// Creates a pool of `slots` slots of `slot_bytes` each (rounded up to the page size).
    pub fn create(slots: u32, slot_bytes: u64) -> Result<HostPool, PortError> {
        let layout = Layout::new(slots, slot_bytes)?;
        let n = NEXT_POOL.fetch_add(1, Ordering::Relaxed);
        let (region, id) =
            sys::Region::create(layout.total, n).map_err(|e| PortError::ResourceLimit(format!("create shared pool: {e}")))?;
        let view = region.map(0, layout.total, false).map_err(|e| PortError::ResourceLimit(format!("map shared pool: {e}")))?;
        let base = view.as_ptr();
        // SAFETY: `view` maps the whole region read-write, at least `header_bytes` long, and
        // nobody else has the id yet. The region is zero-filled by the OS, so every table word
        // starts as (generation 0, free); only the fixed header fields need writing.
        unsafe {
            (base as *mut u64).write(MAGIC);
            (base.add(8) as *mut u32).write(LAYOUT_VERSION);
            (base.add(12) as *mut u32).write(layout.slots);
            (base.add(16) as *mut u64).write(layout.slot_bytes as u64);
        }
        let free = (0..slots).rev().collect();
        Ok(HostPool { layout, id, view, _region: region, free: Mutex::new(free) })
    }

    pub fn spec(&self) -> PoolSpec {
        PoolSpec { id: self.id.clone(), slot_bytes: self.layout.slot_bytes as u64, slots: self.layout.slots }
    }

    fn table(&self) -> Table<'_> {
        // SAFETY: `view` maps the whole region for as long as `self` lives.
        unsafe { Table::new(self.view.as_ptr(), &self.layout) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<u32>> {
        // A panic while holding the lock cannot leave the table half-written (one atomic store
        // per change), so a poisoned lock is safe to keep using.
        self.free.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A fresh slot for the adapter to write. `ResourceLimit` when the budget is spent.
    ///
    /// The slot is not cleared: it holds whatever its last user left. Writers fill whole slots.
    pub fn alloc_write(&self) -> Result<Lease, PortError> {
        let mut free = self.lock();
        let slot = free.pop().ok_or_else(|| PortError::ResourceLimit(format!("pool exhausted: {} slots", self.layout.slots)))?;
        let table = self.table();
        let (generation, _) = table.load(slot);
        table.store(slot, generation, STATE_WRITE);
        Ok(Lease { slot, generation, access: Access::Write })
    }

    /// Turns a written slot into a committed, readable one. Its generation stays; the lease
    /// returned is `Read`. Fails on a stale or non-write lease.
    pub fn seal(&self, lease: Lease) -> Result<Lease, PortError> {
        let _free = self.lock();
        let table = self.table();
        if lease.access != Access::Write {
            return Err(invalid(format!("seal needs a write lease, got {lease:?}")));
        }
        table.check(lease, self.layout.slots)?;
        table.store(lease.slot, lease.generation, STATE_READ);
        Ok(Lease { access: Access::Read, ..lease })
    }

    /// Frees a slot (committed or abandoned write) and bumps its generation, so every lease
    /// on it goes stale.
    pub fn release(&self, lease: Lease) -> Result<(), PortError> {
        let mut free = self.lock();
        let table = self.table();
        table.check(lease, self.layout.slots)?;
        table.store(lease.slot, lease.generation.wrapping_add(1), STATE_FREE);
        free.push(lease.slot);
        Ok(())
    }

    /// Whether `lease` still names the slot's current generation.
    pub fn is_current(&self, lease: Lease) -> bool {
        self.table().check(lease, self.layout.slots).is_ok()
    }

    fn slice_ptr(&self, slot: u32) -> *mut u8 {
        // SAFETY: `slot < slots` was checked by the caller, so the offset stays inside the
        // mapping of `layout.total` bytes.
        unsafe { self.view.as_ptr().add(self.layout.slot_offset(slot)) }
    }

    /// Host read of a committed slot (for upload to the GPU, export, tests).
    pub fn read(&self, lease: Lease) -> Result<&[u8], PortError> {
        self.table().check(lease, self.layout.slots)?;
        if lease.access != Access::Read {
            return Err(invalid(format!("read needs a read lease, got {lease:?}")));
        }
        // SAFETY: the lease is current and sealed: nobody writes a sealed slot (copy-on-write),
        // and the mapping lives as long as `self`.
        Ok(unsafe { std::slice::from_raw_parts(self.slice_ptr(lease.slot), self.layout.slot_bytes) })
    }

    /// Host write into a write-leased slot (e.g. the host decoding a file itself).
    #[allow(clippy::mut_from_ref)]
    pub fn write(&self, lease: Lease) -> Result<&mut [u8], PortError> {
        self.table().check(lease, self.layout.slots)?;
        if lease.access != Access::Write {
            return Err(invalid(format!("write needs a write lease, got {lease:?}")));
        }
        // SAFETY: the lease is current and in the write state; the lease rules give it one
        // writer (see the type docs for what the types cannot enforce). The mapping lives as
        // long as `self`.
        Ok(unsafe { std::slice::from_raw_parts_mut(self.slice_ptr(lease.slot), self.layout.slot_bytes) })
    }

    pub fn free_slots(&self) -> u32 {
        self.lock().len() as u32
    }
}

/// Adapter side.
pub struct AdapterPool {
    layout: Layout,
    /// Cached slot views by `(slot, access)`. Never removed before drop (see module docs).
    /// Declared first so the views unmap before the header and the region close.
    views: Mutex<HashMap<(u32, Access), sys::View>>,
    /// The header, mapped read-only: the adapter can read the table but not forge it.
    header: sys::View,
    region: sys::Region,
}

// SAFETY: AdapterPool owns its mappings and OS handle; slices handed out borrow `&self`, the
// cache is behind a lock, and mappings are valid from any thread.
unsafe impl Send for AdapterPool {}
// SAFETY: as above; `&self` methods only read the atomic table, take the cache lock, or hand
// out slices whose exclusivity the lease rules guarantee.
unsafe impl Sync for AdapterPool {}

impl AdapterPool {
    pub fn open(spec: &PoolSpec) -> Result<AdapterPool, PortError> {
        let layout = Layout::new(spec.slots, spec.slot_bytes)?;
        if layout.slot_bytes as u64 != spec.slot_bytes {
            return Err(invalid(format!("slot_bytes {} is not a multiple of the mapping granularity", spec.slot_bytes)));
        }
        let region = sys::Region::open(&spec.id, layout.total)
            .map_err(|e| PortError::ResourceLimit(format!("open shared pool {}: {e}", spec.id)))?;
        let header = region.map(0, layout.header_bytes, true).map_err(|e| PortError::ResourceLimit(format!("map pool header: {e}")))?;
        let base = header.as_ptr();
        // SAFETY: `header` maps at least `header_bytes` (>= TABLE_OFFSET) readable bytes; the
        // host wrote these fields before the spec was handed out.
        let (magic, version, slots, slot_bytes) = unsafe {
            (
                (base as *const u64).read(),
                (base.add(8) as *const u32).read(),
                (base.add(12) as *const u32).read(),
                (base.add(16) as *const u64).read(),
            )
        };
        if magic != MAGIC || version != LAYOUT_VERSION {
            return Err(invalid(format!("{} is not a pool of layout version {LAYOUT_VERSION}", spec.id)));
        }
        if slots != layout.slots || slot_bytes != layout.slot_bytes as u64 {
            return Err(invalid(format!(
                "pool {} has {slots} x {slot_bytes} B, spec says {} x {} B",
                spec.id, spec.slots, spec.slot_bytes
            )));
        }
        Ok(AdapterPool { layout, views: Mutex::new(HashMap::new()), header, region })
    }

    fn table(&self) -> Table<'_> {
        // SAFETY: `header` maps the whole header for as long as `self` lives.
        unsafe { Table::new(self.header.as_ptr(), &self.layout) }
    }

    /// Checks the lease against the shared table, then returns the cached view's base, mapping
    /// it on first use: read-only for `Read`, read-write for `Write`.
    fn view_ptr(&self, lease: Lease) -> Result<*mut u8, PortError> {
        self.table().check(lease, self.layout.slots)?;
        let mut views = self.views.lock().unwrap_or_else(|e| e.into_inner());
        let key = (lease.slot, lease.access);
        if let Some(v) = views.get(&key) {
            return Ok(v.as_ptr());
        }
        let view = self
            .region
            .map(self.layout.slot_offset(lease.slot), self.layout.slot_bytes, lease.access == Access::Read)
            .map_err(|e| PortError::ResourceLimit(format!("map slot {}: {e}", lease.slot)))?;
        let ptr = view.as_ptr();
        views.insert(key, view);
        Ok(ptr)
    }

    /// Read-only view of a `Read` lease (mapped read-only).
    pub fn read(&self, lease: Lease) -> Result<&[u8], PortError> {
        if lease.access != Access::Read {
            return Err(invalid(format!("read needs a read lease, got {lease:?}")));
        }
        let ptr = self.view_ptr(lease)?;
        // SAFETY: the view stays mapped until `self` drops (never evicted from the cache; the
        // HashMap moves the `View` value, not the mapping). The slot is sealed, so nobody
        // writes it while the lease is current.
        Ok(unsafe { std::slice::from_raw_parts(ptr, self.layout.slot_bytes) })
    }

    /// Writable view of a `Write` lease. `InvalidRequest` for a `Read` lease.
    #[allow(clippy::mut_from_ref)]
    pub fn write(&self, lease: Lease) -> Result<&mut [u8], PortError> {
        if lease.access != Access::Write {
            return Err(invalid(format!("write refused: {lease:?} is a read lease")));
        }
        let ptr = self.view_ptr(lease)?;
        // SAFETY: mapped read-write until `self` drops; the host gave this write lease to this
        // adapter only, so the adapter is the one writer (same caveat as `HostPool::write`:
        // two live slices for one lease are a caller bug the types cannot stop).
        Ok(unsafe { std::slice::from_raw_parts_mut(ptr, self.layout.slot_bytes) })
    }

    /// TEST ONLY (robustness case "write to a read lease"): writes through the read-only
    /// mapping. Must fault and kill the process; never returns normally.
    #[doc(hidden)]
    pub fn debug_write_through_read_lease(&self, lease: Lease) {
        let lease = Lease { access: Access::Read, ..lease };
        match self.view_ptr(lease) {
            Ok(ptr) => {
                // SAFETY: deliberately not safe. `ptr` is a live read-only mapping; the store
                // faults (access violation / SIGSEGV) and the OS kills the process before the
                // byte changes. This is the robustness case the conformance suite exercises.
                unsafe { std::ptr::write_volatile(ptr, 0xA5) };
                eprintln!("write through read-only mapping did not fault");
            }
            Err(e) => eprintln!("debug_write_through_read_lease: {e}"),
        }
        std::process::abort();
    }
}
