//! Phase 0a spike 2: out-of-process engine IPC latency.
//!
//!   ipc-latency            run every benchmark, print a markdown report
//!   ipc-latency adapter …  (internal) run as the adapter process

mod adapter;
mod proto;
mod shm;

use hdrhistogram::Histogram;
use interprocess::local_socket::{prelude::*, GenericNamespaced, ListenerOptions, Stream};
use proto::*;
use shm::Region;
use std::io::{BufReader, BufWriter};
use std::process::{Child, Command};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const POOL_SLOTS: usize = 64;
const POOL_SIZE: usize = POOL_SLOTS * TILE_BYTES;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    OutOfProcess,
    InProcess,
}

struct Conn {
    tx: Box<dyn Tx>,
    rx: mpsc::Receiver<Msg>,
    child: Option<Child>,
}

impl Conn {
    fn send(&mut self, m: &Msg) {
        self.tx.send(m).expect("send");
    }
    fn recv(&self, timeout: Duration) -> Option<Msg> {
        self.rx.recv_timeout(timeout).ok()
    }
    /// Wait for the first message matching `f`, skipping others.
    fn wait_for(&self, timeout: Duration, f: impl Fn(&Msg) -> bool) -> Option<Msg> {
        let end = Instant::now() + timeout;
        loop {
            let left = end.checked_duration_since(Instant::now())?;
            let m = self.recv(left)?;
            if f(&m) || m == Msg::Lost {
                return Some(m);
            }
        }
    }
    fn close(mut self) {
        let _ = self.tx.send(&Msg::Bye);
        if let Some(mut c) = self.child.take() {
            let _ = c.wait();
        }
    }
}

/// Forward a transport into a channel so the host can wait with timeouts.
fn pump(mut rx: Box<dyn Rx>) -> mpsc::Receiver<Msg> {
    let (t, r) = mpsc::channel();
    std::thread::spawn(move || loop {
        match rx.recv() {
            Ok(m) => {
                if t.send(m).is_err() {
                    return;
                }
            }
            Err(_) => {
                let _ = t.send(Msg::Lost);
                return;
            }
        }
    });
    r
}

static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn unique(tag: &str) -> String {
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    format!("abyss-{tag}-{}-{n}", std::process::id())
}

fn connect(mode: Mode, pool_name: &str) -> Conn {
    match mode {
        Mode::InProcess => {
            let (h2a_t, h2a_r) = mpsc::channel();
            let (a2h_t, a2h_r) = mpsc::channel();
            let pool_name = pool_name.to_string();
            std::thread::spawn(move || adapter::serve(Box::new(ChanRx(h2a_r)), Box::new(ChanTx(a2h_t)), &pool_name, POOL_SIZE));
            let conn = Conn { tx: Box::new(ChanTx(h2a_t)), rx: pump(Box::new(ChanRx(a2h_r))), child: None };
            conn.wait_for(Duration::from_secs(5), |m| matches!(m, Msg::Hello { .. })).expect("hello");
            conn
        }
        Mode::OutOfProcess => spawn_adapter(pool_name).0,
    }
}

/// Spawn the adapter process; returns the connection and the time from spawn to Hello.
fn spawn_adapter(pool_name: &str) -> (Conn, Duration) {
    let sock = unique("sock") + ".sock";
    let listener = ListenerOptions::new().name(sock.clone().to_ns_name::<GenericNamespaced>().unwrap()).create_sync().expect("listen");
    let t0 = Instant::now();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["adapter", &sock, pool_name, &POOL_SIZE.to_string()])
        .spawn()
        .expect("spawn adapter");
    let (st, sr) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = st.send(listener.accept());
    });
    let stream = sr.recv_timeout(Duration::from_secs(10)).expect("adapter did not connect").expect("accept");
    let (r, w) = stream.split();
    let mut r = BufReader::new(r);
    read_preamble(&mut r).expect("preamble");
    let mut w = BufWriter::new(w);
    write_preamble(&mut w).expect("preamble");
    let rx = pump(Box::new(FrameRx(r, Vec::new())));
    let conn = Conn { tx: Box::new(FrameTx(w)), rx, child: Some(child) };
    match conn.wait_for(Duration::from_secs(10), |m| matches!(m, Msg::Hello { .. })) {
        Some(Msg::Hello { .. }) => {}
        other => panic!("no hello: {other:?}"),
    }
    (conn, t0.elapsed())
}

