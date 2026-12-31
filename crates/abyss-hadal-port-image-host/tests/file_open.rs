// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `file.open` on image files: the shell, the image host and the adapter together. And what apps ask the
//! host for.

use abyss_hadal_app::Images;
use abyss_hadal_core::{Config, EngineState, ImageOpener, Invocation, Shell, Value};
use abyss_hadal_port_image::{Channels, Colour, Depth, EncodeFormat, EncodeSpec, ImagePort, Request};
use abyss_hadal_port_image_conformance::launch::{in_process_launch, process_launch};
use abyss_hadal_port_image_host::ImageHost;
use port_harness::supervisor::Launch;
use port_harness::{PortDescriptor, PortError};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

fn in_process() -> ImageHost {
    ImageHost::new(|| Ok(in_process_launch(false)))
}

fn shell(host: ImageHost) -> (Shell, Arc<ImageHost>) {
    let host = Arc::new(host);
    (Shell::new(Config { images: Some(host.clone()), ..Config::default() }, vec![]).0, host)
}

fn open(s: &mut Shell, path: &Path) -> Result<String, String> {
    s.run(&Invocation::new("file.open").arg("path", Value::Text(path.to_str().unwrap().into()))).map_err(|e| e.to_string())
}

/// 300 x 270 RGB at 16 bits, so edge tiles are partial and the depth has to convert.
fn deep_png(path: &Path) {
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), 300, 270);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Sixteen);
    let px: Vec<u8> =
        (0..270u16).flat_map(|y| (0..300u16).flat_map(move |x| [x * 200, y * 200, 0x1234].map(u16::to_be_bytes))).flatten().collect();
    e.write_header().unwrap().write_image_data(&px).unwrap();
}

fn check_deep(s: &Shell) {
    let img = s.active_doc().unwrap().image().cloned().expect("pixels");
    assert_eq!(img.size(), [300.0, 270.0]);
    for (x, y) in [(0, 0), (255, 0), (256, 3), (299, 269), (17, 263)] {
        let byte = |v: i64| ((v * 200 + 128) / 257) as u8;
        assert_eq!(img.pyramid.pixel(0, x, y), [byte(x), byte(y), 0x12, 255], "pixel {x},{y}");
    }
}

#[test]
fn image_files_open_through_the_adapter_process() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("deep.png");
    deep_png(&p);
    let (mut s, _) = shell(ImageHost::new(|| process_launch(false)));
    assert_eq!(s.run(&Invocation::new("app.engine_status")).unwrap(), "image: not started");
    assert_eq!(open(&mut s, &p).unwrap(), "Opened deep.png");
    check_deep(&s);
    let line = s.run(&Invocation::new("app.engine_status")).unwrap();
    assert!(line.starts_with("image: up, pid ") && line.contains("hadal-adapter-image"), "{line}");
    assert_ne!(s.engine_pid(ImagePort::NAME), Some(std::process::id()));
}

#[test]
fn a_bad_file_is_an_error_and_the_next_one_opens() {
    let d = tempfile::tempdir().unwrap();
    let (bad, good) = (d.path().join("bad.jpg"), d.path().join("deep.png"));
    std::fs::write(&bad, b"not an image").unwrap();
    deep_png(&good);
    let (mut s, host) = shell(in_process());
    let e = open(&mut s, &bad).unwrap_err();
    assert!(e.contains("bad.jpg") && e.contains("not a PNG, JPEG, TIFF or WebP file"), "{e}");
    assert!(s.docs().is_empty());
    open(&mut s, &good).unwrap();
    check_deep(&s);
    assert_eq!((host.health().state, host.health().restarts), (EngineState::Up, 0));
}

#[test]
fn a_missing_engine_says_why_and_is_tried_again() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("deep.png");
    deep_png(&p);
    let tries = AtomicU32::new(0);
    let (mut s, host) = shell(ImageHost::new(move || match tries.fetch_add(1, Ordering::SeqCst) {
        0 => Err("no adapter folder".into()),
        _ => Ok(in_process_launch(false)),
    }));
    let e = open(&mut s, &p).unwrap_err();
    assert!(e.contains("no image engine: no adapter folder"), "{e}");
    assert_eq!(host.health().state, EngineState::Down);
    open(&mut s, &p).unwrap();
    assert_eq!(host.health().state, EngineState::Up);
}

/// Behaves like the real engine but fails one tile, so the file opens and then breaks.
#[test]
fn a_tile_that_fails_fails_the_open() {
    use abyss_hadal_adapter_image::ImageEngine;
    use port_harness::adapter::{Handler, RequestCtx};
    struct Flaky(ImageEngine);
    impl Handler<ImagePort> for Flaky {
        fn hello(&self) -> port_harness::wire::Hello {
            self.0.hello()
        }
        fn handle(&self, req: Request, ctx: &RequestCtx<'_, ImagePort>) -> Result<abyss_hadal_port_image::Reply, PortError> {
            match req {
                Request::ReadTile { tx: 1, ty: 1, .. } => Err(PortError::EngineError("no such tile".into())),
                req => self.0.handle(req, ctx),
            }
        }
    }
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("deep.png");
    deep_png(&p);
    let make = || Launch::InProcess(Arc::new(|| Box::new(Flaky(ImageEngine::new(false, None))) as Box<dyn Handler<ImagePort>>));
    let (mut s, _) = shell(ImageHost::new(move || Ok(make())));
    let e = open(&mut s, &p).unwrap_err();
    assert!(e.contains("no such tile"), "{e}");
    assert!(s.docs().is_empty());
}

