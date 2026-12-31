// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tyrian in the suite, end to end: `hadal run` with Tyrian and the real adapters, each in its own process. What
//! each command does to the pixels is tested in Tyrian's own repository.

mod common;

use abyss_hadal_app::{Images, program};
use abyss_hadal_core::schema::Schema;
use abyss_hadal_core::{Config, Invocation, Job, Shell, Value};
use abyss_hadal_port_image_host::ImageHost;
use brush_model::Point;
use common::apps;
use port_harness::conformance::AdapterBinary;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

const W: u32 = 300;
const H: u32 = 270;
const GAMMA: u32 = 80_000;

static IMAGE: AdapterBinary =
    AdapterBinary::new("abyss-hadal-adapter-image", "hadal-adapter-image", "HADAL_ADAPTER_IMAGE_BIN", env!("CARGO_MANIFEST_DIR"));

/// Runs `hadal` in `dir`, which also holds its state, and returns what it printed.
fn hadal(dir: &Path, args: &[&str]) -> String {
    let image = IMAGE.path().unwrap();
    let adapters = image.parent().unwrap();
    assert_eq!(adapters, apps::folder(), "hadal and Tyrian look for their adapters in one folder");
    let state = dir.join("state");
    let mut c = common::hadal();
    c.current_dir(dir).args(args).env("HADAL_ADAPTER_DIR", adapters);
    c.env("HADAL_CONFIG_DIR", &state).env("HADAL_STATE_DIR", &state).env("HADAL_CACHE_DIR", &state);
    let out = c.env_remove("HADAL_LOG").env_remove("RUST_LOG").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{args:?}:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
    text
}

fn run(dir: &Path, commands: &str) -> String {
    run_with(dir, 1, commands)
}

/// [`run`] with a version of the command set `tyrian`.
fn run_with(dir: &Path, tyrian: u32, commands: &str) -> String {
    let file = format!("hadal {{\n  required_commands {{\n    hadal  = 1\n    tyrian = {tyrian}\n    brush  = 1\n  }}\n}}\n{commands}");
    std::fs::write(dir.join("run.hcl"), file).unwrap();
    hadal(dir, &["run", "run.hcl"])
}

/// An opaque 16-bit picture, bigger than one tile each way.
fn sample(x: u32, y: u32) -> [u16; 3] {
    [(x * 218) as u16, (y * 242) as u16, ((x ^ y) * 100) as u16]
}

fn picture(path: &Path) {
    let mut info = png::Info::with_size(W, H);
    info.color_type = png::ColorType::Rgb;
    info.bit_depth = png::BitDepth::Sixteen;
    info.source_gamma = Some(png::ScaledFloat::from_scaled(GAMMA));
    let px: Vec<u8> = (0..H).flat_map(|y| (0..W).flat_map(move |x| sample(x, y))).flat_map(u16::to_be_bytes).collect();
    let e = png::Encoder::with_info(std::fs::File::create(path).unwrap(), info).unwrap();
    e.write_header().unwrap().write_image_data(&px).unwrap();
}

struct Png {
    size: (u32, u32),
    depth: png::BitDepth,
    gamma: Option<u32>,
    srgb: bool,
    bytes: Vec<u8>,
}

fn read(path: PathBuf) -> Png {
    let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let mut r = png::Decoder::new(file).read_info().unwrap();
    let mut bytes = vec![0; r.output_buffer_size().unwrap()];
    r.next_frame(&mut bytes).unwrap();
    let info = r.info();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    Png {
        size: (info.width, info.height),
        depth: info.bit_depth,
        gamma: info.gama_chunk.map(|g| g.into_scaled()),
        srgb: info.srgb.is_some(),
        bytes,
    }
}

