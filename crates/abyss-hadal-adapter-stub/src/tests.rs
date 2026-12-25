// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Engine tests without the harness runtime: requests go through `StubEngine::run` with a fake
//! [`Ctx`]; tiles are plain buffers.

use super::*;
use abyss_hadal_port_stub::{StubDelta, TILE};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

struct FakeCtx {
    tile: RefCell<Vec<u8>>,
    progress: RefCell<Vec<(u64, u64)>>,
    /// Report cancelled once this many progress events were sent.
    cancel_after: Cell<Option<usize>>,
    /// Granted files by position; taken once.
    files: RefCell<Vec<Option<std::fs::File>>>,
}

impl FakeCtx {
    fn new() -> FakeCtx {
        FakeCtx {
            tile: RefCell::new(vec![0xAA; TILE_BYTES as usize]),
            progress: RefCell::default(),
            cancel_after: Cell::new(None),
            files: RefCell::default(),
        }
    }

    /// A context that grants `file` as `FileRef(0)`.
    fn granting(file: std::fs::File) -> FakeCtx {
        FakeCtx { files: RefCell::new(vec![Some(file)]), ..FakeCtx::new() }
    }

    /// Grants `path` opened read-only, as the host does for sources.
    fn reading(path: &str) -> FakeCtx {
        FakeCtx::granting(std::fs::File::open(path).unwrap())
    }
}

impl Ctx for FakeCtx {
    fn cancelled(&self) -> bool {
        self.cancel_after.get().is_some_and(|n| self.progress.borrow().len() >= n)
    }

    fn progress(&self, done: u64, total: u64) {
        self.progress.borrow_mut().push((done, total));
    }

    fn with_write(&self, _lease: Lease, f: &mut dyn FnMut(&mut [u8]) -> Result<(), PortError>) -> Result<(), PortError> {
        f(&mut self.tile.borrow_mut())
    }

    fn write_through_read_lease(&self, _lease: Lease) -> Result<(), PortError> {
        Ok(())
    }

    fn file(&self, r: FileRef) -> Result<std::fs::File, PortError> {
        self.files
            .borrow_mut()
            .get_mut(r.0 as usize)
            .and_then(Option::take)
            .ok_or_else(|| PortError::InvalidRequest(format!("file {} not granted", r.0)))
    }
}

/// An image of 2x2 tiles whose edge tiles are 6 pixels wide and 1 high.
const W: u32 = TILE + 6;
const H: u32 = TILE + 1;

const WRITE: Lease = Lease { slot: 0, generation: 1, access: Access::Write };

/// A fresh, empty directory under the system temp dir.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hadal-adapter-stub-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Pixel (x, y) is `[x, y, x ^ y, 255 - x]` (as bytes), so every position is distinct.
fn pattern(width: u32, height: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            v.extend_from_slice(&[x as u8, y as u8, (x ^ y) as u8, 255 - x as u8]);
        }
    }
    v
}

fn fixture(dir: &std::path::Path, name: &str, width: u32, height: u32) -> (String, Vec<u8>) {
    let path = dir.join(name);
    let rgba = pattern(width, height);
    write_stub_file(&path, width, height, &rgba).unwrap();
    (path.to_str().unwrap().to_string(), rgba)
}

fn open(engine: &StubEngine, path: &str) -> u64 {
    match engine.run(Request::Open { source: path.into(), file: FileRef(0) }, &FakeCtx::reading(path)).unwrap() {
        Reply::Opened { doc, .. } => doc,
        other => panic!("unexpected {other:?}"),
    }
}

fn render(engine: &StubEngine, doc: u64, tx: u32, ty: u32) -> Vec<u8> {
    let ctx = FakeCtx::new();
    assert_eq!(engine.run(Request::RenderTile { doc, tx, ty, out: WRITE }, &ctx).unwrap(), Reply::Rendered { out: WRITE });
    ctx.tile.into_inner()
}

fn px(buf: &[u8], stride: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * stride + x) * 4) as usize;
    buf[i..i + 4].try_into().unwrap()
}

