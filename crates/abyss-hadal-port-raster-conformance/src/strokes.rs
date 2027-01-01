// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cases about strokes. How a brush looks beyond a plain dab is the engine's own business, tested
//! there: these check what any engine must do, and what the host relies on.

use crate::cases::{crash_now, expect_invalid, mask, raw, spec};
use crate::pictures::{Shown, err, flat, noise, pixels};
use abyss_hadal_port_raster::{BrushImage, Depth, Layer, LayerId, Plane, RasterClient, Reply, Request, TILE};
use brush_model::{Brush, Curve, Drive, Input, Mode, Point, Setting, Setup};
use port_harness::PortError;

pub(crate) type Images = [Option<BrushImage>; 3];
pub(crate) const NONE: Images = [None, None, None];

/// As the host sends it, for a brush without images.
pub(crate) fn begin(doc: u64, layer: LayerId, plane: Plane, setup: Setup) -> Request {
    Request::StrokeBegin { doc, stroke: u64::MAX, layer, plane, setup: Box::new(setup), images: [None; 3] }
}

pub(crate) fn hard(size: f32) -> Brush {
    Brush { color: [1.0, 0.5, 0.0], ..Brush::default().with(Setting::Size, size).with(Setting::Hardness, 1.0) }
}

pub(crate) fn setup(brush: Brush) -> Setup {
    Setup { brush, ..Setup::default() }
}

/// Across all four tiles of the canvas, and off it on both sides.
pub(crate) fn wave(points: u32) -> Vec<Point> {
    let at = |i: u32| {
        let t = i as f32 / (points - 1) as f32;
        let pressure = 0.2 + 0.8 * t;
        Point { pressure, ..Point::new(-20.0 + 340.0 * t, 240.0 + 60.0 * (t * 9.0).sin(), i as f32 * 8.0) }
    };
    (0..points).map(at).collect()
}

impl Shown<'_> {
    pub(crate) async fn begin(&mut self, layer: u64, plane: Plane, setup: Setup, images: Images) -> Result<(), String> {
        self.rc.begin_stroke(&mut self.doc, LayerId(layer), plane, setup, images).await.map_err(err("begin a stroke"))
    }

    pub(crate) async fn add(&mut self, points: &[Point]) -> Result<(), String> {
        let dirty = self.rc.add_points(&mut self.doc, points).await.map_err(err("add points"))?;
        self.forget(&dirty);
        Ok(())
    }

    pub(crate) async fn end(&mut self) -> Result<(), String> {
        let dirty = self.rc.end_stroke(&mut self.doc).await.map_err(err("end a stroke"))?;
        self.forget(&dirty);
        Ok(())
    }

    pub(crate) async fn stroke(&mut self, layer: u64, plane: Plane, setup: Setup, images: Images, points: &[Point]) -> Result<(), String> {
        self.begin(layer, plane, setup, images).await?;
        self.add(points).await?;
        self.end().await
    }

    /// The straight pixel shown at (x, y).
    async fn at(&mut self, x: u32, y: u32) -> Result<[f64; 4], String> {
        self.update("a pixel").await?;
        let [r, g, b, a] = self.shown()[(y * self.doc.size().0 + x) as usize];
        Ok(if a == 0.0 { [0.0; 4] } else { [r / a, g / a, b / a, a] })
    }

    pub(crate) async fn expect(&mut self, what: &str, at: (u32, u32), want: [f64; 4]) -> Result<(), String> {
        let got = self.at(at.0, at.1).await?;
        let near = got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 2.0 / 255.0);
        if near { Ok(()) } else { Err(format!("{what}: {at:?} is {got:.4?}, expected {want:.4?}")) }
    }
}

