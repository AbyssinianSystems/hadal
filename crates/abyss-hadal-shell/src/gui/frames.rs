// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Connects the frame watchdog (`abyss_hadal_core::frames`, ADR-030) to the window: acquire and
//! present times from wgpu's own spans, long frames to the log, and the `--bench` breakdown.

use abyss_hadal_core::frames::{Frame, Frames, Phase, Report};
use abyss_hadal_log::{Extras, SpanProbe};
// Exists only with the feature that makes wgpu emit spans, so losing it fails the build.
use profiling::tracing as _;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// wgpu-core's span names (`present.rs`). iced calls both inside its own present, so nothing in
/// this crate can time them directly. `the_probe_names_spans_wgpu_has` pins them.
const ACQUIRE: &str = "Surface::get_current_texture";
const PRESENT: &str = "Surface::present";

/// The watchdog for this process's window, and what the log setup needs to feed it. Call before
/// logging starts.
pub fn watch() -> (Extras, Arc<Frames>) {
    let (tx, rx) = channel();
    let frames = Arc::new(Frames::new(Some(tx)));
    if let Err(e) = std::thread::Builder::new().name("hadal-frames".into()).spawn(move || log_reports(rx)) {
        // Frames are still kept for `app.save_frame_times`.
        eprintln!("long frames will not be logged: cannot start a thread: {e}");
    }
    let sink = frames.clone();
    let probe =
        SpanProbe { krate: "wgpu_core", names: &[ACQUIRE, PRESENT], sink: Box::new(move |name, start, end| note(&sink, name, start, end)) };
    let trace = std::env::var_os("HADAL_TRACE").filter(|p| !p.is_empty()).map(Into::into);
    (Extras { probe: Some(probe), trace }, frames)
}

fn note(frames: &Frames, name: &str, start: Instant, end: Instant) {
    match name {
        ACQUIRE => frames.acquire(start, end),
        PRESENT => frames.present(start, end),
        _ => {}
    }
}

/// On a thread of its own: a report is made inside the log subscriber, which must not log.
fn log_reports(reports: Receiver<Report>) {
    for r in reports {
        // Info, so it lands in the log file and not on stderr.
        tracing::info!("{r}");
    }
}

/// The end of a `--bench` run, by phase. These intervals run from present to present, so they
/// differ a little from the ones measured on iced's `frames()` event.
pub fn print_bench(frames: &[Frame]) {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    if frames.is_empty() {
        println!("frame phases: none recorded (not drawn through wgpu)");
        return;
    }
    println!("frame phases, ms, present to present ({} frames):", frames.len());
    let row = |name: &str, v: Vec<f64>| {
        if let Some(s) = gpu_canvas::bench::stats(v) {
            println!("  {name}: {s}");
        }
    };
    row("total", frames.iter().map(|f| ms(f.total)).collect());
    for p in Phase::ALL {
        row(p.name(), frames.iter().map(|f| ms(f.phase(p))).collect());
    }
    let slow: Vec<String> = frames
        .iter()
        .filter(|f| ms(f.total) > 25.0)
        .map(|f| {
            let parts: Vec<String> = Phase::ALL.iter().map(|p| format!("{} {:.1}", p.name(), ms(f.phase(*p)))).collect();
            format!(
                "  {}: {:.0} ms, mostly {} ({}; prepare {:.1}, {} uploads)",
                f.number,
                ms(f.total),
                f.mostly().name(),
                parts.join(" "),
                ms(f.prepare),
                f.uploads
            )
        })
        .collect();
    println!("frames over 25 ms by phase:{}", if slow.is_empty() { " none".into() } else { format!("\n{}", slow.join("\n")) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A wgpu upgrade that renames these spans would silently leave the watchdog with no frames.
    /// They only fire with a real window surface, so this reads the wgpu-core source being built.
    #[test]
    fn the_probe_names_spans_wgpu_has() {
        let rustc = Command::new("rustc").arg("-vV").output().unwrap();
        let rustc = String::from_utf8(rustc.stdout).unwrap();
        let host = rustc.lines().find_map(|l| l.strip_prefix("host: ")).unwrap();
        // This platform only: crates for the others may not be downloaded.
        let out = Command::new(env!("CARGO"))
            .args(["metadata", "--format-version", "1", "--offline", "--locked", "--filter-platform", host])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(out.stdout).unwrap();
        // `"manifest_path":".../wgpu-core-27.0.3/Cargo.toml"`; on Windows with escaped backslashes.
        let manifest = text
            .split(r#""manifest_path":""#)
            .skip(1)
            .filter_map(|s| s.split('"').next())
            .find(|p| {
                p.rsplit(['/', '\\'])
                    .find(|c| !c.is_empty() && *c != "Cargo.toml")
                    .is_some_and(|d| d.strip_prefix("wgpu-core-").is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())))
            })
            .expect("wgpu-core in the dependency tree")
            .replace("\\\\", "\\");
        let src = std::fs::read_to_string(std::path::Path::new(&manifest).with_file_name("src").join("present.rs")).unwrap();
        for name in [ACQUIRE, PRESENT] {
            assert!(src.contains(&format!("profiling::scope!(\"{name}\")")), "wgpu-core no longer has a `{name}` scope");
        }
    }

    #[test]
    fn wgpu_spans_become_frames() {
        let frames = Frames::default();
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        note(&frames, ACQUIRE, at(0), at(20));
        assert!(frames.recent().is_empty(), "a frame ends at its present");
        note(&frames, PRESENT, at(25), at(26));
        let f = &frames.recent()[0];
        assert_eq!([Phase::Acquire, Phase::Render, Phase::Present].map(|p| f.phase(p).as_millis()), [20, 5, 1]);
    }
}