/// Reference maths in f64, independent of the LUT code.
fn reference(p: [u8; 4], state: &StubState) -> [u8; 4] {
    let dec = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let enc = |v: f64| {
        let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0).round() as u8
    };
    let mut out = p;
    for c in 0..3 {
        let v = if state.invert { 255 - p[c] } else { p[c] };
        out[c] = match state.tint {
            None => v,
            Some(t) => enc(dec(v) * dec(t[c])),
        };
    }
    out
}

// ---- file format ----

#[test]
fn file_round_trip() {
    let rgba = pattern(3, 2);
    let bytes = file::encode(3, 2, &rgba);
    assert_eq!(&bytes[..4], b"HSTB");
    assert_eq!(file::parse(bytes).unwrap(), file::Image { width: 3, height: 2, rgba });
}

#[test]
fn malformed_files_are_errors_not_panics() {
    let good = file::encode(2, 2, &pattern(2, 2));
    let malformed = |b: &[u8]| matches!(file::parse(b.to_vec()), Err(file::ParseError::Malformed(_)));
    assert!(malformed(b""));
    assert!(malformed(b"HSTB\x01\x00"));
    assert!(malformed(&[b"XXXX", &good[4..]].concat()));
    assert!(malformed(&good[..good.len() - 1]));
    assert!(malformed(&[&good[..], &[0]].concat()));
    assert!(malformed(&file::encode(0, 0, &[])));
    // Huge header, tiny file: the header lies, so it is malformed (EngineError), refused before
    // the pixel copy. TooLarge is only for consistent files over the limit.
    let mut huge = b"HSTB".to_vec();
    huge.extend_from_slice(&u32::MAX.to_le_bytes());
    huge.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(malformed(&huge));
}