/// The window asks for sizes, so it must not wait for an image that takes long.
#[test]
fn a_size_does_not_wait_for_another_image() {
    use abyss_hadal_adapter_image::ImageEngine;
    use port_harness::adapter::{Handler, RequestCtx};
    use std::sync::Barrier;
    /// Holds each `Open` until the test has gone past both barriers.
    struct Slow(ImageEngine, Arc<[Barrier; 2]>);
    impl Handler<ImagePort> for Slow {
        fn hello(&self) -> port_harness::wire::Hello {
            self.0.hello()
        }
        fn handle(&self, req: Request, ctx: &RequestCtx<'_, ImagePort>) -> Result<abyss_hadal_port_image::Reply, PortError> {
            if matches!(req, Request::Open { .. }) {
                for gate in self.1.iter() {
                    gate.wait();
                }
            }
            self.0.handle(req, ctx)
        }
    }
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("deep.png");
    deep_png(&p);
    let gates = Arc::new([Barrier::new(2), Barrier::new(2)]);
    let held = gates.clone();
    let make = move || {
        let held = held.clone();
        Launch::InProcess(Arc::new(move || Box::new(Slow(ImageEngine::new(false, None), held.clone())) as Box<dyn Handler<ImagePort>>))
    };
    let host = ImageHost::new(move || Ok(make()));
    std::thread::scope(|s| {
        let read = s.spawn(|| host.read(&p).map(|i| (i.info.width, i.info.height)));
        gates[0].wait();
        // Would hang here if it waited its turn.
        let size = host.size(&p);
        gates[1].wait();
        assert_eq!(read.join().unwrap(), size);
        assert!(size.is_ok());
    });
}

/// A PNG with colour chunks, through the adapter and onto the canvas.
#[test]
fn a_file_with_colour_data_opens_in_its_own_colours() {
    let d = tempfile::tempdir().unwrap();
    let write = |name: &str, gama: u32| {
        let p = d.path().join(name);
        let mut info = png::Info::with_size(1, 1);
        info.color_type = png::ColorType::Rgb;
        info.bit_depth = png::BitDepth::Eight;
        info.source_gamma = Some(png::ScaledFloat::from_scaled(gama));
        let e = png::Encoder::with_info(std::fs::File::create(&p).unwrap(), info).unwrap();
        e.write_header().unwrap().write_image_data(&[128, 0, 255]).unwrap();
        p
    };
    let (mut s, _) = shell(in_process());
    assert_eq!(open(&mut s, &write("linear.png", 100_000)).unwrap(), "Opened linear.png");
    let shown = |s: &Shell| s.active_doc().unwrap().image().cloned().expect("pixels").pyramid.pixel(0, 0, 0);
    assert_eq!(shown(&s), [188, 0, 255, 255]);
    let said = open(&mut s, &write("broken.png", 1)).unwrap();
    assert!(said.starts_with("Opened broken.png. Its gamma tag cannot be used"), "{said}");
    assert_eq!(shown(&s), [128, 0, 255, 255]);
}

#[test]
fn an_app_reads_the_pixels_as_the_file_has_them() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("deep.png");
    deep_png(&p);
    let host = in_process();
    let image = host.read(&p).unwrap();
    assert_eq!((image.info.width, image.info.height, image.info.depth), (300, 270, Depth::U16));
    assert_eq!((image.tiles.len(), &image.colour, &image.notice), (4, &Colour::default(), &None));
    let sample = |x: usize, y: usize, c: usize| {
        let at = ((y % 256 * 256 + x % 256) * 4 + c) * 2;
        let tile = &image.tiles[y / 256 * 2 + x / 256];
        u16::from_ne_bytes([tile[at], tile[at + 1]])
    };
    for (x, y) in [(0, 0), (255, 0), (256, 3), (299, 269), (17, 263)] {
        assert_eq!([0, 1, 2, 3].map(|c| sample(x, y, c)), [x as u16 * 200, y as u16 * 200, 0x1234, 65535], "pixel {x},{y}");
    }
    assert_eq!(sample(299, 270, 3), 0, "nothing past the edge");
    assert!(host.read(&d.path().join("none.png")).is_err());
}

#[test]
fn an_app_writes_the_pixels_it_has_through_the_adapter_process() {
    let d = tempfile::tempdir().unwrap();
    let (source, path) = (d.path().join("deep.png"), d.path().join("out.png"));
    deep_png(&source);
    let host = ImageHost::new(|| process_launch(false));
    let app: &dyn Images = &host;
    let version = app.version().unwrap();
    assert!(version.contains("hadal-adapter-image") && version.contains("(engine "), "{version}");
    let image = app.read(&source).unwrap();
    let colour = Colour { gama: Some(80_000), ..Colour::default() };
    let spec = |depth| {
        let (width, height, colour) = (image.info.width, image.info.height, colour.clone());
        EncodeSpec { format: EncodeFormat::Png, width, height, depth, channels: Channels::Rgba, colour }
    };
    let mut tiles = image.tiles.iter();
    let mut copy = |_, _, tile: &mut [u8]| {
        tile.copy_from_slice(tiles.next().unwrap());
        Ok(())
    };
    let bytes = app.write(&path, spec(Depth::U16), &mut copy).unwrap();
    assert_eq!(bytes, path.metadata().unwrap().len());
    let back = app.read(&path).unwrap();
    assert_eq!((back.info.depth, &back.colour, back.tiles == image.tiles), (Depth::U16, &colour, true));

    // Neither a format that cannot hold it nor a source that fails touches the file.
    let e = app.write(&path, spec(Depth::F32), &mut |_, _, _| Ok(())).unwrap_err();
    assert!(e.contains("not float"), "{e}");
    let e = app.write(&path, spec(Depth::U16), &mut |_, _, _| Err("no pixels".into())).unwrap_err();
    assert!(e.contains("no pixels"), "{e}");
    assert_eq!((path.metadata().unwrap().len(), host.health().restarts), (bytes, 0));
}