#[test]
fn an_image_opens_is_edited_in_layers_and_exports_the_right_pixels() {
    let d = tempfile::tempdir().unwrap();
    picture(&d.path().join("in.png"));
    let out = run(
        d.path(),
        r##"
command "file.open" {
  path = "in.png"
}
command "tyrian.add_fill_layer" {
  color = "#3080C0"
}
command "tyrian.set_layer_opacity" {
  layer   = 2
  opacity = 0.5
}
command "tyrian.add_fill_layer" {
  color = "#FF8040"
}
command "tyrian.set_layer_blend" {
  layer = 3
  mode  = "multiply"
}
command "tyrian.add_fill_layer" {
  color = "#00FF00"
}
command "tyrian.set_layer_visible" {
  layer   = 4
  visible = false
}
command "file.export" {
  path = "out/edited.png"
}
command "app.engine_status" {}
"##,
    );
    assert!(out.contains("doc 1 in.png (tyrian): layers=4 ") && out.contains(&format!("pixels={W}x{H}")), "{out}");
    let status = out.lines().find(|l| l.contains("app.engine_status")).unwrap();
    for port in ["raster", "image"] {
        assert!(status.contains(&format!("{port}: up, pid ")), "each engine has its own process: {status}");
    }

    let png = read(d.path().join("out/edited.png"));
    assert_eq!((png.size, png.depth, png.gamma, png.srgb), ((W, H), png::BitDepth::Sixteen, Some(GAMMA), false));
    let half = [0x30, 0x80, 0xC0].map(|v| f64::from(v) / 255.0);
    let times = [0xFF, 0x80, 0x40].map(|v| f64::from(v) / 255.0);
    for (i, px) in png.bytes.as_chunks::<8>().0.iter().enumerate() {
        let (x, y) = (i as u32 % W, i as u32 / W);
        let got = [0, 2, 4, 6].map(|c| f64::from(u16::from_be_bytes([px[c], px[c + 1]])));
        let from = sample(x, y).map(|v| f64::from(v) / 65535.0);
        for c in 0..3 {
            let want = (from[c] * 0.5 + half[c] * 0.5) * times[c] * 65535.0;
            assert!((got[c] - want).abs() <= 1.0, "pixel {x},{y} channel {c} is {}, not {want}", got[c]);
        }
        assert_eq!(got[3], 65535.0);
    }
}

#[test]
fn a_blank_canvas_is_created_and_exported() {
    let d = tempfile::tempdir().unwrap();
    let out = run(
        d.path(),
        "command \"tyrian.new\" {\n  width  = 40\n  height = 30\n}\ncommand \"tyrian.add_fill_layer\" {\n  color = \"#3080C0\"\n}\ncommand \"file.export\" {\n  path = \"new.png\"\n}\n",
    );
    assert!(out.contains("doc 1 Untitled (tyrian): layers=2 "), "{out}");
    let png = read(d.path().join("new.png"));
    assert_eq!((png.size, png.depth, png.srgb), ((40, 30), png::BitDepth::Eight, true));
    assert!(png.bytes.as_chunks::<4>().0.iter().all(|px| *px == [0x30, 0x80, 0xC0, 255]));
}

#[test]
fn strokes_are_exported_and_undone() {
    let d = tempfile::tempdir().unwrap();
    let stroke = |brush: &str| {
        format!("command \"brush.stroke\" {{\n  layer  = \"2\"\n  brush  = \"{brush}\"\n  points = \"10,15,1 30,15,1\"\n}}\n")
    };
    let file = [
        "command \"tyrian.new\" {\n  width  = 40\n  height = 30\n}\ncommand \"tyrian.add_layer\" {}\n",
        &stroke("size=10 hardness=1 color=1,0,0"),
        &stroke("size=4 hardness=1 mode=erase"),
        "command \"file.export\" {\n  path = \"both.png\"\n}\ncommand \"history.undo\" {}\ncommand \"file.export\" {\n  path = \"one.png\"\n}\n",
    ];
    run(d.path(), &file.concat());
    let at = |file: &str, x: usize, y: usize| read(d.path().join(file)).bytes.as_chunks::<4>().0[y * 40 + x];
    assert_eq!((at("one.png", 20, 15), at("one.png", 20, 18), at("one.png", 20, 25)), ([255, 0, 0, 255], [255, 0, 0, 255], [0; 4]));
    assert_eq!((at("both.png", 20, 15)[3], at("both.png", 20, 18)), (0, [255, 0, 0, 255]));
}