#[test]
fn write_stub_file_checks_length() {
    let dir = temp_dir("write-len");
    let err = write_stub_file(&dir.join("x.hstb"), 2, 2, &[0; 15]).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

// ---- render maths ----

#[test]
fn invert_is_on_encoded_values_and_keeps_alpha() {
    let luts = render::Luts::new(&StubState { invert: true, tint: None });
    assert_eq!(luts.pixel([10, 20, 30, 40]), [245, 235, 225, 40]);
    assert_eq!(render::Luts::new(&StubState::default()).pixel([10, 20, 30, 40]), [10, 20, 30, 40]);
}

#[test]
fn tint_multiplies_in_linear_light() {
    let state = StubState { invert: false, tint: Some([128, 255, 0]) };
    let out = render::Luts::new(&state).pixel([128, 77, 200, 9]);
    // Linear: 0.2158 * 0.2158 = 0.0466 -> sRGB 61. A naive sRGB multiply would give 64.
    assert_eq!(out[0], 61);
    assert_eq!(out[1], 77, "white tint is identity");
    assert_eq!(out[2], 0, "black tint is black");
    assert_eq!(out[3], 9);
    for v in [0u8, 1, 10, 54, 128, 187, 254, 255] {
        for t in [0u8, 3, 64, 128, 200, 255] {
            for invert in [false, true] {
                let s = StubState { invert, tint: Some([t, t, t]) };
                assert_eq!(render::Luts::new(&s).pixel([v, v, v, 255]), reference([v, v, v, 255], &s), "v={v} t={t} invert={invert}");
            }
        }
    }
}

#[test]
fn invert_happens_before_tint() {
    let s = StubState { invert: true, tint: Some([128, 128, 128]) };
    // 0 -> invert 255 -> tint 128. Tint first would give 0 -> 255.
    assert_eq!(render::Luts::new(&s).pixel([0, 0, 0, 255]), [128, 128, 128, 255]);
}

#[test]
fn edge_tiles_are_padded_transparent() {
    let (w, h) = (TILE + 6, TILE + 1);
    let src = pattern(w, h);
    let luts = render::Luts::new(&StubState { invert: true, tint: None });
    let mut out = vec![0xAA; TILE_BYTES as usize + 100];
    render::render_tile(&src, w, h, &luts, 1, 1, &mut out);
    // Inside: tile (1,1) pixel (0,0) is image (TILE, TILE); the last inside pixel is 5 to its right.
    assert_eq!(px(&out, TILE, 0, 0), luts.pixel(px(&src, w, TILE, TILE)));
    assert_eq!(px(&out, TILE, 5, 0), luts.pixel(px(&src, w, TILE + 5, TILE)));
    // Outside the image: transparent black, in both directions.
    assert_eq!(px(&out, TILE, 6, 0), [0; 4]);
    assert_eq!(px(&out, TILE, 0, 1), [0; 4]);
    assert_eq!(px(&out, TILE, TILE - 1, TILE - 1), [0; 4]);
    // Bytes past one tile are not touched.
    assert!(out[TILE_BYTES as usize..].iter().all(|&b| b == 0xAA));
}

#[test]
fn interior_tile_matches_source_rows() {
    let (w, h) = (2 * TILE + 2, TILE + 2);
    let src = pattern(w, h);
    let luts = render::Luts::new(&StubState::default());
    let mut out = vec![0; TILE_BYTES as usize];
    render::render_tile(&src, w, h, &luts, 1, 0, &mut out);
    for y in 0..TILE {
        for x in 0..TILE {
            assert_eq!(px(&out, TILE, x, y), px(&src, w, TILE + x, y));
        }
    }
}

// ---- requests ----

#[test]
fn open_render_delta() {
    let dir = temp_dir("open-render");
    let (path, src) = fixture(&dir, "a.hstb", W, H);
    let engine = StubEngine::new(false, None);
    let reply = engine.run(Request::Open { source: path.clone(), file: FileRef(0) }, &FakeCtx::reading(&path)).unwrap();
    let Reply::Opened { doc, width: W, height: H } = reply else { panic!("{reply:?}") };

    let plain = render(&engine, doc, 0, 0);
    assert_eq!(px(&plain, TILE, 3, 4), px(&src, W, 3, 4));

    let ctx = FakeCtx::new();
    let whole = Reply::Applied { dirty: vec![[0, 0, W, H]] };
    assert_eq!(engine.run(Request::ApplyDelta { doc, delta: StubDelta::Invert(true) }, &ctx).unwrap(), whole);
    assert_eq!(engine.run(Request::ApplyDelta { doc, delta: StubDelta::Tint(Some([200, 100, 50])) }, &ctx).unwrap(), whole);
    // A retry after a restart finds its delta already in the restored state. The host still
    // shows the old pixels, so the answer must not be "nothing changed".
    assert_eq!(engine.run(Request::ApplyDelta { doc, delta: StubDelta::Invert(true) }, &ctx).unwrap(), whole);
    let state = StubState { invert: true, tint: Some([200, 100, 50]) };
    let edited = render(&engine, doc, 1, 1);
    assert_eq!(px(&edited, TILE, 2, 0), reference(px(&src, W, TILE + 2, TILE), &state));
    assert_eq!(px(&edited, TILE, 6, 0), [0; 4]);
}

#[test]
fn open_bad_files_are_engine_errors() {
    let dir = temp_dir("open-bad");
    let engine = StubEngine::new(false, None);
    // No grant (the host could not open the file): the adapter has no path to fall back on.
    let missing = dir.join("missing.hstb").to_str().unwrap().to_string();
    assert!(matches!(engine.run(Request::Open { source: missing, file: FileRef(0) }, &FakeCtx::new()), Err(PortError::InvalidRequest(_))));
    let truncated = dir.join("truncated.hstb");
    let bytes = file::encode(4, 4, &pattern(4, 4));
    std::fs::write(&truncated, &bytes[..bytes.len() - 3]).unwrap();
    let t = truncated.to_str().unwrap().to_string();
    let r = engine.run(Request::Open { source: t.clone(), file: FileRef(0) }, &FakeCtx::reading(&t));
    assert!(matches!(r, Err(PortError::EngineError(ref m)) if m.contains("truncated")), "{r:?}");
}

#[test]
fn render_rejects_bad_requests() {
    let dir = temp_dir("render-bad");
    let (path, _) = fixture(&dir, "a.hstb", W, H);
    let engine = StubEngine::new(false, None);
    let doc = open(&engine, &path);
    let ctx = FakeCtx::new();
    let invalid = |r: Result<Reply, PortError>| matches!(r, Err(PortError::InvalidRequest(_)));
    assert!(invalid(engine.run(Request::RenderTile { doc, tx: 2, ty: 0, out: WRITE }, &ctx)));
    assert!(invalid(engine.run(Request::RenderTile { doc, tx: 0, ty: 2, out: WRITE }, &ctx)));
    let read = Lease { access: Access::Read, ..WRITE };
    assert!(invalid(engine.run(Request::RenderTile { doc, tx: 0, ty: 0, out: read }, &ctx)));
    assert!(invalid(engine.run(Request::RenderTile { doc: doc + 1, tx: 0, ty: 0, out: WRITE }, &ctx)));
    assert!(invalid(engine.run(Request::ApplyDelta { doc: doc + 1, delta: StubDelta::Invert(true) }, &ctx)));
    // Lease smaller than a tile.
    let small = FakeCtx { tile: RefCell::new(vec![0; 16]), ..FakeCtx::new() };
    assert!(invalid(engine.run(Request::RenderTile { doc, tx: 0, ty: 0, out: WRITE }, &small)));
}

#[test]
fn set_state_rebuilds_after_restart_and_doc_ids_do_not_collide() {
    let dir = temp_dir("restore");
    let (path, src) = fixture(&dir, "a.hstb", 10, 10);
    // A fresh engine (the restarted adapter) has never seen doc 7.
    let engine = StubEngine::new(false, None);
    let state = StubState { invert: true, tint: None };
    let r =
        engine.run(Request::SetState { doc: 7, source: path.clone(), file: FileRef(0), state: state.clone() }, &FakeCtx::reading(&path));
    assert_eq!(r.unwrap(), Reply::Done);
    assert_eq!(px(&render(&engine, 7, 0, 0), TILE, 1, 2), reference(px(&src, 10, 1, 2), &state));
    assert_eq!(open(&engine, &path), 8);
    // Known doc: state replaced in place, the file not even read (none granted here).
    let r = engine.run(Request::SetState { doc: 7, source: path.clone(), file: FileRef(0), state: StubState::default() }, &FakeCtx::new());
    assert_eq!(r.unwrap(), Reply::Done);
    assert_eq!(px(&render(&engine, 7, 0, 0), TILE, 1, 2), px(&src, 10, 1, 2));
    // Unknown doc whose source could not be granted: an error, nothing inserted.
    let r = engine
        .run(Request::SetState { doc: 9, source: dir.join("nope").to_str().unwrap().into(), file: FileRef(0), state }, &FakeCtx::new());
    assert!(r.is_err());
    assert!(matches!(
        engine.run(Request::ApplyDelta { doc: 9, delta: StubDelta::Invert(true) }, &FakeCtx::new()),
        Err(PortError::InvalidRequest(_))
    ));
}

#[test]
fn close_forgets_the_doc() {
    let dir = temp_dir("close");
    let (path, _) = fixture(&dir, "a.hstb", 4, 4);
    let engine = StubEngine::new(false, None);
    let doc = open(&engine, &path);
    assert_eq!(engine.run(Request::Close { doc }, &FakeCtx::new()).unwrap(), Reply::Done);
    assert_eq!(engine.run(Request::Close { doc }, &FakeCtx::new()).unwrap(), Reply::Done, "close is idempotent");
    assert!(matches!(
        engine.run(Request::ApplyDelta { doc, delta: StubDelta::Invert(true) }, &FakeCtx::new()),
        Err(PortError::InvalidRequest(_))
    ));
}

#[test]
fn export_writes_rendered_image_with_progress() {
    let dir = temp_dir("export");
    let (path, src) = fixture(&dir, "a.hstb", W, H);
    let engine = StubEngine::new(false, None);
    let doc = open(&engine, &path);
    engine.run(Request::ApplyDelta { doc, delta: StubDelta::Invert(true) }, &FakeCtx::new()).unwrap();
    let out = dir.join("out.hstb");
    // Stale bytes from an earlier attempt must not survive (a retried export).
    std::fs::write(&out, vec![0xEE; 1_000_000]).unwrap();
    let ctx = FakeCtx::granting(std::fs::OpenOptions::new().read(true).write(true).open(&out).unwrap());
    let r = engine.run(Request::Export { doc, file: FileRef(0), sleep_ms: 120 }, &ctx).unwrap();
    let written = std::fs::read(&out).unwrap();
    assert_eq!(r, Reply::Exported { bytes: written.len() as u64 });
    let image = file::parse(written).unwrap();
    assert_eq!((image.width, image.height), (W, H));
    let state = StubState { invert: true, tint: None };
    assert_eq!(px(&image.rgba, W, W - 1, TILE), reference(px(&src, W, W - 1, TILE), &state));
    // 120 ms of sleep, then one block: the image is smaller than a block.
    assert_eq!(ctx.progress.into_inner(), vec![(50, 121), (100, 121), (120, 121), (121, 121)]);
}

/// Issue #280: with no sleep the export reported nothing, so the whole write of a large image
/// had to fit inside the 1 s watchdog.
#[test]
fn export_reports_progress_after_each_block_written() {
    let dir = temp_dir("export-blocks");
    // 2.5 blocks of pixels.
    let (w, h) = (1024, 640);
    let (path, _) = fixture(&dir, "a.hstb", w, h);
    let engine = StubEngine::new(false, None);
    let doc = open(&engine, &path);
    let out = dir.join("out.hstb");
    let ctx = FakeCtx::granting(std::fs::File::create(&out).unwrap());
    let r = engine.run(Request::Export { doc, file: FileRef(0), sleep_ms: 0 }, &ctx).unwrap();
    assert_eq!(r, Reply::Exported { bytes: file::HEADER_LEN as u64 + w as u64 * h as u64 * 4 });
    assert_eq!(ctx.progress.into_inner(), vec![(1, 3), (2, 3), (3, 3)]);
}

#[test]
fn export_cancel_writes_nothing() {
    let dir = temp_dir("export-cancel");
    let (path, _) = fixture(&dir, "a.hstb", 8, 8);
    let engine = StubEngine::new(false, None);
    let doc = open(&engine, &path);
    let out = dir.join("out.hstb");
    let ctx = FakeCtx::granting(std::fs::File::create(&out).unwrap());
    ctx.cancel_after.set(Some(2));
    let r = engine.run(Request::Export { doc, file: FileRef(0), sleep_ms: 1000 }, &ctx);
    assert_eq!(r, Err(PortError::Cancelled));
    assert_eq!(ctx.progress.borrow().len(), 2);
    // The host's temp file stays empty; the host drops it uncommitted.
    assert_eq!(std::fs::metadata(&out).unwrap().len(), 0);
}

#[test]
fn debug_ops_need_the_flag() {
    let off = StubEngine::new(false, None);
    for op in [DebugOp::CrashNow, DebugOp::HangProcess, DebugOp::Sleep { ms: 10 }] {
        assert!(matches!(off.run(Request::Debug(op), &FakeCtx::new()), Err(PortError::Unsupported(_))));
    }
    let on = StubEngine::new(true, None);
    let ctx = FakeCtx::new();
    assert_eq!(on.run(Request::Debug(DebugOp::Sleep { ms: 60 }), &ctx).unwrap(), Reply::Done);
    assert_eq!(ctx.progress.into_inner(), vec![(50, 60), (60, 60)]);
    let ctx = FakeCtx::new();
    ctx.cancel_after.set(Some(1));
    assert_eq!(on.run(Request::Debug(DebugOp::Sleep { ms: 500 }), &ctx), Err(PortError::Cancelled));
    assert_eq!(on.run(Request::Debug(DebugOp::HangWorker { ms: 5 }), &FakeCtx::new()).unwrap(), Reply::Done);
    // The fake does not fault, so the engine reports that the write went through.
    let lease = Lease { access: Access::Read, ..WRITE };
    assert!(matches!(on.run(Request::Debug(DebugOp::WriteToReadLease { lease }), &FakeCtx::new()), Err(PortError::EngineError(_))));
}

// ---- handshake ----

fn args(extra: &[&str]) -> AdapterArgs {
    AdapterArgs { socket: "s".into(), parent: 1, grants: None, sandbox: None, extra: extra.iter().map(|s| s.to_string()).collect() }
}

#[test]
fn from_args_and_hello() {
    let plain = StubEngine::from_args(&args(&[])).unwrap();
    assert!(!plain.debug_ops);
    let h = plain.hello();
    assert_eq!((h.port.as_str(), h.port_version), ("stub", Stub::VERSION));
    assert_eq!((h.adapter.as_str(), h.engine.as_str(), h.engine_licence.as_str()), ("hadal-adapter-stub", "stub", "GPL-3.0-or-later"));
    assert_eq!(h.capabilities, vec!["stub.render", "stub.export"]);
    assert_eq!(h.max_concurrency, 2);
    assert_eq!(h.manifest_id, MANIFEST_ID);

    let debug = StubEngine::from_args(&args(&["--debug-ops", "--pretend-gpu"])).unwrap();
    assert!(debug.debug_ops);
    assert_eq!(debug.hello().capabilities, vec!["stub.render", "stub.export", "debug.ops"]);

    let fake = StubEngine::from_args(&args(&["--fake-major", "2"])).unwrap();
    assert_eq!(fake.fake_major, Some(2));
    assert_eq!(fake.hello().port_version, Version { major: 2, ..Stub::VERSION });

    for bad in [&["--fake-major", "x"][..], &["--fake-major"][..], &["--what"][..], &["--debug-ops", "--debgu-ops"][..]] {
        let Err(e) = StubEngine::from_args(&args(bad)) else { panic!("{bad:?} accepted") };
        assert!(e.contains("arguments: [--debug-ops] [--pretend-gpu] [--fake-major N]"), "{bad:?}: {e}");
    }
}

#[test]
fn manifest_hash_matches_the_file_on_disk() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for (file, extra) in [
        ("stub.toml", &[][..]),
        ("stub-debug.toml", &["--debug-ops", "--pretend-gpu"][..]),
        ("stub-fake-major.toml", &["--fake-major", "2"][..]),
    ] {
        let bytes = std::fs::read(dir.join(file)).unwrap();
        assert_eq!(StubEngine::from_args(&args(extra)).unwrap().hello().manifest_hash, fnv1a64(&bytes), "{file}");
        // Each manifest's `args` line is what selects it.
        let line = format!("args = [{}]", extra.iter().map(|a| format!("{a:?}")).collect::<Vec<_>>().join(", "));
        assert!(String::from_utf8(bytes).unwrap().lines().any(|l| l == line), "{file} lacks `{line}`");
    }
    assert_ne!(manifest_hash_for(&[]), manifest_hash_for(&["--debug-ops".into(), "--pretend-gpu".into()]));
    assert_eq!(StubEngine::new(true, None).hello().manifest_hash, manifest_hash_for(&[]));
}

