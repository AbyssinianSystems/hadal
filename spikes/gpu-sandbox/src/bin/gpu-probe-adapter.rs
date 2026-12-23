// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sandboxed side. Started by `gpu-probe`, never by hand.

use gpu_sandbox::cpu::{self, Pixel};
use gpu_sandbox::gpu::{self, Gpu, Timed, ms};
use gpu_sandbox::{GPU_MANIFEST, NO_GPU_MANIFEST, Probe, Reply, Request, cube};
use port_harness::adapter::{Handler, RequestCtx};
use port_harness::{Hello, PortDescriptor as _, PortError};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

struct Engine {
    gpu: bool,
    open: Mutex<HashMap<u32, Gpu>>,
}

const RADIUS: usize = 20;
const RUNS: usize = 10;

impl Handler<Probe> for Engine {
    fn hello(&self) -> Hello {
        let (id, bytes) = if self.gpu { ("hadal.spike.gpu", GPU_MANIFEST) } else { ("hadal.spike.nogpu", NO_GPU_MANIFEST) };
        Hello {
            wire_version: 0,
            port: Probe::NAME.into(),
            port_version: Probe::VERSION,
            adapter: "gpu-probe-adapter".into(),
            adapter_version: "0".into(),
            engine: "wgpu".into(),
            engine_version: "30".into(),
            engine_licence: "GPL-3.0-or-later".into(),
            capabilities: vec![],
            max_concurrency: 1,
            manifest_id: id.into(),
            manifest_hash: port_harness::fnv1a64(bytes),
            pid: 0,
        }
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, Probe>) -> Result<Reply, PortError> {
        // A driver or CubeCL panic becomes a failed line in the report, not a dead adapter.
        let run = std::panic::AssertUnwindSafe(|| self.run(req, ctx));
        std::panic::catch_unwind(run)
            .unwrap_or_else(|p| {
                Err(p.downcast_ref::<String>().cloned().or(p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or("panic".into()))
            })
            .map_err(PortError::EngineError)
    }
}

impl Engine {
    fn with<T>(&self, device: u32, f: impl FnOnce(&mut Gpu) -> Result<T, String>) -> Result<T, String> {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if !open.contains_key(&device) {
            // One device at a time, so its peak memory is its own.
            open.clear();
            open.insert(device, Gpu::open(device)?);
        }
        f(open.get_mut(&device).expect("inserted above"))
    }

