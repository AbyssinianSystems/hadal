// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A pen on Tyrian's canvas in the real window, played through Windows itself. It skips a tablet's driver, so
//! it says nothing about a real pen. The process is then killed, and what its crash journal kept is what the
//! pen painted.
#![cfg(windows)]

mod common;

use abyss_hadal_app::{Images, program};
use abyss_hadal_core::{Config, Invocation, Shell, Value};
use abyss_hadal_port_image_host::ImageHost;
use brush_model::text::read_points;
use common::apps;
use pen_input::inject::{Pen, Pose, Step};
use port_harness::conformance::AdapterBinary;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

static IMAGE: AdapterBinary =
    AdapterBinary::new("abyss-hadal-adapter-image", "hadal-adapter-image", "HADAL_ADAPTER_IMAGE_BIN", env!("CARGO_MANIFEST_DIR"));

/// Bigger than the canvas, so that a pen anywhere on it is over the picture.
const START: &str = r#"hadal {
  required_commands {
    hadal  = 9
    tyrian = 1
    brush  = 1
  }
}
command "tyrian.new" {
  width  = 4000
  height = 3000
}
command "view.set" {
  x    = 2000
  y    = 1500
  zoom = 1
}
command "brush.size" {
  value = 60
}
command "brush.drive" {
  setting = "size"
  input   = "pressure"
}
command "tool.brush" {}
"#;

/// Hadal in its window, killed when the test ends, however it does.
struct Hadal(Child);

impl Drop for Hadal {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(t) = ready() {
            return t;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "waited a minute for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn log(state: &Path) -> String {
    let files = std::fs::read_dir(state.join("logs")).into_iter().flatten().flatten();
    files.filter_map(|f| std::fs::read(f.path()).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()).collect()
}

/// Places in the window's content, which start on the canvas and stay there.
fn stroke(pen: &Pen, y: i32, pressure: impl Fn(i32) -> u32) {
    let pose = |i: i32| Pose { at: [300 + i * 10, y], pressure: pressure(i), tilt: [0, 45], rotation: 90 };
    let wait = || std::thread::sleep(Duration::from_millis(4));
    pen.play(Step::Hover, pose(0)).unwrap();
    wait();
    pen.play(Step::Down, pose(0)).unwrap();
    for i in 1..=30 {
        wait();
        pen.play(Step::Move, pose(i)).unwrap();
    }
    wait();
    pen.play(Step::Up, pose(30)).unwrap();
}

#[test]
fn a_pen_paints_with_pressure_and_tilt_in_the_window() {
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    let adapters = IMAGE.path().unwrap().parent().unwrap().to_path_buf();
    std::fs::write(d.path().join("start.hcl"), START).unwrap();
    let mut c = common::hadal();
    c.current_dir(d.path()).args(["--run", "start.hcl"]).env("HADAL_ADAPTER_DIR", &adapters);
    c.env("HADAL_CONFIG_DIR", &state).env("HADAL_STATE_DIR", &state).env("HADAL_CACHE_DIR", &state);
    c.env_remove("HADAL_LOG").env_remove("RUST_LOG").stdout(Stdio::null());
    let mut hadal = Hadal(c.spawn().unwrap());

    wait_for("the pen's reader", || {
        assert!(hadal.0.try_wait().unwrap().is_none(), "Hadal ended:\n{}", log(&state));
        log(&state).contains("pen input (beta) is listening").then_some(())
    });
    let pen = wait_for("the window", || Pen::over_process(hadal.0.id())).unwrap();
    // The first pixels of the document, which make the canvas.
    std::thread::sleep(Duration::from_secs(5));
    stroke(&pen, 300, |i| 100 + i as u32 * 30);
    stroke(&pen, 500, |_| 1024);
    std::thread::sleep(Duration::from_secs(3));
    let log = log(&state);
    drop(hadal);

    let manifest = adapters.join("hadal-adapter-image.toml");
    let images: Arc<dyn Images> = Arc::new(ImageHost::from_manifest(manifest));
    let (programs, problems) = program::find(&apps::folder(), env!("CARGO_PKG_VERSION"), Some(&images));
    assert_eq!(problems, [""; 0]);
    let config = Config { documents_dir: Some(state.join("documents")), journal: true, ..Config::default() };
    let (mut s, warning) = Shell::with_programs(config, vec![], programs);
    assert_eq!((warning, s.recoveries().len()), (None, 1), "{log}");
    s.run(&Invocation::new("doc.recover")).unwrap();
    let strokes: Vec<_> = s
        .history()
        .0
        .iter()
        .filter(|e| e.invocation.id == "brush.stroke")
        .map(|e| match &e.invocation.args["points"] {
            Value::Text(p) => read_points(p).unwrap(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(strokes.len(), 2, "one for each movement of the pen:\n{log}");
    for (points, pressure) in strokes.iter().zip([|i: usize| (100 + i * 30) as f32 / 1024.0, |_| 1.0]) {
        assert_eq!(points.len(), 31, "all that the pen did between two frames: {points:?}");
        for (i, p) in points.iter().enumerate() {
            let near = |a: f32, b: f32| (a - b).abs() < 0.01;
            assert!(near(p.pressure, pressure(i)), "{i}: {p:?}");
            assert!(near(p.tilt, 0.5) && near(p.tilt_direction, 0.25) && near(p.rotation, 0.25), "{p:?}");
        }
        assert!(points.windows(2).all(|p| p[0].x < p[1].x && p[0].time <= p[1].time), "{points:?}");
    }

    // The pressure is in the pixels: the line is as thick as the pen pressed.
    let image = s.active_doc().unwrap().image().unwrap();
    let thick =
        |p: &brush_model::Point| (-50..=50).filter(|dy| image.pyramid.pixel(0, p.x as i64, p.y as i64 + dy)[3] > 128).count() as f32;
    let [light, middle, firm] = [4, 15, 26].map(|i| thick(&strokes[0][i]));
    assert!(light < middle && middle < firm, "{light} {middle} {firm}");
    let full = thick(&strokes[1][15]);
    assert!((middle / full - strokes[0][15].pressure).abs() < 0.15, "{middle} of {full}");
}