/// One hard dab against the circle it should be.
pub(crate) async fn a_dab(rc: &RasterClient, depth: Depth) -> Result<(), String> {
    const RADIUS: f64 = 50.5;
    const OPACITY: f64 = 0.6;
    let (cx, cy) = (220.25, 190.5);
    let layer = Layer { content: abyss_hadal_port_raster::Content::pixels([-37, 20]), ..pixels(1) };
    let mut s = Shown::open(rc, spec(depth), vec![layer]).await?;
    s.paint_at(1, &[(0, 0), (0, 1), (1, 0)], noise(90)).await?;
    s.update("before").await?;
    let before = s.shown();
    let brush = hard(2.0 * RADIUS as f32).with(Setting::Opacity, OPACITY as f32);
    s.begin(1, Plane::Pixels, setup(brush), NONE).await?;
    // It shows once the pen moves; the way there is short enough to stay one dab.
    s.add(&[Point::new(cx as f32, cy as f32, 0.0), Point::new(cx as f32 + 0.5, cy as f32, 8.0)]).await?;
    s.update("while painting").await?;
    let during = s.shown();
    s.end().await?;
    s.check("the host has what was painted").await?;
    let after = s.shown();
    let step = if depth == Depth::U8 { 2.0 / 255.0 } else { 1e-3 };
    let mut area = 0.0;
    for (i, was) in before.iter().enumerate() {
        let (x, y) = (i as u32 % s.doc.size().0, i as u32 / s.doc.size().0);
        let far = (f64::from(x) + 0.5 - cx).hypot(f64::from(y) + 0.5 - cy) - RADIUS;
        let full: [f64; 4] = std::array::from_fn(|c| [1.0, 0.5, 0.0, 1.0][c] * OPACITY + was[c] * (1.0 - OPACITY));
        for (when, now) in [("while painting", during[i]), ("at the end", after[i])] {
            let between = |c: usize| now[c] >= was[c].min(full[c]) - step && now[c] <= was[c].max(full[c]) + step;
            let close = |to: [f64; 4]| now.iter().zip(to).all(|(a, b)| (a - b).abs() <= step);
            if !(0..4).all(between) || far > 1.0 && !close(*was) || far < -1.0 && !close(full) {
                return Err(format!(
                    "{when}, ({x}, {y}), {far:.2} px from the edge, is {now:.4?}; it was {was:.4?}, full paint is {full:.4?}"
                ));
            }
        }
        // How much of the pixel the dab covers, from the channel that changes most.
        let most = (0..4).max_by(|a, b| (full[*a] - was[*a]).abs().total_cmp(&(full[*b] - was[*b]).abs())).unwrap_or(0);
        if (full[most] - was[most]).abs() > 0.02 {
            area += (after[i][most] - was[most]) / (full[most] - was[most]);
        } else {
            area += (0.5 - far).clamp(0.0, 1.0);
        }
    }
    let want = std::f64::consts::PI * RADIUS * RADIUS;
    if (area / want - 1.0).abs() > 0.02 {
        return Err(format!("the dab covers {area:.0} pixels, a circle of {RADIUS} covers {want:.0}"));
    }
    Ok(())
}

/// A brush that keeps much from point to point.
fn driven() -> Brush {
    let by = |setting, input| Drive { setting, input, span: 500.0, curve: Curve::rising() };
    let drives = vec![by(Setting::Size, Input::Pressure), by(Setting::Hue, Input::Random), by(Setting::Flow, Input::Speed)];
    let soft = hard(70.0).with(Setting::Hardness, 0.4).with(Setting::Opacity, 0.5).with(Setting::Scatter, 0.2);
    Brush { drives, smoothing: 0.1, ..soft }
}

pub(crate) async fn in_pieces(rc: &RasterClient) -> Result<(), String> {
    let wet = hard(60.0).with(Setting::Smudge, 0.8).with(Setting::Load, 9.0);
    let tapered = Brush { taper_out: 120.0, ..driven() };
    for (what, brush) in [("soft and driven by pressure", driven()), ("in the wet", wet), ("tapered", tapered)] {
        let mut whole = None;
        for (how, many) in [("at once", 20), ("again", 20), ("in pieces", 7)] {
            let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
            s.paint_at(1, &[(0, 0), (1, 1)], noise(91)).await?;
            s.begin(1, Plane::Pixels, setup(brush.clone()), NONE).await?;
            for some in wave(20).chunks(many) {
                s.add(some).await?;
                s.update("on the way").await?;
            }
            s.end().await?;
            let tiles = s.doc.tiles(LayerId(1), Plane::Pixels).cloned().unwrap_or_default();
            if *whole.get_or_insert_with(|| tiles.clone()) != tiles {
                return Err(format!("{what}: {how} it painted something else"));
            }
            // The same tiles each time, so comparing the picture once is enough.
            if how == "in pieces" {
                s.check(&format!("{what}: {how}")).await?;
            }
        }
    }
    Ok(())
}

pub(crate) async fn changes(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1), pixels(2)]).await?;
    s.paint(1, noise(92)).await?;
    s.paint(2, flat([0.1, 0.2, 0.3, 0.5])).await?;
    s.update("before").await?;
    let brush = Brush { taper_out: 60.0, ..hard(50.0) };
    s.begin(1, Plane::Pixels, setup(brush), NONE).await?;
    let compare = async |s: &mut Shown<'_>, when: String| {
        s.update(&when).await?;
        let kept = s.shown();
        s.forget_all();
        s.update(&when).await?;
        if kept == s.shown() { Ok(()) } else { Err(format!("{when}: old pixels stay")) }
    };
    for (i, some) in wave(24).chunks(6).enumerate() {
        s.add(some).await?;
        compare(&mut s, format!("after {} points", 6 * (i + 1))).await?;
    }
    s.end().await?;
    s.check("after the end").await?;
    compare(&mut s, "after the end".into()).await
}