fn adapter_main(sock: &str, pool: &str, size: usize) {
    let stream = Stream::connect(sock.to_ns_name::<GenericNamespaced>().unwrap()).expect("connect");
    let (r, w) = stream.split();
    let mut w = BufWriter::new(w);
    write_preamble(&mut w).expect("preamble");
    let mut r = BufReader::new(r);
    read_preamble(&mut r).expect("preamble");
    adapter::serve(Box::new(FrameRx(r, Vec::new())), Box::new(FrameTx(w)), pool, size);
}

fn hist() -> Histogram<u64> {
    Histogram::new_with_bounds(1, 120_000_000_000, 3).unwrap()
}

fn us(ns: u64) -> String {
    let u = ns as f64 / 1000.0;
    if u >= 1000.0 { format!("{:.2} ms", u / 1000.0) } else { format!("{u:.1} µs") }
}

struct Stats {
    p50: u64,
    p95: u64,
    p99: u64,
    max: u64,
}

fn stats(h: &Histogram<u64>) -> Stats {
    Stats { p50: h.value_at_quantile(0.5), p95: h.value_at_quantile(0.95), p99: h.value_at_quantile(0.99), max: h.max() }
}

fn row(name: &str, s: &Stats) {
    println!("| {name} | {} | {} | {} | {} |", us(s.p50), us(s.p95), us(s.p99), us(s.max));
}

fn bench_rtt(c: &mut Conn, n: u64) -> Stats {
    let mut h = hist();
    for seq in 0..n + 2000 {
        let t = Instant::now();
        c.send(&Msg::Ping { seq });
        match c.recv(Duration::from_secs(5)) {
            Some(Msg::Pong { seq: s }) if s == seq => {}
            other => panic!("rtt: {other:?}"),
        }
        if seq >= 2000 {
            h.record(t.elapsed().as_nanos() as u64).unwrap();
        }
    }
    stats(&h)
}

fn tiles_req(c: &mut Conn, id: u64, slots: Vec<u32>, work_us: u32) -> Duration {
    let t = Instant::now();
    c.send(&Msg::Tiles { id, slots, work_us });
    match c.wait_for(Duration::from_secs(10), |m| matches!(m, Msg::TilesDone { id: i, .. } if *i == id)) {
        Some(Msg::TilesDone { .. }) => t.elapsed(),
        other => panic!("tiles: {other:?}"),
    }
}

/// Throughput: requests of 16 tiles, no simulated compute.
fn bench_tile_throughput(c: &mut Conn) -> f64 {
    for i in 0..20 {
        tiles_req(c, i, (0..16).collect(), 0);
    }
    let reqs = 300u64;
    let t = Instant::now();
    for i in 0..reqs {
        let base = (i as u32 * 16) % POOL_SLOTS as u32;
        tiles_req(c, 1000 + i, (base..base + 16).collect(), 0);
    }
    let bytes = reqs as f64 * 16.0 * TILE_BYTES as f64;
    bytes / t.elapsed().as_secs_f64() / 1e9
}