#[test]
fn a_painted_mask_hides_in_the_export() {
    let d = tempfile::tempdir().unwrap();
    let file = [
        "command \"tyrian.new\" {\n  width  = 40\n  height = 30\n}\ncommand \"tyrian.add_fill_layer\" {\n  color = \"#3080C0\"\n}\n",
        "command \"tyrian.add_mask\" {\n  layer = 2\n}\n",
        "command \"brush.stroke\" {\n  layer  = \"2\"\n  mask   = 0\n  brush  = \"size=10 hardness=1\"\n  points = \"10,15,1 30,15,1\"\n}\n",
        "command \"file.export\" {\n  path = \"masked.png\"\n}\n",
        "command \"tyrian.invert_mask\" {\n  layer = 2\n}\ncommand \"file.export\" {\n  path = \"inverted.png\"\n}\n",
        "command \"tyrian.set_mask_enabled\" {\n  layer   = 2\n  enabled = false\n}\ncommand \"file.export\" {\n  path = \"off.png\"\n}\n",
    ];
    run_with(d.path(), 3, &file.concat());
    // On the stroke, and beside it.
    let at = |file: &str| {
        let png = read(d.path().join(file));
        [15, 25].map(|y| png.bytes.as_chunks::<4>().0[y * 40 + 20])
    };
    let fill = [0x30, 0x80, 0xC0, 255];
    assert_eq!(at("masked.png").map(|px| px[3]), [0, 255]);
    assert_eq!((at("masked.png")[1], at("inverted.png")[0], at("inverted.png")[1][3]), (fill, fill, 0));
    assert_eq!(at("off.png"), [fill; 2]);
}

#[test]
fn a_layer_is_moved_scaled_and_turned_in_the_export() {
    let d = tempfile::tempdir().unwrap();
    let on_layer = |id: &str, args: &str| format!("command \"tyrian.{id}\" {{\n  layer = 1\n{args}}}\n");
    let export = |file: &str| format!("command \"file.export\" {{\n  path = \"{file}\"\n}}\n");
    let file = [
        "command \"tyrian.new\" {\n  width  = 40\n  height = 30\n}\n".into(),
        // One hard dab, 6 wide, with its middle at 10, 10.
        "command \"brush.stroke\" {\n  layer  = \"1\"\n  brush  = \"size=6 hardness=1 color=1,0,0\"\n  points = \"10,10,1\"\n}\n".into(),
        on_layer("move_layer_by", "  x = 10\n  y = 5\n"),
        export("moved.png"),
        on_layer("scale_layer", "  width = 2\n  x = 20\n  y = 15\n"),
        export("scaled.png"),
        on_layer("rotate_layer", "  degrees = 90\n  x = 10\n  y = 15\n"),
        export("turned.png"),
    ];
    run_with(d.path(), 4, &file.concat());
    // Whether there is paint at each place.
    let paint = |file: &str, at: [(usize, usize); 3]| {
        let png = read(d.path().join(file));
        at.map(|(x, y)| png.bytes.as_chunks::<4>().0[y * 40 + x][3] > 128)
    };
    assert_eq!(paint("moved.png", [(10, 10), (20, 15), (24, 15)]), [false, true, false]);
    assert_eq!(paint("scaled.png", [(20, 15), (24, 15), (28, 15)]), [true, true, false]);
    assert_eq!(paint("turned.png", [(20, 15), (10, 24), (10, 18)]), [false, true, false]);
}

