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
//! # Threat model (archive issue #71)
//!
//! The adapter is not trusted: it parses untrusted files with a C engine and may be
//! compromised. It holds a read-write handle to the whole region (the OS gives no per-slot
//! rights on one handle), so it can map the header or any slot writable whatever this module
//! asks for. So:
//! - The shared table is a **hint for the adapter only**. The host keeps the authoritative
//!   lease table in its own memory and never reads the shared one. A forged generation or
//!   state changes nothing the host decides.
//! - The host never hands out a reference into shared memory that the adapter could change
//!   under it. [`HostPool::read`] copies a sealed slot out (volatile, byte-wise semantics) and
//!   the host works on the copy, so a hostile write after sealing can change *which* pixels
//!   the host sees, never memory safety. Contents are untrusted data: callers validate them
//!   like any other adapter output.
//! - Bounds come from the host's own [`Layout`], never from the shared header.
//! - The read-only adapter mappings stay: they turn an *honest* adapter's stray write into a
//!   fault, which is a robustness check, not a security boundary.
//!
//! Longer term: hand the adapter a handle with write rights only to the slots it holds (one
//! section per slot, or sealed memfds), so a sealed slot is immutable in fact.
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
//! - Other Unix (macOS): POSIX `shm_open("/hadal-<pid>-<n>")`, unlinked in the same call
//!   that creates it (#11), so no name outlives creation. The fd is the only reference: a
//!   spawned adapter inherits it as `POOL_FD` (`spawn.rs`, `PoolSpec::id` is `fd:<POOL_FD>`), an
//!   in-process one dups the host's. Restarted adapters inherit it again. Host crash: the memory
//!   lives while an adapter still maps it and goes with it. Nothing to sweep.
//!
//! # Unmapping
//!
//! `AdapterPool` maps each `(slot, access)` on first use and keeps the view until it drops,
//! including views whose generation went stale. Deferred on purpose: slices handed out by
//! `read` / `write` borrow `&self`, so a view may only be unmapped when no borrow exists, and
//! the borrow checker gives that only at drop. Cost: at most `2 * slots` views per adapter.

use crate::error::PortError;
use postcard_schema::Schema;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub enum Access {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub struct Lease {
    pub slot: u32,
    pub generation: u32,
    pub access: Access,
}

/// What an adapter needs to open the pool. Sent in `Frame::Accept`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct PoolSpec {
    /// OS name or inheritable handle value, as the platform implementation needs.
    pub id: String,
    pub slot_bytes: u64,
    pub slots: u32,
}

/// macOS (other Unix): the fd number a spawned adapter inherits the pool as (`spawn.rs`), next
/// to the grant channel's 3.
#[cfg(all(unix, not(target_os = "linux")))]
pub const POOL_FD: i32 = 4;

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
    /// The authoritative lease table and free list, in host memory (see "Threat model").
    /// The lock also serialises every write to the shared hint table.
    owned: Mutex<Owned>,
}

/// Host-private slot bookkeeping.
struct Owned {
    /// Free slots, popped from the end.
    free: Vec<u32>,
    /// `(generation, state)` per slot: the truth. Mirrored into the shared table for the adapter.
    slots: Vec<(u32, u64)>,
}

impl Owned {
    /// Ok when `lease` names the slot's current generation in the state its access implies.
    fn check(&self, lease: Lease) -> Result<(), PortError> {
        let Some(&(generation, state)) = self.slots.get(lease.slot as usize) else {
            return Err(invalid(format!("lease slot {} outside pool of {}", lease.slot, self.slots.len())));
        };
        if generation != lease.generation || state == STATE_FREE {
            return Err(invalid(format!("stale lease {lease:?}")));
        }
        if state != state_of(lease.access) {
            return Err(invalid(format!("lease {lease:?} does not match the slot state")));
        }
        Ok(())
    }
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
    ///
    /// `prefix` names the OS object (see [`PortDescriptor::RESOURCE_PREFIX`](crate::PortDescriptor::RESOURCE_PREFIX));
    /// pass the port's own.
    pub fn create(prefix: &str, slots: u32, slot_bytes: u64) -> Result<HostPool, PortError> {
        if !crate::descriptor::valid_prefix(prefix) {
            return Err(PortError::InvalidRequest(format!("bad resource prefix {prefix:?}")));
        }
        let layout = Layout::new(slots, slot_bytes)?;
        let n = NEXT_POOL.fetch_add(1, Ordering::Relaxed);
        let (region, id) =
            sys::Region::create(prefix, layout.total, n).map_err(|e| PortError::ResourceLimit(format!("create shared pool: {e}")))?;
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
        let owned = Owned { free: (0..slots).rev().collect(), slots: vec![(0, STATE_FREE); slots as usize] };
        Ok(HostPool { layout, id, view, _region: region, owned: Mutex::new(owned) })
    }

    pub fn spec(&self) -> PoolSpec {
        PoolSpec { id: self.id.clone(), slot_bytes: self.layout.slot_bytes as u64, slots: self.layout.slots }
    }