/// Brush: 120 Hz, 4 dirty tiles and 1 ms of compute per frame.
fn bench_brush(c: &mut Conn) -> Stats {
    let mut h = hist();
    let frame = Duration::from_micros(8333);
    let mut next = Instant::now();
    for i in 0..360u64 {
        let base = (i as u32 * 4) % POOL_SLOTS as u32;
        let d = tiles_req(c, 50_000 + i, (base..base + 4).collect(), 1000);
        if i >= 20 {
            h.record(d.as_nanos() as u64).unwrap();
        }
        next += frame;
        if let Some(wait) = next.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    stats(&h)
}

/// Slider drag: a preview request every 2 ms, each taking 20 ms. Returns (latency of the final
/// request from send to result, number of previews actually executed).
fn bench_slider(c: &mut Conn, coalesce: bool) -> (Duration, u32) {
    c.send(&Msg::Configure { coalesce });
    let n = 100u64;
    let mut last_sent = Instant::now();
    for i in 0..n {
        last_sent = Instant::now();
        c.send(&Msg::Preview { id: 90_000 + i, view: 1, work_ms: 20 });
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut done = 0;
    loop {
        match c.recv(Duration::from_secs(30)) {
            Some(Msg::PreviewDone { id }) => {
                done += 1;
                if id == 90_000 + n - 1 {
                    return (last_sent.elapsed(), done);
                }
            }
            other => panic!("slider: {other:?}"),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("adapter") {
        adapter_main(&args[2], &args[3], args[4].parse().unwrap());
        return;
    }

    let pool_name = unique("pool");
    let pool = Region::create(&pool_name, POOL_SIZE).expect("create pool");
    let pool_view = pool.map(0, POOL_SIZE, false).expect("map pool");

    // ABYSS_LOAD=1: keep every core busy for the whole run, to see tail latency under load.
    let load = std::env::var("ABYSS_LOAD").is_ok();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    if load {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        for _ in 0..n {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut x = 0u64;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
                }
            });
        }
    }
    println!("# ipc-latency report\n");
    println!("- CPU load: {}", if load { "every core busy (ABYSS_LOAD=1)" } else { "idle" });
    println!("- OS: {} {}", std::env::consts::OS, std::env::consts::ARCH);
    println!("- Tile: 256x256 RGBA16F ({} KiB); pool {} slots\n", TILE_BYTES / 1024, POOL_SLOTS);

    // 1. Round trip, both transports.
    println!("## Control round trip (100k pings)\n");
    println!("| Transport | p50 | p95 | p99 | max |\n| --- | --- | --- | --- | --- |");
    let mut rtt = vec![];
    for mode in [Mode::InProcess, Mode::OutOfProcess] {
        let mut c = connect(mode, &pool_name);
        let s = bench_rtt(&mut c, 100_000);
        row(&format!("{mode:?}"), &s);
        rtt.push(s);
        c.close();
    }

    // 2-4. Data plane, brush, slider.
    let mut thr = vec![];
    let mut brush = vec![];
    let mut slider = vec![];
    for mode in [Mode::InProcess, Mode::OutOfProcess] {
        let mut c = connect(mode, &pool_name);
        thr.push(bench_tile_throughput(&mut c));
        brush.push(bench_brush(&mut c));
        let off = bench_slider(&mut c, false);
        let on: Vec<(Duration, u32)> = (0..10).map(|_| bench_slider(&mut c, true)).collect();
        slider.push((off, on));
        c.close();
    }
    println!("\n## Tile write throughput (16-tile requests, shared memory)\n");
    println!("| Transport | GB/s |\n| --- | --- |");
    println!("| InProcess | {:.2} |\n| OutOfProcess | {:.2} |", thr[0], thr[1]);

    println!("\n## Brush loop (120 Hz, 4 tiles + 1 ms compute per frame), request to reply\n");
    println!("| Transport | p50 | p95 | p99 | max |\n| --- | --- | --- | --- | --- |");
    row("InProcess", &brush[0]);
    row("OutOfProcess", &brush[1]);
    println!("\nAdded latency out of process: p50 {}, p99 {}", us(brush[1].p50.saturating_sub(brush[0].p50)), us(brush[1].p99.saturating_sub(brush[0].p99)));

    println!("\n## Slider drag (100 requests every 2 ms, 20 ms each)\n");
    println!("Coalescing off: one run. Coalescing on: 10 runs, median and worst.\n");
    println!("| Transport | Coalesce | Final request latency | Previews run |\n| --- | --- | --- | --- |");
    for (i, mode) in [Mode::InProcess, Mode::OutOfProcess].iter().enumerate() {
        let ((off_d, off_n), on) = &slider[i];
        println!("| {mode:?} | off | {} | {off_n} |", us(off_d.as_nanos() as u64));
        let mut ds: Vec<u64> = on.iter().map(|(d, _)| d.as_nanos() as u64).collect();
        ds.sort();
        let runs: Vec<String> = on.iter().map(|(_, n)| n.to_string()).collect();
        println!("| {mode:?} | on | median {}, worst {} | {} |", us(ds[ds.len() / 2]), us(ds[ds.len() - 1]), runs.join(","));
    }

    // 5. Spawn plus handshake.
    let mut h = hist();
    for _ in 0..20 {
        let (c, d) = spawn_adapter(&pool_name);
        h.record(d.as_nanos() as u64).unwrap();
        c.close();
    }
    println!("\n## Spawn plus handshake (20 runs)\n");
    println!("| | p50 | p95 | p99 | max |\n| --- | --- | --- | --- | --- |");
    row("spawn to Hello", &stats(&h));

    // 6. Hang detection: the worker blocks; pings still answer; a deadline catches it.
    println!("\n## Hang detection\n");
    let (mut c, _) = spawn_adapter(&pool_name);
    c.send(&Msg::HangWorker { ms: 3000 });
    let deadline = Duration::from_millis(500);
    let t = Instant::now();
    c.send(&Msg::Tiles { id: 7, slots: vec![0], work_us: 0 });
    let mut pongs = 0;
    let mut seq = 0;
    let detected = loop {
        if t.elapsed() >= deadline {
            break t.elapsed();
        }
        c.send(&Msg::Ping { seq });
        seq += 1;
        match c.recv(Duration::from_millis(100)) {
            Some(Msg::Pong { .. }) => pongs += 1,
            Some(Msg::TilesDone { .. }) => panic!("worker should be hung"),
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    println!("- Worker blocked for 3 s inside a simulated engine call.");
    println!("- Pings answered during the hang: {pongs} of {seq} (ping alone cannot detect a hung worker).");
    println!("- Request deadline {} fired at {}.", us(deadline.as_nanos() as u64), us(detected.as_nanos() as u64));

    // 7. Kill and restart.
    let t = Instant::now();
    c.child.as_mut().unwrap().kill().unwrap();
    let lost = c.wait_for(Duration::from_secs(5), |m| *m == Msg::Lost);
    let detect = t.elapsed();
    let _ = c.child.as_mut().unwrap().wait();
    let (c2, _) = spawn_adapter(&pool_name);
    let ready = t.elapsed();
    println!("\n## Kill and restart\n");
    println!("- Loss detected via closed channel: {} ({:?})", us(detect.as_nanos() as u64), lost.is_some());
    println!("- Kill to new adapter ready: {}", us(ready.as_nanos() as u64));
    c2.close();

    // 8. Read-only lease: adapter writes to a read-only view and must fault.
    println!("\n## Read-only lease enforcement\n");
    let slot = 5usize;
    let tile = unsafe { std::slice::from_raw_parts_mut(pool_view.as_ptr().add(slot * TILE_BYTES), TILE_BYTES) };
    tile.fill(0x11);
    let (mut c, _) = spawn_adapter(&pool_name);
    let t = Instant::now();
    c.send(&Msg::WriteReadOnly { slot: slot as u32 });
    let res = c.wait_for(Duration::from_secs(5), |m| *m == Msg::Lost);
    let status = c.child.as_mut().unwrap().wait().unwrap();
    let intact = tile.iter().all(|&b| b == 0x11);
    println!("- Adapter wrote to a read-only view: process ended ({status}), loss seen: {:?}, after {}", res.is_some(), us(t.elapsed().as_nanos() as u64));
    println!("- Committed tile intact: {intact}");

    // 9. Many read-only mappings: one view per tile for a 100 MP RGBA16F document.
    println!("\n## Per-tile read-only mappings\n");
    println!("| Views | View size | Mapped | Map time | Unmap time | Error |\n| --- | --- | --- | --- | --- | --- |");
    for (count, view_bytes) in [(1530u32, TILE_BYTES as u32), (6100, TILE_BYTES as u32)] {
        let name = unique("many");
        let big = Region::create(&name, count as usize * view_bytes as usize).expect("create big region");
        let (mut c, _) = spawn_adapter(&pool_name);
        c.send(&Msg::MapMany { name: name.clone(), count, view_bytes });
        match c.wait_for(Duration::from_secs(60), |m| matches!(m, Msg::MapManyDone { .. })) {
            Some(Msg::MapManyDone { mapped, map_us, unmap_us, err }) => println!(
                "| {count} | {} KiB | {mapped} | {} | {} | {} |",
                view_bytes / 1024,
                us(map_us * 1000),
                us(unmap_us * 1000),
                err.unwrap_or_else(|| "none".into())
            ),
            other => println!("| {count} | | | | | {other:?} |"),
        }
        c.close();
        drop(big);
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    println!("\nBudgets (design doc 3.6): round trip p99 < 1 ms; brush added p99 < 3 ms; slider < 50 ms total; spawn < 200 ms.");
}