#[test]
fn the_image_is_cropped_resized_and_turned_in_the_export() {
    let d = tempfile::tempdir().unwrap();
    picture(&d.path().join("in.png"));
    let export = |file: &str| format!("command \"file.export\" {{\n  path = \"{file}\"\n}}\n");
    let file = [
        "command \"file.open\" {\n  path = \"in.png\"\n}\n".into(),
        "command \"tyrian.crop\" {\n  x      = 100\n  y      = 50\n  width  = 120\n  height = 80\n}\n".into(),
        export("cropped.png"),
        "command \"tyrian.rotate_image\" {\n  degrees = 90\n}\n".into(),
        export("turned.png"),
        "command \"file.save_as\" {\n  path = \"doc\"\n}\ncommand \"file.close\" {}\ncommand \"file.open\" {\n  path = \"doc.tyr\"\n}\n"
            .into(),
        export("reopened.png"),
        "command \"tyrian.resize_image\" {\n  width = 40\n}\n".into(),
        export("small.png"),
        "command \"tyrian.resize_canvas\" {\n  width  = 50\n  height = 60\n  anchor = \"top-left\"\n}\n".into(),
        "command \"tyrian.flip_image\" {\n  direction = \"horizontal\"\n}\n".into(),
        export("wide.png"),
    ];
    run_with(d.path(), 5, &file.concat());
    let png = |name: &str| read(d.path().join(name));
    let pixel = |p: &Png, x: u32, y: u32| {
        let px = &p.bytes.as_chunks::<8>().0[(y * p.size.0 + x) as usize];
        [0, 2, 4, 6].map(|c| u16::from_be_bytes([px[c], px[c + 1]]))
    };
    let (cropped, turned) = (png("cropped.png"), png("turned.png"));
    assert_eq!((cropped.size, turned.size), ((120, 80), (80, 120)));
    for (x, y) in [(0, 0), (119, 0), (60, 41), (119, 79)] {
        let [r, g, b] = sample(100 + x, 50 + y);
        assert_eq!(pixel(&cropped, x, y), [r, g, b, 65535], "{x},{y}");
        let there = pixel(&turned, 79 - y, x);
        assert!(there.iter().zip([r, g, b, 65535]).all(|(a, b)| a.abs_diff(b) <= 2), "{x},{y}: {there:?}");
    }
    assert!(png("reopened.png").bytes == turned.bytes);
    let (small, wide) = (png("small.png"), png("wide.png"));
    assert_eq!((small.size, wide.size), ((40, 60), (50, 60)));
    assert_eq!((pixel(&wide, 0, 30)[3], pixel(&wide, 30, 30)[3]), (65535, 65535), "what the crop cut off is there again");
}

/// The brush in hand as the Brush panel makes it, with a tip and a grain from files.
#[test]
fn the_pointer_paints_with_a_tip_and_a_grain_from_image_files() {
    let d = tempfile::tempdir().unwrap();
    let grey = |name: &str, light: fn(usize, usize) -> bool| {
        let path = d.path().join(name);
        let mut e = png::Encoder::new(std::fs::File::create(&path).unwrap(), 32, 32);
        e.set_color(png::ColorType::Grayscale);
        let px: Vec<u8> = (0..32 * 32).map(|i| if light(i % 32, i / 32) { 255 } else { 0 }).collect();
        e.write_header().unwrap().write_image_data(&px).unwrap();
        Value::Text(path.display().to_string())
    };
    hadal(d.path(), &["commands"]);
    let mut s = shell(d.path());
    s.run(&Invocation::new("tyrian.new").arg("width", Value::Int(100)).arg("height", Value::Int(100))).unwrap();
    s.run(&Invocation::new("brush.size").arg("value", Value::Float(64.0))).unwrap();
    let dab = |s: &mut Shell, x: f32| {
        let jobs = s.begin_stroke(Point::new(x, 50.0, 0.0), 1).unwrap();
        finish(s, jobs);
        let (r, jobs) = s.end_stroke().unwrap();
        r.unwrap();
        finish(s, jobs);
        let image = s.active_doc().unwrap().image().unwrap();
        // Left and right of the middle, above and below it.
        let alpha = |dx: f32, y| image.pyramid.pixel(0, (x + dx) as i64, y)[3];
        let seen = [alpha(-12.0, 38), alpha(12.0, 38), alpha(-12.0, 62), alpha(12.0, 62)].map(|a| a > 128);
        s.run(&Invocation::new("history.undo")).unwrap();
        seen
    };
    assert_eq!(dab(&mut s, 50.0), [true; 4], "a round tip");
    s.run(&Invocation::new("brush.tip").arg("image", grey("left.png", |x, _| x < 16))).unwrap();
    assert_eq!(dab(&mut s, 50.0), [true, false, true, false], "the left half of the tip");
    // Three canvas pixels for each of the picture's, so its upper half ends at 48.
    let grain = Invocation::new("brush.grain_image").arg("image", grey("top.png", |_, y| y < 16)).arg("scale", Value::Float(3.0));
    s.run(&grain).unwrap();
    assert_eq!(dab(&mut s, 50.0), [true, false, false, false], "through the upper half of the grain");
}

