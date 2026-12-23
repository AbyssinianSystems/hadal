// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Runs every check with the sandbox shut to the GPU, open to it, and off, and prints Markdown.
//! `gpu-probe [FRAMES]`, from the folder cargo built it in.

use gpu_sandbox::{GPU_MANIFEST, NO_GPU_MANIFEST, Probe, Reply, Request, SLOT_BYTES, TILES};
use port_harness::PortError;
use port_harness::manifest::LoadedManifest;
use port_harness::pool::HostPool;
use port_harness::supervisor::{Client, HealthConfig, Launch, RestartPolicy, Supervisor};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Res<T> = Result<T, PortError>;

async fn start(mode: &str, gpu: bool, pool: &Arc<HostPool>) -> Res<Client<Probe>> {
    // SAFETY: nothing else reads or writes the environment while an adapter is being started.
    unsafe { std::env::set_var("HADAL_SANDBOX", mode) };
    let bytes = if gpu { GPU_MANIFEST } else { NO_GPU_MANIFEST };
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).expect("the folder this runs from");
    let path = dir.join(format!("probe-{gpu}.toml"));
    std::fs::write(&path, bytes).expect("writing the manifest next to the binary");
    let m = LoadedManifest::load(&path).map_err(PortError::InvalidRequest)?;
    // The adapter answers pings from its own thread; a driver that blocks it is what we want to see.
    let health = HealthConfig { handshake_timeout: Duration::from_secs(30), ..Default::default() };
    let none = RestartPolicy { attempts: 0, ..Default::default() };
    Supervisor::start(Launch::Process(Box::new(m)), Some(pool.clone()), none, health, None).await
}

async fn lines(c: &Client<Probe>, title: &str, req: Request) -> Vec<String> {
    println!("\n**{title}**\n");
    match c.call(req, Default::default()).await {
        Ok(Reply::Lines(l)) => {
            l.iter().for_each(|l| println!("- {l}"));
            l
        }
        other => {
            println!("- FAILED: {other:?}");
            vec![]
        }
    }
}

fn summary(mut v: Vec<f32>) -> String {
    v.sort_by(f32::total_cmp);
    let at = |p: usize| v[(v.len() - 1) * p / 100];
    format!("{:.1} / {:.1} / {:.1}", at(50), at(95), v[v.len() - 1])
}

async fn frames(c: &Client<Probe>, pool: &HostPool, device: u32, float: bool, tiles: u32, count: usize) -> Res<()> {
    let mut times: [Vec<f32>; 5] = Default::default();
    let mut buf = vec![0u8; SLOT_BYTES as usize];
    // The first frames build pipelines and upload the layers.
    for i in 0..count + 3 {
        let leases = (0..tiles).map(|_| pool.alloc_write()).collect::<Res<Vec<_>>>()?;
        let t = Instant::now();
        let reply = c.call(Request::Frame { device, float, leases: leases.clone() }, Default::default()).await?;
        let called = t.elapsed();
        for l in leases {
            let l = pool.seal(l)?;
            pool.read_into(l, &mut buf)?;
            pool.release(l)?;
        }
        let total = t.elapsed();
        assert!(buf.iter().any(|b| *b != 0), "the last tile is empty");
        let Reply::Frame { draw, map, pool } = reply else { return Err(PortError::EngineError("wrong reply".into())) };
        if i >= 3 {
            let all = [draw, map, pool, (total - called).as_secs_f32() * 1e3, total.as_secs_f32() * 1e3];
            times.iter_mut().zip(all).for_each(|(v, t)| v.push(t));
        }
    }
    println!("| {} | {tiles} | {} |", if float { "RGBA16F" } else { "RGBA8" }, times.map(summary).join(" | "));
    Ok(())
}

/// Highest memory use so far: address space on Linux (what `RLIMIT_AS` counts), committed bytes on
/// Windows (what the job object counts).
fn peak_mb(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        s.lines().find_map(|l| l.strip_prefix("VmPeak:"))?.trim().trim_end_matches(" kB").parse::<u64>().ok().map(|k| k / 1024)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        // SAFETY: plain Win32 calls; the handle is closed here and the struct is plain data.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            let ok = K32GetProcessMemoryInfo(h, &mut m, std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32);
            CloseHandle(h);
            (ok != 0).then_some(m.PeakPagefileUsage as u64 / 1024 / 1024)
        }
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = pid;
        None
    }
}

#[tokio::main]
async fn main() {
    let filter = std::env::var("PROBE_LOG").unwrap_or_else(|_| "port_harness=info".into());
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::new(filter)).with_writer(std::io::stderr).init();
    let count = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(50);
    let pool = Arc::new(HostPool::create("hadal", TILES, SLOT_BYTES).expect("shared pool"));
    // A folder of its own: the Windows sandbox lets an adapter read the folder its program is in.
    let private = std::env::temp_dir().join(format!("gpu-probe-{}", std::process::id()));
    std::fs::create_dir(&private).expect("a folder for the test file");
    let secret = private.join("secret.txt");
    std::fs::write(&secret, "private").expect("writing the test file");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().expect("bound").port();

    for (title, mode, gpu) in
        [("Sandbox as it is today", "require", false), ("Sandbox with gpu = true", "require", true), ("No sandbox", "off", true)]
    {
        println!("\n## {title}");
        let c = match start(mode, gpu, &pool).await {
            Ok(c) => c,
            Err(e) => {
                println!("\n- did not start: {e}");
                continue;
            }
        };
        lines(&c, "Still refused?", Request::Escape { file: secret.to_string_lossy().into(), port }).await;
        let found = lines(&c, "Devices", Request::Devices).await;
        if gpu {
            for (i, name) in found.iter().enumerate().filter(|(_, l)| l.contains(" | ")) {
                println!("\n### {name}\n\nMilliseconds, median / 95th / worst of {count} frames of 3840 x 2160.\n");
                println!(
                    "| Pixels | Tiles read | Draw 5 layers | Copy and map | Into pool | Host reads pool | Total |\n| --- | --- | --- | --- | --- | --- | --- |"
                );
                for (float, tiles) in [(false, TILES), (true, TILES), (true, 4)] {
                    if let Err(e) = frames(&c, &pool, i as u32, float, tiles, count).await {
                        println!("- FAILED: {e}");
                    }
                }
                if let Some(mb) = c.hello().and_then(|h| peak_mb(h.pid)) {
                    println!("\nPeak memory so far: {mb} MB");
                }
                // The sandbox cannot change how fast a kernel runs, so once is enough.
                if mode == "require" {
                    lines(&c, "Kernels, best of 10", Request::Kernels { device: i as u32 }).await;
                }
            }
            lines(&c, "CubeCL on the CPU, best of 10", Request::CubeCpu).await;
        }
        if let Some(why) = c.ended() {
            println!("\n- adapter ended: {why}");
        }
        c.shutdown(Duration::from_secs(5)).await;
    }
    let _ = std::fs::remove_dir_all(&private);
}
