// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tokio runtime every port in a process shares.
//!
//! Supervisors, links and timers only wait, so two threads serve any number of ports. The runtime
//! starts with its first user and stops with its last: a process with no engine running keeps
//! none of its threads.

use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;
use tokio::runtime::{Builder, Handle, Runtime};

/// A share of the process's port runtime. Shut a port's client down before letting go of its
/// share: the runtime may live on for other ports, so dropping this ends no tasks by itself.
#[derive(Clone)]
pub struct SharedRuntime(Arc<Owned>);

/// `Some` until dropped.
struct Owned(Option<Runtime>);

impl SharedRuntime {
    /// The running one, or a new one if no port uses any.
    pub fn get() -> std::io::Result<SharedRuntime> {
        static CURRENT: Mutex<Weak<Owned>> = Mutex::new(Weak::new());
        let mut current = CURRENT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(rt) = current.upgrade() {
            return Ok(SharedRuntime(rt));
        }
        let rt = Arc::new(Owned(Some(Builder::new_multi_thread().worker_threads(2).thread_name("port-runtime").enable_all().build()?)));
        *current = Arc::downgrade(&rt);
        Ok(SharedRuntime(rt))
    }

    /// Runs `f` to its end. Also from inside another runtime, where [`Runtime::block_on`] panics: then on a
    /// thread of its own.
    pub fn wait<F: Future + Send>(&self, f: F) -> F::Output
    where
        F::Output: Send,
    {
        if Handle::try_current().is_ok() {
            std::thread::scope(|s| s.spawn(|| self.block_on(f)).join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
        } else {
            self.block_on(f)
        }
    }
}

impl Deref for SharedRuntime {
    type Target = Runtime;
    fn deref(&self) -> &Runtime {
        self.0.0.as_ref().expect("present until dropped")
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        let Some(rt) = self.0.take() else { return };
        // Waiting for the threads inside another runtime would panic.
        if Handle::try_current().is_ok() {
            rt.shutdown_background();
        } else {
            rt.shutdown_timeout(Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test, as the runtime is the process's: two would see each other's shares.
    #[test]
    fn ports_share_one_runtime_that_ends_with_the_last() {
        let a = SharedRuntime::get().unwrap();
        let b = SharedRuntime::get().unwrap();
        assert!(Arc::ptr_eq(&a.0, &b.0));
        let first = Arc::downgrade(&a.0);
        drop(a);
        assert_eq!(b.block_on(async { 7 }), 7, "still there for the other port");
        // The last share goes inside another runtime: no panic.
        Builder::new_current_thread().build().unwrap().block_on(async { drop(b) });
        assert!(first.upgrade().is_none());
        assert_eq!(SharedRuntime::get().unwrap().block_on(async { 8 }), 8, "a later port starts another");
    }
}