/// Runs jobs and those that follow, as the window's threads do.
fn finish(s: &mut Shell, mut jobs: Vec<Job>) {
    while let Some(job) = jobs.pop() {
        let (r, more) = s.finish(job.run());
        r.unwrap();
        jobs.extend(more);
    }
}

fn kill(pid: u32) {
    let pid = pid.to_string();
    let mut c = if cfg!(windows) { Command::new("taskkill") } else { Command::new("kill") };
    let out = c.args(if cfg!(windows) { ["/F", "/PID", &pid] } else { ["-s", "KILL", &pid] }).output().unwrap();
    assert!(out.status.success(), "{out:?}");
}

/// A shell with the apps. `hadal` has run, so the image adapter has its manifest.
fn shell(documents: &Path) -> Shell {
    shell_with(Config { documents_dir: Some(documents.into()), ..Config::default() })
}

fn shell_with(config: Config) -> Shell {
    let manifest = IMAGE.path().unwrap().with_file_name("hadal-adapter-image.toml");
    let images: Arc<dyn Images> = Arc::new(ImageHost::from_manifest(manifest));
    let (programs, problems) = program::find(&apps::folder(), env!("CARGO_PKG_VERSION"), Some(&images));
    assert_eq!(problems, [""; 0]);
    let (s, warning) = Shell::with_programs(config, vec![], programs);
    assert_eq!(warning, None);
    s
}

/// What the canvas shows after a stroke of the pointer, in whose middle the engine may die.
fn painted(documents: &Path, killed: bool) -> Vec<[u8; 4]> {
    let mut s = shell(documents);
    s.run(&Invocation::new("tyrian.new").arg("width", Value::Int(600)).arg("height", Value::Int(300))).unwrap();
    s.run(&Invocation::new("brush.use").arg("brush", Value::Text("size=60 smudge=0.3 color=1,0,0".into()))).unwrap();
    let point = |i: u8| Point::new(f32::from(i) * 25.0, 150.0, f32::from(i) * 8.0);
    let jobs = s.begin_stroke(point(0), 7).unwrap();
    finish(&mut s, jobs);
    for i in 1..24 {
        if i == 12 && killed {
            kill(s.engine_pid("raster").unwrap());
        }
        let jobs = s.add_to_stroke(&[point(i)]);
        finish(&mut s, jobs);
    }
    let (r, jobs) = s.end_stroke().unwrap();
    r.unwrap();
    finish(&mut s, jobs);
    assert_eq!(s.engines().iter().find(|e| e.port == "raster").unwrap().health.restarts, u32::from(killed));
    assert_eq!(s.history().0.len(), 1);
    let image = s.active_doc().unwrap().image().unwrap();
    (0..300).flat_map(|y| (0..600).map(move |x| (x, y))).map(|(x, y)| image.pyramid.pixel(0, x, y)).collect()
}

#[test]
fn an_engine_that_dies_during_a_stroke_loses_none_of_it() {
    let d = tempfile::tempdir().unwrap();
    // Writes the manifests next to the adapters.
    hadal(d.path(), &["commands"]);
    let whole = painted(d.path(), false);
    assert!(whole[150 * 600 + 550][0] > 200, "the stroke is there");
    assert!(painted(d.path(), true) == whole);
}

