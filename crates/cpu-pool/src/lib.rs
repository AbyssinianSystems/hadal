// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! One capped set of CPU threads for a whole process.
//!
//! Work comes in batches: [`Pool::run`] calls `f(0)..f(len)` on the workers and returns when
//! every call has, so `f` may borrow from the caller, as with `std::thread::scope`. Each worker
//! takes one unit at a time, always from the most urgent batch that has any left (the older batch
//! first at equal [`Priority`]). Urgent work therefore waits for at most the units already
//! running, never for a whole batch: keep units short (about a millisecond).
//!
//! - The caller of a [`Priority::Frame`] batch works on it too. It never waits for a worker to
//!   become free, only for units of its own batch that a worker has already started.
//! - Callers at other priorities only wait, so the threads computing stay within the cap however
//!   many callers there are.
//! - A unit may itself call [`Pool::run`]: it then works on the inner batch, so nesting cannot
//!   deadlock.
//! - A unit must not wait for anything outside the pool (a process, a socket, a lock held for
//!   long). It would hold a worker, and a frame that shares its batch, for that long.

#![allow(unsafe_code)]

use std::any::Any;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

/// How urgent a batch is, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// A frame is waiting for it. The calling thread helps.
    Frame,
    /// What the user is looking at and cannot see yet.
    High,
    /// What the user asked for: a file opening.
    Normal,
    /// Work nobody has asked for yet.
    Low,
}

/// A unit function with its lifetime erased. See the safety notes in [`Pool::submit`].
#[derive(Clone, Copy)]
struct Task(*const (dyn Fn(usize) + Sync));

// SAFETY: the pointee is `Sync`, so calling it from another thread is allowed, and
// `Pool::submit` keeps it alive while any thread can reach this pointer.
unsafe impl Send for Task {}

struct Batch {
    id: u64,
    priority: Priority,
    task: Task,
    /// The next unit to start.
    next: usize,
    /// One past the last unit to start. Lowered to `next` to stop a batch early.
    end: usize,
    /// Units started and not finished.
    running: usize,
    /// Set by [`Cancel::cancel`]: no further unit starts.
    cancel: Option<Arc<AtomicBool>>,
    /// What the first unit to panic said.
    panic: Option<Box<dyn Any + Send>>,
}

#[derive(Default)]
struct State {
    /// Every batch whose caller is still in `submit`.
    batches: Vec<Batch>,
    next_id: u64,
    stop: bool,
}

impl State {
    /// Starts the next unit of the most urgent batch, or of batch `only`.
    fn claim(&mut self, only: Option<u64>) -> Option<(u64, Task, usize)> {
        let cancelled = |b: &Batch| b.cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire));
        let batch = self
            .batches
            .iter_mut()
            .filter(|b| b.next < b.end && only.is_none_or(|id| b.id == id) && !cancelled(b))
            .min_by_key(|b| (b.priority, b.id))?;
        let unit = batch.next;
        batch.next += 1;
        batch.running += 1;
        Some((batch.id, batch.task, unit))
    }

    fn position(&self, id: u64) -> usize {
        self.batches.iter().position(|b| b.id == id).expect("a batch stays listed until its caller takes it off")
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// Workers wait here for units.
    work: Condvar,
    /// Callers wait here for their batch to finish or be cancelled.
    done: Condvar,
}

impl Shared {
    /// Units run outside the lock, so a poisoned state is still consistent. `submit` must not
    /// unwind while a worker can reach its batch, so this never panics.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs a claimed unit and records that it finished.
    fn execute(&self, id: u64, task: Task, unit: usize) {
        // SAFETY: the unit is counted in `running`, and `submit` does not return before that
        // count is back to zero, so the closure behind the pointer is alive.
        let result = catch_unwind(AssertUnwindSafe(|| unsafe { (*task.0)(unit) }));
        let mut state = self.lock();
        let i = state.position(id);
        let batch = &mut state.batches[i];
        batch.running -= 1;
        if let Err(payload) = result {
            batch.end = batch.next;
            if batch.panic.is_none() {
                batch.panic = Some(payload);
            } else {
                // Dropping it could panic in turn, and nothing may unwind from here while the
                // batch is listed (see `submit`). So a second panic's message leaks.
                std::mem::forget(payload);
            }
        }
        // The caller sorts out whether its batch is over: it also knows about cancelling.
        if batch.running == 0 {
            self.done.notify_all();
        }
    }
}

thread_local! {
    /// The pool this thread works for (its `Shared`'s address), or 0.
    static WORKER_OF: Cell<usize> = const { Cell::new(0) };
}

/// Stops a batch early. Units already running finish; the rest never start. Clones stop the same
/// batches.
#[derive(Clone)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
    pool: Arc<Shared>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
        // Taking the lock first means a caller is either about to check the flag or already
        // waiting, so it cannot miss this.
        drop(self.pool.lock());
        self.pool.done.notify_all();
    }

    pub fn cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