// ---- HangProcess ----

/// Runs as a child copy of this test binary: a second thread prints `tick` every 10 ms (the
/// stand-in for the runtime's ping reader), then the main thread suspends the process. The
/// parent checks the ticks stop, the process is still alive, and it can be killed.
#[test]
fn hang_process_freezes_every_thread() {
    use std::io::{BufRead, Write};
    use std::time::{Duration, Instant};
    if std::env::var_os("HADAL_STUB_HANG_CHILD").is_some() {
        std::thread::spawn(|| {
            loop {
                println!("tick");
                let _ = std::io::stdout().flush();
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        std::thread::sleep(Duration::from_millis(50));
        println!("suspending");
        let _ = std::io::stdout().flush();
        hang::suspend_process();
    }

    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::hang_process_freezes_every_thread", "--nocapture", "--test-threads=1"])
        .env("HADAL_STUB_HANG_CHILD", "1")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            if tx.send((Instant::now(), line.unwrap_or_default())).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let suspended_at = loop {
        let (at, line) = rx.recv_timeout(deadline - Instant::now()).expect("child never reached suspend");
        if line == "suspending" {
            break at;
        }
    };
    // Lines already in the pipe may arrive just after; wait, drain, then expect silence.
    std::thread::sleep(Duration::from_millis(200));
    while rx.try_recv().is_ok() {}
    std::thread::sleep(Duration::from_millis(300));
    let late: Vec<_> = rx.try_iter().filter(|(at, _)| *at > suspended_at).collect();
    let alive = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    let _ = child.wait();
    assert!(alive, "suspended child should still exist");
    assert!(late.is_empty(), "ticker kept running after suspend: {} lines", late.len());
}