/// Tide's cache key has to change with either engine (ADR-028).
#[test]
fn the_raster_engine_names_the_image_engine_too() {
    let d = tempfile::tempdir().unwrap();
    let schema = Schema::parse(&hadal(d.path(), &["commands", "--json", "--engines"])).unwrap();
    let raster = schema.engines.iter().find(|e| e.port == "raster").unwrap();
    let version = raster.version.as_deref().unwrap_or_else(|| panic!("{raster:?}"));
    assert!(version.contains("tyrian-adapter-raster") && version.contains("hadal-adapter-image"), "{version}");
}

/// Strokes with a tip from a file, painted in a window that journals, in a document that is saved or not.
fn paint_document(s: &mut Shell, dir: &Path, name: &str, saved: bool) {
    s.run(&Invocation::new("tyrian.new").arg("width", Value::Int(300)).arg("height", Value::Int(300))).unwrap();
    s.run(&Invocation::new("tyrian.add_layer").arg("name", Value::Text(name.into()))).unwrap();
    let tip = dir.join("tip.png");
    picture(&tip);
    s.run(&Invocation::new("brush.use").arg("brush", Value::Text("size=50 color=1,0,0".into()))).unwrap();
    s.run(&Invocation::new("brush.tip").arg("image", Value::Text(tip.display().to_string()))).unwrap();
    for i in 0..6u8 {
        if i == 4 && saved {
            let path = Value::Text(dir.join(name).display().to_string());
            s.run(&Invocation::new("file.save_as").arg("path", path)).unwrap();
        }
        let at = |j: u8| Point::new(f32::from(i) * 40.0 + f32::from(j), 100.0 + f32::from(j) * 9.0, f32::from(j) * 8.0);
        let jobs = s.begin_stroke(at(0), i.into()).unwrap();
        finish(s, jobs);
        let jobs = s.add_to_stroke(&(1..9).map(at).collect::<Vec<_>>());
        finish(s, jobs);
        let (r, jobs) = s.end_stroke().unwrap();
        r.unwrap();
        finish(s, jobs);
    }
    std::fs::remove_file(tip).unwrap();
}

fn journalling(dir: &Path) -> Shell {
    shell_with(Config { documents_dir: Some(dir.join("documents")), journal: true, ..Config::default() })
}

fn canvas(s: &Shell) -> Vec<[u8; 4]> {
    let image = s.active_doc().unwrap().image().unwrap();
    (0..300).flat_map(|y| (0..300).map(move |x| (x, y))).map(|(x, y)| image.pyramid.pixel(0, x, y)).collect()
}

/// Not a test: the process that `strokes_survive_a_killed_hadal` kills.
#[test]
#[ignore = "child process of the kill test"]
fn painting_sleeper() {
    let Some(dir) = std::env::var_os("HADAL_PAINTING_DIR").map(PathBuf::from) else { return };
    let mut s = journalling(&dir);
    for (name, saved) in [("loose", false), ("kept", true)] {
        paint_document(&mut s, &dir, name, saved);
        std::fs::write(dir.join(format!("{name}.rgba")), canvas(&s).concat()).unwrap();
    }
    std::fs::write(dir.join("ready"), b"").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(60));
}