pub struct Pool {
    shared: Arc<Shared>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Pool {
    /// The process's pool, started on first use and never stopped. One thread fewer than the
    /// cores, so the thread that draws keeps one.
    pub fn shared() -> &'static Pool {
        static POOL: OnceLock<Pool> = OnceLock::new();
        POOL.get_or_init(|| Pool::new(std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1))))
    }

    /// A pool of its own with `workers` threads (at least one), joined on drop. For tests; code
    /// that shares a process shares [`Pool::shared`].
    pub fn new(workers: usize) -> Pool {
        let shared = Arc::new(Shared::default());
        let threads = (0..workers.max(1))
            .map(|i| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name(format!("cpu-pool-{i}"))
                    .spawn(move || work(&shared))
                    .expect("cannot start a CPU pool thread")
            })
            .collect();
        Pool { shared, threads }
    }

    /// Threads in the pool, not counting callers.
    pub fn workers(&self) -> usize {
        self.threads.len()
    }

    /// A token for [`Pool::run_until`] on this pool.
    pub fn cancel_token(&self) -> Cancel {
        Cancel { flag: Arc::default(), pool: self.shared.clone() }
    }

    /// Calls `f(0)..f(len)`, in any order and in parallel, and returns when all have. If a unit
    /// panics no further unit starts, and the panic continues here.
    pub fn run(&self, priority: Priority, len: usize, f: impl Fn(usize) + Sync) {
        self.submit(priority, len, None, &f);
    }

    /// [`Pool::run`] that stops early once `cancel` is cancelled. True if every unit ran.
    pub fn run_until(&self, priority: Priority, len: usize, cancel: &Cancel, f: impl Fn(usize) + Sync) -> bool {
        assert!(Arc::ptr_eq(&cancel.pool, &self.shared), "a cancel token of another pool");
        self.submit(priority, len, Some(cancel), &f)
    }

    /// Hands each of `items` to one call of `f`.
    pub fn for_each<T: Send>(&self, priority: Priority, items: impl IntoIterator<Item = T>, f: impl Fn(T) + Sync) {
        let items: Vec<Mutex<Option<T>>> = items.into_iter().map(|t| Mutex::new(Some(t))).collect();
        self.run(priority, items.len(), |i| {
            let item = items[i].lock().unwrap_or_else(PoisonError::into_inner).take();
            f(item.expect("each unit runs once"));
        });
    }

    fn submit(&self, priority: Priority, len: usize, cancel: Option<&Cancel>, f: &(dyn Fn(usize) + Sync)) -> bool {
        let cancelled = || cancel.is_some_and(Cancel::cancelled);
        if len == 0 {
            return true;
        }
        // SAFETY: only the lifetime changes. The pointer is used in `execute` alone, for units
        // counted in the batch's `running`. This function takes the batch off the list, after
        // which no unit can start, only once `running` is zero, and it has no way out before
        // that: `lock` and the waits do not panic, and `execute` catches a unit's panic.
        let task = Task(unsafe { std::mem::transmute::<*const (dyn Fn(usize) + Sync + '_), *const (dyn Fn(usize) + Sync + 'static)>(f) });
        let helps = priority == Priority::Frame || WORKER_OF.get() == Arc::as_ptr(&self.shared) as usize;

        let mut state = self.shared.lock();
        let id = state.next_id;
        state.next_id += 1;
        state.batches.push(Batch {
            id,
            priority,
            task,
            next: 0,
            end: len,
            running: 0,
            cancel: cancel.map(|c| c.flag.clone()),
            panic: None,
        });
        self.shared.work.notify_all();
        let batch = loop {
            let i = state.position(id);
            let batch = &mut state.batches[i];
            if cancelled() {
                batch.end = batch.next;
            }
            if batch.next == batch.end && batch.running == 0 {
                break state.batches.swap_remove(i);
            }
            if helps && let Some((id, task, unit)) = state.claim(Some(id)) {
                drop(state);
                self.shared.execute(id, task, unit);
                state = self.shared.lock();
                continue;
            }
            state = self.shared.done.wait(state).unwrap_or_else(PoisonError::into_inner);
        };
        drop(state);
        if let Some(payload) = batch.panic {
            resume_unwind(payload);
        }
        batch.end == len
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.work.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn work(shared: &Arc<Shared>) {
    WORKER_OF.set(Arc::as_ptr(shared) as usize);
    let mut state = shared.lock();
    loop {
        if let Some((id, task, unit)) = state.claim(None) {
            drop(state);
            shared.execute(id, task, unit);
            state = shared.lock();
        } else if state.stop {
            return;
        } else {
            state = shared.work.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

#[cfg(test)]
mod tests;
