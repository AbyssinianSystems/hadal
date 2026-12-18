//! The dummy adapter: a reader thread that answers pings at once, and one worker thread that
//! runs everything else, so a hung worker does not stop pings (design doc 3.2).

use crate::proto::*;
use crate::shm::{Region, View};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct Queue {
    items: Mutex<VecDeque<Msg>>,
    cv: Condvar,
}

pub fn serve(mut rx: Box<dyn Rx>, tx: Box<dyn Tx>, pool_name: &str, pool_size: usize) {
    let tx = Arc::new(Mutex::new(tx));
    let region = Region::open(pool_name, pool_size).expect("open pool");
    let pool = region.map(0, pool_size, false).expect("map pool");
    let coalesce = Arc::new(AtomicBool::new(false));
    let q = Arc::new(Queue { items: Mutex::new(VecDeque::new()), cv: Condvar::new() });

    tx.lock().unwrap().send(&Msg::Hello { proto: PROTO, pid: std::process::id() }).ok();

    let worker = {
        let (tx, q, coalesce) = (tx.clone(), q.clone(), coalesce.clone());
        std::thread::spawn(move || worker(tx, q, coalesce, region, pool))
    };

    loop {
        let m = match rx.recv() {
            Ok(m) => m,
            Err(_) => break,
        };
        match m {
            Msg::Ping { seq } => {
                if tx.lock().unwrap().send(&Msg::Pong { seq }).is_err() {
                    break;
                }
            }
            Msg::Configure { coalesce: c } => coalesce.store(c, Ordering::SeqCst),
            Msg::Bye => {
                push(&q, Msg::Bye);
                break;
            }
            other => push(&q, other),
        }
    }
    push(&q, Msg::Bye);
    worker.join().ok();
}

fn push(q: &Queue, m: Msg) {
    q.items.lock().unwrap().push_back(m);
    q.cv.notify_one();
}

fn spin(d: Duration) {
    let t = Instant::now();
    while t.elapsed() < d {
        std::hint::spin_loop();
    }
}

fn worker(tx: Arc<Mutex<Box<dyn Tx>>>, q: Arc<Queue>, coalesce: Arc<AtomicBool>, region: Region, pool: View) {
    loop {
        let m = {
            let mut items = q.items.lock().unwrap();
            loop {
                if let Some(m) = items.pop_front() {
                    // Coalescing: a queued preview for the same view supersedes this one.
                    if let Msg::Preview { view, .. } = &m {
                        let view = *view;
                        if coalesce.load(Ordering::SeqCst)
                            && items.iter().any(|x| matches!(x, Msg::Preview { view: v, .. } if *v == view))
                        {
                            continue;
                        }
                    }
                    break m;
                }
                items = q.cv.wait(items).unwrap();
            }
        };
        let reply = match m {
            Msg::Bye => return,
            Msg::Tiles { id, slots, work_us } => {
                let mut checksum = 0u64;
                for s in slots {
                    let off = s as usize * TILE_BYTES;
                    assert!(off + TILE_BYTES <= pool.len());
                    // Simulated engine output: write every 8-byte pixel of the tile.
                    let tile = unsafe { std::slice::from_raw_parts_mut(pool.as_ptr().add(off) as *mut u64, TILE_BYTES / 8) };
                    let v = id.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ s as u64;
                    tile.fill(v);
                    checksum ^= tile[0] ^ tile[tile.len() - 1];
                }
                spin(Duration::from_micros(work_us as u64));
                Msg::TilesDone { id, checksum }
            }
            Msg::Preview { id, work_ms, .. } => {
                spin(Duration::from_millis(work_ms as u64));
                Msg::PreviewDone { id }
            }
            Msg::HangWorker { ms } => {
                std::thread::sleep(Duration::from_millis(ms as u64));
                continue;
            }
            Msg::WriteReadOnly { slot } => {
                let v = region.map(slot as usize * TILE_BYTES, TILE_BYTES, true).expect("map ro");
                // This write must fault: the view is read-only.
                unsafe { std::ptr::write_volatile(v.as_ptr(), 0xAB) };
                continue;
            }
            Msg::MapMany { name, count, view_bytes } => map_many(&name, count, view_bytes as usize),
            _ => continue,
        };
        if tx.lock().unwrap().send(&reply).is_err() {
            return;
        }
    }
}

fn map_many(name: &str, count: u32, view_bytes: usize) -> Msg {
    let size = count as usize * view_bytes;
    let region = match Region::open(name, size) {
        Ok(r) => r,
        Err(e) => return Msg::MapManyDone { mapped: 0, map_us: 0, unmap_us: 0, err: Some(e.to_string()) },
    };
    let t = Instant::now();
    let mut views = Vec::with_capacity(count as usize);
    let mut err = None;
    for i in 0..count as usize {
        match region.map(i * view_bytes, view_bytes, true) {
            Ok(v) => views.push(v),
            Err(e) => {
                err = Some(format!("view {i}: {e}"));
                break;
            }
        }
    }
    // Touch one byte per view so the mapping is real, not just reserved.
    let mut sum = 0u64;
    for v in &views {
        sum = sum.wrapping_add(v.as_slice()[0] as u64);
    }
    std::hint::black_box(sum);
    let map_us = t.elapsed().as_micros() as u64;
    let mapped = views.len() as u32;
    let t = Instant::now();
    drop(views);
    Msg::MapManyDone { mapped, map_us, unmap_us: t.elapsed().as_micros() as u64, err }
}