#[test]
fn strokes_survive_a_killed_hadal() {
    let d = tempfile::tempdir().unwrap();
    // Writes the manifests next to the adapters.
    hadal(d.path(), &["commands"]);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "painting_sleeper", "--ignored"])
        .env("HADAL_PAINTING_DIR", d.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while !d.path().join("ready").exists() {
        assert!(child.try_wait().unwrap().is_none() && started.elapsed().as_secs() < 50, "the child did not get there");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();

    let mut s = journalling(d.path());
    assert_eq!(s.recoveries().len(), 2);
    s.run(&Invocation::new("doc.recover")).unwrap();
    for (i, name) in ["loose", "kept"].iter().enumerate() {
        s.run(&Invocation::new("doc.select").arg("index", Value::Int(i as i64))).unwrap();
        assert_eq!(s.history().0.len(), 7, "{name}");
        assert!(canvas(&s).concat() == std::fs::read(d.path().join(format!("{name}.rgba"))).unwrap(), "{name}");
        assert!(s.unsaved(s.active_doc().unwrap().id()));
    }
    // Saved with all six strokes, where only four were.
    let open = Invocation::new("file.open").arg("path", Value::Text(d.path().join("kept.tyr").display().to_string()));
    let six = canvas(&s);
    s.run(&Invocation::new("file.save")).unwrap();
    s.run(&Invocation::new("app.quit")).unwrap();
    drop(s);
    let mut s = journalling(d.path());
    s.run(&open).unwrap();
    assert!(canvas(&s) == six && s.history().0.len() == 7);
}

/// What a pen measured comes back the same from everything that keeps a stroke.
#[test]
fn a_pens_stroke_keeps_its_pressure_and_tilt() {
    let d = tempfile::tempdir().unwrap();
    // Writes the manifests next to the adapters.
    hadal(d.path(), &["commands"]);
    let mut s = journalling(d.path());
    let run = |s: &mut Shell, id: &str, args: &[(&str, Value)]| {
        s.run(&args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, v.clone()))).unwrap_or_else(|e| panic!("{id}: {e}"));
    };
    let path = |name: &str| Value::Text(d.path().join(name).display().to_string());
    run(&mut s, "tyrian.new", &[("width", Value::Int(300)), ("height", Value::Int(300))]);
    run(&mut s, "brush.use", &[("brush", Value::Text("size=80".into()))]);
    run(&mut s, "brush.drive", &[("setting", Value::Text("size".into())), ("input", Value::Text("pressure".into()))]);
    let pen: Vec<Point> = (0..20u8)
        .map(|i| {
            let part = f32::from(i) / 19.0;
            Point {
                pressure: part,
                tilt: 0.3 + part / 7.0,
                tilt_direction: part / 3.0,
                rotation: 1.0 - part,
                ..Point::new(40.0 + 11.3 * f32::from(i), 150.0, 4.1 * f32::from(i))
            }
        })
        .collect();
    let jobs = s.begin_stroke(pen[0], 1).unwrap();
    finish(&mut s, jobs);
    let jobs = s.add_to_stroke(&pen[1..]);
    finish(&mut s, jobs);
    let (r, jobs) = s.end_stroke().unwrap();
    r.unwrap();
    finish(&mut s, jobs);

    let points = |s: &Shell| {
        let edits = s.history().0;
        let stroke = edits.iter().find(|e| e.invocation.id == "brush.stroke").unwrap();
        let Value::Text(p) = &stroke.invocation.args["points"] else { panic!("not text") };
        brush_model::text::read_points(p).unwrap()
    };
    let painted = canvas(&s);
    let thick = |x: usize| (0..300).filter(|y| painted[y * 300 + x][3] > 128).count();
    assert!(thick(90) + 20 < thick(230), "{} {}", thick(90), thick(230));
    assert_eq!(points(&s), pen);
    run(&mut s, "history.undo", &[]);
    run(&mut s, "history.redo", &[]);
    assert!(points(&s) == pen && canvas(&s) == painted, "undone and redone");
    run(&mut s, "history.export_recipe", &[("path", path("pen.hcl"))]);
    run(&mut s, "file.save_as", &[("path", path("pen.tyr"))]);
    drop(s);

    let mut s = journalling(d.path());
    run(&mut s, "file.open", &[("path", path("pen.tyr"))]);
    assert!(points(&s) == pen && canvas(&s) == painted, "saved and opened");
    run(&mut s, "tyrian.new", &[("width", Value::Int(300)), ("height", Value::Int(300))]);
    run(&mut s, "recipe.apply", &[("path", path("pen.hcl"))]);
    assert!(points(&s) == pen && canvas(&s) == painted, "exported and applied");
}