    /// macOS (other Unix): the fd a spawned adapter inherits as [`POOL_FD`], and the spec that
    /// names it there. The supervisor does this itself; for a child started by hand, make the fd
    /// the child's `POOL_FD` (`dup2` between fork and exec) and send it this spec.
    #[cfg(all(unix, not(target_os = "linux")))]
    pub fn inherit(&self) -> (i32, PoolSpec) {
        let id = format!("fd:{POOL_FD}");
        (self._region.raw_fd(), PoolSpec { id, slot_bytes: self.layout.slot_bytes as u64, slots: self.layout.slots })
    }

    /// Windows: a spec whose id is the section handle duplicated into `process` (a handle
    /// with `PROCESS_DUP_HANDLE`), `handle:<value>`. A sandboxed adapter cannot open the
    /// section by name (an AppContainer has its own object namespace), and a handle leaves no
    /// name to guess (archive issue #71).
    #[cfg(windows)]
    pub(crate) fn spec_for_process(&self, process: isize) -> std::io::Result<PoolSpec> {
        let h = self._region.duplicate_into(process)?;
        Ok(PoolSpec { id: format!("handle:{h}"), slot_bytes: self.layout.slot_bytes as u64, slots: self.layout.slots })
    }

    fn table(&self) -> Table<'_> {
        // SAFETY: `view` maps the whole region for as long as `self` lives.
        unsafe { Table::new(self.view.as_ptr(), &self.layout) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Owned> {
        // A panic while holding the lock cannot leave the tables half-written (each change is
        // one store to each, done after every check), so a poisoned lock is safe to keep using.
        self.owned.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records a slot's new `(generation, state)` in the host table and mirrors it to the
    /// shared hint. Caller holds the lock.
    fn set(&self, owned: &mut Owned, slot: u32, generation: u32, state: u64) {
        owned.slots[slot as usize] = (generation, state);
        self.table().store(slot, generation, state);
    }

    /// A fresh slot for the adapter to write. `ResourceLimit` when the budget is spent.
    ///
    /// The slot is not cleared: it holds whatever its last user left. Writers fill whole slots.
    pub fn alloc_write(&self) -> Result<Lease, PortError> {
        let mut owned = self.lock();
        let slot = owned.free.pop().ok_or_else(|| PortError::ResourceLimit(format!("pool exhausted: {} slots", self.layout.slots)))?;
        let (generation, _) = owned.slots[slot as usize];
        self.set(&mut owned, slot, generation, STATE_WRITE);
        Ok(Lease { slot, generation, access: Access::Write })
    }

    /// Turns a written slot into a committed, readable one. Its generation stays; the lease
    /// returned is `Read`. Fails on a stale or non-write lease.
    pub fn seal(&self, lease: Lease) -> Result<Lease, PortError> {
        let mut owned = self.lock();
        if lease.access != Access::Write {
            return Err(invalid(format!("seal needs a write lease, got {lease:?}")));
        }
        owned.check(lease)?;
        self.set(&mut owned, lease.slot, lease.generation, STATE_READ);
        Ok(Lease { access: Access::Read, ..lease })
    }

    /// Frees a slot (committed or abandoned write) and bumps its generation, so every lease
    /// on it goes stale.
    pub fn release(&self, lease: Lease) -> Result<(), PortError> {
        let mut owned = self.lock();
        owned.check(lease)?;
        self.set(&mut owned, lease.slot, lease.generation.wrapping_add(1), STATE_FREE);
        owned.free.push(lease.slot);
        Ok(())
    }

    /// Whether `lease` still names the slot's current generation.
    pub fn is_current(&self, lease: Lease) -> bool {
        self.lock().check(lease).is_ok()
    }

    fn slice_ptr(&self, slot: u32) -> *mut u8 {
        // SAFETY: `slot < slots` was checked by the caller, so the offset stays inside the
        // mapping of `layout.total` bytes.
        unsafe { self.view.as_ptr().add(self.layout.slot_offset(slot)) }
    }

    /// Host read of a committed slot (for upload to the GPU, export, tests), copied out of
    /// shared memory. A copy, not a borrow: the adapter can still write the slot (see "Threat
    /// model"), and a `&[u8]` over memory another process changes is undefined behaviour.
    /// The bytes are untrusted adapter output.
    pub fn read(&self, lease: Lease) -> Result<Vec<u8>, PortError> {
        let mut out = vec![0u8; self.layout.slot_bytes];
        self.read_into(lease, &mut out)?;
        Ok(out)
    }

    /// [`HostPool::read`] into a caller buffer of at least `slot_bytes`, to reuse allocations.
    /// Returns the bytes copied (`slot_bytes`).
    pub fn read_into(&self, lease: Lease, dst: &mut [u8]) -> Result<usize, PortError> {
        if lease.access != Access::Read {
            return Err(invalid(format!("read needs a read lease, got {lease:?}")));
        }
        let n = self.layout.slot_bytes;
        if dst.len() < n {
            return Err(invalid(format!("read buffer of {} bytes, slot is {n}", dst.len())));
        }
        // Hold the lock across the copy so a concurrent `release` cannot hand the slot to a
        // new writer mid-copy.
        let owned = self.lock();
        owned.check(lease)?;
        copy_from_shared(self.slice_ptr(lease.slot), &mut dst[..n]);
        Ok(n)
    }

    /// Host write into a write-leased slot (e.g. the host decoding a file itself).
    ///
    /// The host only writes through this slice and never reads its own trust decisions back
    /// from it; anything it needs from the slot later goes through [`HostPool::read`].
    #[allow(clippy::mut_from_ref)]
    pub fn write(&self, lease: Lease) -> Result<&mut [u8], PortError> {
        self.lock().check(lease)?;
        if lease.access != Access::Write {
            return Err(invalid(format!("write needs a write lease, got {lease:?}")));
        }
        // SAFETY: the lease is current and in the write state; the lease rules give it one
        // writer (see the type docs for what the types cannot enforce). The mapping lives as
        // long as `self`.
        Ok(unsafe { std::slice::from_raw_parts_mut(self.slice_ptr(lease.slot), self.layout.slot_bytes) })
    }

    pub fn free_slots(&self) -> u32 {
        self.lock().free.len() as u32
    }
}

/// Copies `dst.len()` bytes from shared memory another process may be writing. Volatile word
/// reads: the compiler may not assume the bytes are stable or read them twice, and a torn
/// value is just wrong pixels, never unsoundness.
fn copy_from_shared(src: *const u8, dst: &mut [u8]) {
    const W: usize = std::mem::size_of::<u64>();
    let words = dst.len() / W;
    // SAFETY: `src` points into a live mapping of at least `dst.len()` bytes (callers pass a
    // checked slot). Slots start on the mapping granularity, so `src` is 8-byte aligned; word
    // `i` lies inside the range. Volatile reads of plain integers from shared memory are the
    // accepted way to read memory outside Rust's model.
    unsafe {
        for (i, chunk) in dst.as_chunks_mut::<W>().0.iter_mut().enumerate() {
            let v = std::ptr::read_volatile((src as *const u64).add(i));
            chunk.copy_from_slice(&v.to_ne_bytes());
        }
        for (i, b) in dst[words * W..].iter_mut().enumerate() {
            *b = std::ptr::read_volatile(src.add(words * W + i));
        }
    }
}

/// Adapter side.
pub struct AdapterPool {
    layout: Layout,
    /// Cached slot views by `(slot, access)`. Never removed before drop (see module docs).
    /// Declared first so the views unmap before the header and the region close.
    views: Mutex<HashMap<(u32, Access), sys::View>>,
    /// The header, mapped read-only. Keeps an honest adapter from scribbling on it; a
    /// hostile one can map it writable, and the host does not trust it (see "Threat model").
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Archive issue #71: a compromised adapter can rewrite the shared table. The host must not care.
    #[test]
    fn host_ignores_a_forged_shared_table() {
        let pool = HostPool::create("test", 2, 64).unwrap();
        let w = pool.alloc_write().unwrap();
        pool.write(w).unwrap().fill(9);
        let r = pool.seal(w).unwrap();
        // Forge: mark the sealed slot free with a new generation, and the free slot sealed.
        pool.table().store(r.slot, r.generation + 7, STATE_FREE);
        let other = 1 - r.slot;
        pool.table().store(other, 0, STATE_READ);
        assert!(pool.is_current(r));
        assert!(pool.read(r).unwrap().iter().all(|&b| b == 9));
        let forged = Lease { slot: other, generation: 0, access: Access::Read };
        assert!(!pool.is_current(forged));
        assert!(pool.read(forged).is_err());
        assert!(pool.release(forged).is_err());
        // The host's next write lease is still the free slot, at its real generation.
        let w2 = pool.alloc_write().unwrap();
        assert_eq!((w2.slot, w2.generation), (other, 0));
        pool.release(r).unwrap();
        assert!(!pool.is_current(r));
    }

    #[test]
    fn read_is_a_copy_and_checks_the_buffer() {
        let pool = HostPool::create("test", 1, 100).unwrap();
        let w = pool.alloc_write().unwrap();
        let n = pool.write(w).unwrap().len();
        for (i, b) in pool.write(w).unwrap().iter_mut().enumerate() {
            *b = i as u8;
        }
        let r = pool.seal(w).unwrap();
        let copy = pool.read(r).unwrap();
        assert_eq!(copy.len(), n);
        assert!(copy.iter().enumerate().all(|(i, &b)| b == i as u8));
        let mut small = vec![0u8; n - 1];
        assert!(pool.read_into(r, &mut small).is_err());
        let mut big = vec![0xFFu8; n + 3];
        assert_eq!(pool.read_into(r, &mut big).unwrap(), n);
        assert_eq!(&big[..n], &copy[..]);
        assert_eq!(&big[n..], &[0xFF; 3]);
    }
}
