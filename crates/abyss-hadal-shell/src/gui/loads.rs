// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The threads file loads run on: a few at once, the rest in line, so opening a folder of images
//! starts neither a thread nor a full-size decode buffer per file.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Loads running at once. Two, so a small file does not wait for a large one; their CPU work
/// shares one pool, so more would not finish sooner, only hold more memory.
const MAX: usize = 2;

type Load = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Line {
    waiting: VecDeque<Load>,
    threads: usize,
}

#[derive(Default)]
pub struct Loads(Arc<Mutex<Line>>);

fn lock(line: &Mutex<Line>) -> MutexGuard<'_, Line> {
    line.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Loads {
    /// Runs `load` once one of the threads is free, in the order they came. It must not panic
    /// (jobs catch their own). An error means no thread could start and `load` will not run.
    pub fn start(&self, load: Load) -> std::io::Result<()> {
        let mut line = lock(&self.0);
        line.waiting.push_back(load);
        if line.threads == MAX {
            return Ok(());
        }
        let shared = self.0.clone();
        let spawned = std::thread::Builder::new().name("hadal-load".into()).spawn(move || {
            loop {
                let mut line = lock(&shared);
                let Some(load) = line.waiting.pop_front() else {
                    line.threads -= 1;
                    return;
                };
                drop(line);
                load();
            }
        });
        match spawned {
            Ok(_) => line.threads += 1,
            // A thread already running gets to it.
            Err(_) if line.threads > 0 => {}
            Err(e) => {
                line.waiting.pop_back();
                return Err(e);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    #[test]
    fn at_most_two_loads_run_and_all_finish_in_turn() {
        let loads = Loads::default();
        let now = Arc::new(AtomicUsize::new(0));
        let (started, wait_started) = mpsc::channel();
        let (release, wait_release) = mpsc::channel::<()>();
        let wait_release = Arc::new(Mutex::new(wait_release));
        for i in 0..6 {
            let (now, started, wait_release) = (now.clone(), started.clone(), wait_release.clone());
            loads
                .start(Box::new(move || {
                    started.send((i, now.fetch_add(1, Ordering::SeqCst) + 1)).unwrap();
                    wait_release.lock().unwrap().recv().unwrap();
                    now.fetch_sub(1, Ordering::SeqCst);
                }))
                .unwrap();
        }
        let mut order = vec![];
        for _ in 0..2 {
            order.push(wait_started.recv().unwrap());
        }
        for _ in 0..4 {
            assert!(wait_started.try_recv().is_err(), "a third load started");
            release.send(()).unwrap();
            order.push(wait_started.recv().unwrap());
        }
        release.send(()).unwrap();
        release.send(()).unwrap();
        assert!(order.iter().all(|&(_, running)| running <= MAX), "{order:?}");
        assert!(order[2..].is_sorted(), "{order:?}");
        while lock(&loads.0).threads > 0 {
            std::thread::yield_now();
        }
        // The threads are gone; the next load starts one again.
        let (tx, rx) = mpsc::channel();
        loads.start(Box::new(move || tx.send(()).unwrap())).unwrap();
        rx.recv().unwrap();
    }
}