pub(crate) async fn taken_back(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.paint_at(1, &[(0, 0), (1, 0)], noise(93)).await?;
    s.update("before").await?;
    for smudge in [0.0, 0.5] {
        s.begin(1, Plane::Pixels, setup(hard(80.0).with(Setting::Smudge, smudge)), NONE).await?;
        s.add(&wave(20)).await?;
        s.update("while painting").await?;
        let dirty = rc.cancel_stroke(&mut s.doc).await.map_err(err("cancel"))?;
        s.forget(&dirty);
        s.forget_all();
        s.check("cancelled").await?;
    }
    s.set(1, |l| l.opacity = 0.5).await?;
    s.check("an edit after it").await
}

pub(crate) async fn ways(rc: &RasterClient) -> Result<(), String> {
    let across = |y: f32| [Point::new(20.0, y, 0.0), Point::new(280.0, y, 100.0)];
    let grey = [0.2, 0.4, 0.6, 1.0];
    let orange = [1.0, 0.5, 0.0, 1.0];
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.paint_at(1, &[(0, 0)], flat(grey)).await?;
    let erase = Brush { mode: Mode::Erase, ..hard(20.0) };
    s.stroke(1, Plane::Pixels, setup(erase), NONE, &across(40.0)).await?;
    s.expect("erased", (100, 40), [0.0; 4]).await?;
    s.expect("beside it", (100, 60), grey).await?;
    let behind = Brush { mode: Mode::Behind, ..hard(20.0) };
    s.stroke(1, Plane::Pixels, setup(behind), NONE, &across(80.0)).await?;
    s.expect("behind an opaque pixel", (100, 80), grey).await?;
    s.expect("behind nothing", (TILE + 10, 80), orange).await?;
    let inside = Brush { mode: Mode::Inside, ..hard(20.0) };
    s.stroke(1, Plane::Pixels, setup(inside), NONE, &across(110.0)).await?;
    s.expect("inside an opaque pixel", (100, 110), orange).await?;
    s.expect("inside nothing", (TILE + 10, 110), [0.0; 4]).await?;
    // White on its left half.
    let half = BrushImage { width: 8, height: 4, px: [255, 255, 255, 255, 0, 0, 0, 0].repeat(4).into() };
    let tip = Brush { tip: Some("half".into()), ..hard(60.0).with(Setting::Roundness, 0.5) };
    s.stroke(1, Plane::Pixels, setup(tip), [Some(half), None, None], &[Point::new(150.0, 140.0, 0.0)]).await?;
    s.expect("the image's white half", (135, 140), orange).await?;
    s.expect("its black half", (165, 140), grey).await?;
    s.check("the host has all of it").await?;

    s.set(1, |l| l.mask = mask(0.25)).await?;
    let white = |mode| Brush { mode, color: [1.0; 3], ..hard(20.0) };
    s.stroke(1, Plane::Mask(0), setup(white(Mode::Paint)), NONE, &across(200.0)).await?;
    s.stroke(1, Plane::Mask(0), setup(white(Mode::Erase)), NONE, &across(230.0)).await?;
    s.expect("white on the mask shows", (100, 200), grey).await?;
    s.expect("erasing the mask hides", (100, 230), [0.0; 4]).await?;
    s.expect("the rest of the mask", (100, 215), [0.2, 0.4, 0.6, 0.25]).await?;
    s.check("the host has the mask").await?;
    let on_mask = rc.begin_stroke(&mut s.doc, LayerId(1), Plane::Mask(0), setup(white(Mode::Behind)), NONE).await;
    expect_invalid("painting behind a mask", on_mask)?;
    let on_mask = rc.begin_stroke(&mut s.doc, LayerId(1), Plane::Mask(0), setup(white(Mode::Inside)), NONE).await;
    expect_invalid("painting inside a mask", on_mask)
}

pub(crate) async fn wet(rc: &RasterClient) -> Result<(), String> {
    let red_then_blue = |x: i32, _| if x < 100 { [1.0, 0.0, 0.0, 1.0] } else { [0.0, 0.0, 1.0, 1.0] };
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.paint(1, red_then_blue).await?;
    let finger = hard(30.0).with(Setting::Smudge, 1.0).with(Setting::Drag, 0.9);
    let across = [Point::new(40.0, 100.0, 0.0), Point::new(280.0, 100.0, 100.0)];
    s.stroke(1, Plane::Pixels, setup(finger), NONE, &across).await?;
    let [r, g, b, a] = s.at(130, 100).await?;
    if r < 0.2 || g > 0.01 || (r + b - 1.0).abs() > 0.02 || a < 0.99 {
        return Err(format!("30 px past the edge red should mix with blue, there is {:.4?}", [r, g, b, a]));
    }
    s.expect("beside the stroke", (130, 140), [0.0, 0.0, 1.0, 1.0]).await?;
    s.check("the host has it").await
}