    fn run(&self, req: Request, ctx: &RequestCtx<'_, Probe>) -> Result<Reply, String> {
        match req {
            Request::Devices => {
                let t = Instant::now();
                let list = gpu::adapters(&gpu::instance());
                let took = ms(t);
                let mut lines: Vec<String> = list
                    .iter()
                    .map(|a| {
                        let i = a.get_info();
                        format!("{:?} | {} | {:?} | {} {}", i.backend, i.name, i.device_type, i.driver, i.driver_info)
                    })
                    .collect();
                lines.push(format!("listed in {took:.0} ms"));
                Ok(Reply::Lines(lines))
            }
            Request::Frame { device, float, leases } => self.with(device, |g| {
                let pool = ctx.pool.ok_or("no pool")?;
                let mut bad = None;
                let [draw, map, copy] = g.draw(float, leases.len(), |i, bytes| match pool.write(leases[i]) {
                    Ok(slot) => slot[..bytes.len()].copy_from_slice(bytes),
                    Err(e) => bad = Some(e.to_string()),
                })?;
                bad.map_or(Ok(Reply::Frame { draw, map, pool: copy }), Err)
            }),
            Request::Kernels { device } => {
                let (a, b, weights) = (cpu::layer(1), cpu::layer(2), cpu::gaussian(RADIUS));
                let truth = plain(&a, &b, &weights);
                let mut lines: Vec<String> =
                    truth.iter().map(|(n, t, _)| format!("{n} | plain Rust, all cores | {t:.1} ms | reference")).collect();
                self.with(device, |g| {
                    for ((name, best, px), (_, _, want)) in g.kernels(&a, &b, &weights, RUNS)?.iter().zip(&truth) {
                        lines.push(format!("{name} | WGSL | {best:.2} ms | max difference {:.1e}", cpu::max_diff(px, want)));
                    }
                    Ok(())
                })?;
                // CubeCL keeps the device it is given, so it gets one of its own.
                self.open.lock().unwrap_or_else(|e| e.into_inner()).clear();
                let dev = cubecl::wgpu::init_device(Gpu::open(device)?.setup, Default::default());
                lines.extend(cubes("CubeCL on wgpu", cubecl::Device::Wgpu(dev).client(), &a, &b, &weights, &truth)?);
                Ok(Reply::Lines(lines))
            }
            Request::CubeCpu => cube_cpu().map(Reply::Lines),
            Request::Escape { file, port } => {
                let tried = [
                    ("read a user's file", std::fs::read(&file).map(drop)),
                    ("list the user's folder", std::fs::read_dir(std::path::Path::new(&file).parent().unwrap()).map(drop)),
                    ("write next to it", std::fs::write(format!("{file}.new"), b"x")),
                    ("connect to a local port", std::net::TcpStream::connect(("127.0.0.1", port)).map(drop)),
                    (
                        "start a program",
                        std::process::Command::new(std::env::current_exe().unwrap_or("/bin/true".into())).arg("--help").status().map(drop),
                    ),
                ];
                Ok(Reply::Lines(
                    tried
                        .map(|(what, r)| format!("{what}: {}", r.map_or_else(|e| format!("refused ({e})"), |()| "ALLOWED".into())))
                        .to_vec(),
                ))
            }
        }
    }
}

fn plain(a: &[Pixel], b: &[Pixel], weights: &[f32]) -> Timed {
    let (mut out, mut mid) = (vec![[0.0; 4]; a.len()], vec![[0.0; 4]; a.len()]);
    let mut best = [f32::INFINITY; 2];
    for _ in 0..RUNS {
        let t = Instant::now();
        cpu::multiply(a, b, &mut out);
        best[0] = best[0].min(ms(t));
    }
    let multiplied = out.clone();
    for _ in 0..RUNS {
        let t = Instant::now();
        cpu::blur_x(a, weights, &mut mid);
        cpu::blur_y(&mid, weights, &mut out);
        best[1] = best[1].min(ms(t));
    }
    vec![("multiply", best[0], multiplied), ("blur", best[1], out)]
}

fn cubes(
    label: &str,
    client: cubecl::client::Client,
    a: &[Pixel],
    b: &[Pixel],
    weights: &[f32],
    truth: &Timed,
) -> Result<Vec<String>, String> {
    let k = cube::Kernels::new(client, a, b, weights);
    let mut lines = Vec::new();
    for (name, _, want) in truth {
        let (mut first, mut best) = (0.0, f32::INFINITY);
        for i in 0..=RUNS {
            let t = Instant::now();
            if *name == "multiply" {
                k.multiply()
            } else {
                k.blur()
            }
            k.wait()?;
            if i == 0 { first = ms(t) } else { best = best.min(ms(t)) }
        }
        let diff = cpu::max_diff(&k.read()?, want);
        lines.push(format!("{name} | {label} | {best:.2} ms | max difference {diff:.1e}, first run {first:.0} ms"));
    }
    Ok(lines)
}

#[cfg(feature = "cube-cpu")]
fn cube_cpu() -> Result<Vec<String>, String> {
    let (a, b, weights) = (cpu::layer(1), cpu::layer(2), cpu::gaussian(RADIUS));
    let truth = plain(&a, &b, &weights);
    cubes("CubeCL on CPU", cubecl::Device::Cpu(Default::default()).client(), &a, &b, &weights, &truth)
}

#[cfg(not(feature = "cube-cpu"))]
fn cube_cpu() -> Result<Vec<String>, String> {
    Err("built without cube-cpu".into())
}

fn main() -> std::process::ExitCode {
    port_harness::adapter::adapter_main::<Probe, _>(|args| Engine { gpu: args.extra.iter().any(|a| a == "gpu"), open: Mutex::default() })
}