#[test]
fn a_command_file_exports_every_format() {
    let d = tempfile::tempdir().unwrap();
    let export = |file: &str, options: &str| format!("command \"file.export\" {{\n  path = \"{file}\"\n{options}}}\n");
    let commands = [
        "command \"tyrian.new\" {\n  width  = 300\n  height = 40\n  depth  = 16\n}\n".into(),
        "command \"tyrian.add_fill_layer\" {\n  color = \"#FF000080\"\n}\n".into(),
        export("a.png", ""),
        export("a.tif", ""),
        export("a.webp", ""),
        export("lossy.webp", "  quality = 90\n"),
        export("a.jpg", "  quality    = 100\n  background = \"#0000FF\"\n"),
    ];
    let file = format!("hadal {{\n  required_commands {{\n    hadal  = 8\n    tyrian = 5\n  }}\n}}\n{}", commands.concat());
    std::fs::write(d.path().join("run.hcl"), file).unwrap();
    let out = hadal(d.path(), &["run", "run.hcl"]);
    assert!(out.contains("16 bits per channel became 8. Transparent parts show the background colour."), "{out}");
    // Hadal has written the manifest next to the adapter.
    let images = ImageHost::from_manifest(IMAGE.path().unwrap().with_file_name("hadal-adapter-image.toml"));
    let red = [255, 0, 0, 128];
    for (name, want, off) in
        [("a.png", red, 0), ("a.tif", red, 0), ("a.webp", red, 0), ("lossy.webp", red, 3), ("a.jpg", [128, 0, 127, 255], 3)]
    {
        let (info, image) = images.open(&d.path().join(name)).unwrap();
        assert_eq!((info.width, info.height), (300, 40), "{name}");
        let got = image.pyramid.pixel(0, 280, 20);
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= off), "{name}: {got:?}");
    }
}

const PIN: &str = "hadal {\n  required_commands {\n    hadal = 8\n  }\n}\n";

/// Hadal is whole without it, and says nothing about it (ADR-062).
#[test]
fn without_tyrian_hadal_has_no_raster_engine_and_opens_images_itself() {
    let d = tempfile::tempdir().unwrap();
    picture(&d.path().join("in.png"));
    std::fs::create_dir(d.path().join("no-apps")).unwrap();
    std::fs::write(
        d.path().join("run.hcl"),
        format!("{PIN}command \"file.open\" {{\n  path = \"in.png\"\n}}\ncommand \"app.engine_status\" {{}}\n"),
    )
    .unwrap();
    let hadal = |args: &[&str]| {
        let mut c = common::hadal();
        c.current_dir(d.path()).args(args).env("HADAL_APP_DIR", d.path().join("no-apps"));
        c.env("HADAL_ADAPTER_DIR", IMAGE.path().unwrap().parent().unwrap());
        for state in ["HADAL_CONFIG_DIR", "HADAL_STATE_DIR", "HADAL_CACHE_DIR"] {
            c.env(state, d.path().join("state"));
        }
        let out = c.env_remove("HADAL_LOG").env_remove("RUST_LOG").output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success() && !said.contains("yrian"), "{args:?}: {said}");
        String::from_utf8(out.stdout).unwrap()
    };
    let out = hadal(&["run", "run.hcl"]);
    assert!(out.contains("doc 1 in.png") && out.contains(&format!("{W}x{H}")), "{out}");
    let schema = Schema::parse(&hadal(&["commands", "--json", "--engines"])).unwrap();
    assert!(!out.contains("raster") && schema.engines.iter().all(|e| e.port != "raster"), "{out}\n{:?}", schema.engines);
}

/// Neither Tyrian nor its engine runs before something needs it.
#[test]
fn hadal_starts_tyrian_only_when_it_is_needed() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("run.hcl"), format!("{PIN}command \"app.engine_status\" {{}}\n")).unwrap();
    let out = hadal(d.path(), &["run", "run.hcl"]);
    assert!(out.contains("raster: ") && !out.contains("pid "), "{out}");
}
