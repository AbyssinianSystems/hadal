// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

/// Waits until `n` batches are listed, so a test knows its other threads have submitted.
fn listed(pool: &Pool, n: usize) {
    while pool.shared.lock().batches.len() < n {
        std::thread::yield_now();
    }
}

#[test]
fn every_unit_runs_once_and_may_borrow() {
    let pool = Pool::new(3);
    for priority in [Priority::Frame, Priority::High, Priority::Normal, Priority::Low] {
        let hits: Vec<AtomicUsize> = (0..100).map(|_| AtomicUsize::new(0)).collect();
        pool.run(priority, hits.len(), |i| {
            hits[i].fetch_add(1, Ordering::Relaxed);
        });
        assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1), "{priority:?}");
    }
    pool.run(Priority::Low, 0, |_| panic!("no units"));
}

#[test]
fn for_each_gives_out_mutable_parts() {
    let pool = Pool::new(2);
    let mut data = vec![0u32; 64];
    pool.for_each(Priority::Frame, data.chunks_mut(5).enumerate(), |(i, part)| part.fill(i as u32));
    assert!(data.iter().enumerate().all(|(i, &v)| v == i as u32 / 5), "{data:?}");
}

/// Many callers at once never have more units running than the pool has threads.
#[test]
fn callers_do_not_add_threads() {
    let pool = Pool::new(2);
    let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                pool.run(Priority::Normal, 20, |_| {
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::yield_now();
                    now.fetch_sub(1, Ordering::SeqCst);
                })
            });
        }
    });
    assert!(most.into_inner() <= 2);
}

/// With the only worker held, batches queue up; once it is free they run by priority, not by age,
/// and a batch already under way gives way between two units.
#[test]
fn urgent_batches_go_first() {
    let pool = Pool::new(1);
    let (started, wait_started) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    let wait_release = Mutex::new(wait_release);
    let order = Mutex::new(vec![]);
    std::thread::scope(|s| {
        s.spawn(|| {
            pool.run(Priority::Low, 3, |i| {
                if i == 0 {
                    started.send(()).unwrap();
                    wait_release.lock().unwrap().recv().unwrap();
                }
                order.lock().unwrap().push(("low", i));
            })
        });
        wait_started.recv().unwrap();
        for (n, (priority, name)) in [(Priority::Normal, "normal"), (Priority::High, "high")].into_iter().enumerate() {
            let (pool, order) = (&pool, &order);
            s.spawn(move || pool.run(priority, 2, |i| order.lock().unwrap().push((name, i))));
            listed(pool, n + 2);
        }
        release.send(()).unwrap();
    });
    let want = [("low", 0), ("high", 0), ("high", 1), ("normal", 0), ("normal", 1), ("low", 1), ("low", 2)];
    assert_eq!(order.into_inner().unwrap(), want);
}

/// A frame finishes its batch on its own thread while every worker is held by other work.
#[test]
fn a_frame_never_waits_for_a_free_worker() {
    let pool = Pool::new(1);
    let (started, wait_started) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    let wait_release = Mutex::new(wait_release);
    std::thread::scope(|s| {
        s.spawn(|| {
            pool.run(Priority::Low, 1, |_| {
                started.send(()).unwrap();
                wait_release.lock().unwrap().recv().unwrap();
            })
        });
        wait_started.recv().unwrap();
        let me = std::thread::current().id();
        let ran = AtomicUsize::new(0);
        // Would never return if it waited for the worker, which is released after it.
        pool.run(Priority::Frame, 8, |_| {
            assert_eq!(std::thread::current().id(), me);
            ran.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(ran.into_inner(), 8);
        release.send(()).unwrap();
    });
}

/// Cancelling returns the caller at once when nothing of its batch runs, even with every worker
/// held by other work, and starts no further unit.
#[test]
fn cancel_does_not_wait_for_a_worker() {
    let pool = Pool::new(1);
    let (started, wait_started) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    let wait_release = Mutex::new(wait_release);
    let token = pool.cancel_token();
    std::thread::scope(|s| {
        s.spawn(|| {
            pool.run(Priority::High, 1, |_| {
                started.send(()).unwrap();
                wait_release.lock().unwrap().recv().unwrap();
            })
        });
        wait_started.recv().unwrap();
        let waiting = s.spawn(|| pool.run_until(Priority::Low, 5, &token, |_| panic!("never starts")));
        listed(&pool, 2);
        token.cancel();
        assert!(!waiting.join().unwrap(), "reported as cut short");
        release.send(()).unwrap();
    });
    assert!(!pool.run_until(Priority::Frame, 1, &token, |_| panic!("cancelled before it began")));
    assert!(pool.run_until(Priority::Low, 3, &pool.cancel_token(), |_| {}), "not cancelled: all ran");
}

#[test]
fn a_running_unit_finishes_after_cancel() {
    let pool = Pool::new(1);
    let token = pool.cancel_token();
    let ran = AtomicUsize::new(0);
    let all = pool.run_until(Priority::Low, 10, &token, |_| {
        token.cancel();
        ran.fetch_add(1, Ordering::Relaxed);
    });
    assert_eq!((all, ran.into_inner()), (false, 1));
}

/// Units that submit batches of their own finish, also when every worker does so at once.
#[test]
fn nested_batches_do_not_deadlock() {
    let pool = Pool::new(2);
    let ran = AtomicUsize::new(0);
    pool.run(Priority::Normal, 8, |_| {
        pool.run(Priority::Low, 4, |_| {
            ran.fetch_add(1, Ordering::Relaxed);
        })
    });
    assert_eq!(ran.into_inner(), 32);
}

/// A panic reaches the caller with its message, after the other running units are done, and the
/// pool keeps all its workers.
#[test]
fn a_panic_reaches_the_caller_and_the_pool_survives() {
    let pool = Pool::new(2);
    for priority in [Priority::Frame, Priority::Normal] {
        let r = catch_unwind(AssertUnwindSafe(|| {
            pool.run(priority, 50, |i| assert!(i != 3, "unit three"));
        }));
        assert_eq!(r.unwrap_err().downcast_ref::<&str>(), Some(&"unit three"));
    }
    assert!(pool.shared.lock().batches.is_empty());
    // Two units that wait for each other need both workers.
    let both = std::sync::Barrier::new(2);
    pool.run(Priority::Normal, 2, |_| {
        both.wait();
    });
}