pub(crate) async fn refusals(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.paint(1, noise(94)).await?;
    let doc = s.doc.id();
    let brush = || setup(hard(40.0));
    let add = |points: Vec<Point>| Request::StrokeAdd { doc, stroke: u64::MAX, points };
    expect_invalid("points for no stroke", raw(rc, add(wave(4))).await)?;
    expect_invalid("an end of no stroke", raw(rc, Request::StrokeEnd { doc, stroke: u64::MAX }).await)?;
    expect_invalid("cancelling no stroke", raw(rc, Request::StrokeCancel { doc, stroke: u64::MAX }).await)?;
    expect_invalid("a stroke on no layer", raw(rc, begin(doc, LayerId(77), Plane::Pixels, brush())).await)?;
    expect_invalid("a stroke on no mask", raw(rc, begin(doc, LayerId(1), Plane::Mask(0), brush())).await)?;
    expect_invalid("a stroke on no document", raw(rc, begin(u64::MAX, LayerId(1), Plane::Pixels, brush())).await)?;
    let huge = setup(hard(1e9));
    expect_invalid("a setting out of range", raw(rc, begin(doc, LayerId(1), Plane::Pixels, huge)).await)?;
    let tip = setup(Brush { tip: Some("missing".into()), ..hard(40.0) });
    expect_invalid("an image that did not come", raw(rc, begin(doc, LayerId(1), Plane::Pixels, tip)).await)?;

    s.begin(1, Plane::Pixels, brush(), NONE).await?;
    s.add(&wave(20)[..10]).await?;
    let deltas = vec![];
    expect_invalid("an edit while painting", raw(rc, Request::ApplyDelta { doc, deltas }).await)?;
    let clear = Request::WriteTile { doc, layer: LayerId(1), plane: Plane::Pixels, tx: 0, ty: 0, tile: None };
    expect_invalid("a tile while painting", raw(rc, clear).await)?;
    expect_invalid("a second stroke", raw(rc, begin(doc, LayerId(1), Plane::Pixels, brush())).await)?;
    expect_invalid("points for a stroke given up", raw(rc, add(wave(4))).await)?;
    let nowhere = Point { x: f32::NAN, ..Point::new(0.0, 0.0, 0.0) };
    expect_invalid("a point that is nowhere", rc.add_points(&mut s.doc, &[nowhere]).await)?;
    s.add(&wave(20)[10..]).await?;
    s.end().await?;
    s.check("the stroke went on").await?;

    let out = rc.pool.alloc_write().map_err(err("alloc"))?;
    let read = |plane| Request::ReadTile { doc, layer: LayerId(1), plane, tx: 50, ty: 0, out };
    expect_invalid("a tile of no mask", raw(rc, read(Plane::Mask(0))).await)?;
    match raw(rc, read(Plane::Pixels)).await {
        Ok(Reply::Done) => {}
        other => return Err(format!("a tile that is not there returned {other:?}, expected Done")),
    }
    rc.pool.release(out).map_err(err("release"))?;

    // Dabs without end: the stroke goes, and the layer is as it was.
    let endless = hard(1.0).with(Setting::Spacing, 0.01).with(Setting::Count, 16.0);
    s.begin(1, Plane::Pixels, setup(endless), NONE).await?;
    let far = [Point::new(0.0, 0.0, 0.0), Point::new(8e6, 0.0, 8.0), Point::new(-8e6, 0.0, 16.0)];
    match rc.add_points(&mut s.doc, &far).await {
        Err(PortError::ResourceLimit(_)) => {}
        other => return Err(format!("an endless stroke returned {other:?}, expected ResourceLimit")),
    }
    s.forget_all();
    s.check("after an endless stroke").await
}

pub(crate) async fn crash(rc: &RasterClient) -> Result<(), String> {
    let points = wave(30);
    let mut strokes = vec![];
    for crashes in [false, true] {
        let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
        s.paint_at(1, &[(0, 0), (1, 1)], noise(95)).await?;
        s.begin(1, Plane::Pixels, setup(driven()), NONE).await?;
        s.add(&points[..15]).await?;
        if crashes {
            crash_now(rc).await?;
        }
        s.add(&points[15..]).await?;
        if crashes {
            crash_now(rc).await?;
        }
        s.end().await?;
        s.check("after the end").await?;
        strokes.push(s.shown());
    }
    // The second may have been painted on the CPU after a GPU.
    let off = strokes[0].iter().flatten().zip(strokes[1].iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
    if off > 3.0 / 255.0 { Err(format!("with crashes on the way it is off by {off:.4}")) } else { Ok(()) }
}
