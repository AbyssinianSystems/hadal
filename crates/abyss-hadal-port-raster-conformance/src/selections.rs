// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cases about selections and fills, and a selection worked out pixel by pixel to compare with.

use crate::cases::{crash_now, expect_invalid, mask, raw, spec};
use crate::pictures::{Shown, all_tiles, err, flat, noise, pixels};
use crate::reference;
use crate::strokes::{NONE, hard, setup, wave};
use abyss_hadal_port_raster::{
    Area, Combine, Content, Depth, FillPaint, Layer, LayerId, MAX_CORNERS, MAX_SELECT_RADIUS, Plane, RasterClient, RasterDoc, Reply,
    Request, SelectStep, SelectionTiles, TILE, selection_tile_bytes,
};
use brush_model::{Mode, Point, Setting};

/// Lines in each row of pixels, by the text on [`Area`].
const LINES: u32 = 16;

/// A selection by the text on [`SelectStep`], as simple and as slow as can be.
struct Model {
    size: (u32, u32),
    depth: Depth,
    px: Vec<f64>,
}

impl Model {
    /// What the document has now. Without a selection that counts as all.
    fn of(doc: &RasterDoc) -> Model {
        let (size, depth) = (doc.size(), doc.spec().depth);
        Model { size, depth, px: values(doc).unwrap_or_else(|| vec![1.0; (size.0 * size.1) as usize]) }
    }

    fn at(&self, x: i64, y: i64) -> Option<f64> {
        let (w, h) = (i64::from(self.size.0), i64::from(self.size.1));
        ((0..w).contains(&x) && (0..h).contains(&y)).then(|| self.px[(y * w + x) as usize])
    }

    fn each(&self, f: impl Fn(i64, i64) -> f64) -> Vec<f64> {
        let (w, h) = (i64::from(self.size.0), i64::from(self.size.1));
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect()
    }

    /// The mean of `2 r + 1` values in a row or a column, of which those past the canvas repeat its edge.
    fn blurred(&self, r: i64, step: (i64, i64)) -> Vec<f64> {
        let (w, h) = (i64::from(self.size.0), i64::from(self.size.1));
        let near = |x: i64, y: i64| self.px[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
        self.each(|x, y| (-r..=r).map(|d| near(x + d * step.0, y + d * step.1)).sum::<f64>() / (2 * r + 1) as f64)
    }

    fn take(&mut self, step: &SelectStep) {
        let extreme = |r: u32, pick: fn(f64, f64) -> f64| {
            let r = i64::from(r);
            let disc: Vec<_> =
                (-r..=r).flat_map(|dy| (-r..=r).map(move |dx| (dx, dy))).filter(|(x, y)| x * x + y * y <= r * r + r).collect();
            self.each(|x, y| disc.iter().filter_map(|(dx, dy)| self.at(x + dx, y + dy)).reduce(pick).unwrap_or(0.0))
        };
        let next = match step {
            SelectStep::Nothing => vec![0.0; self.px.len()],
            SelectStep::All | SelectStep::Drop => vec![1.0; self.px.len()],
            SelectStep::Invert => self.px.iter().map(|v| 1.0 - v).collect(),
            SelectStep::Area { area, combine } => {
                let joined = |x: i64, y: i64| {
                    let (m, s) = (self.at(x, y).unwrap_or(0.0), covered(area, x as f64, y as f64));
                    match combine {
                        None => s,
                        Some(Combine::Intersect) => m * s,
                        Some(Combine::Add) => m + s - m * s,
                        Some(Combine::Subtract) => m * (1.0 - s),
                        Some(Combine::Exclude) => m + s - 2.0 * m * s,
                    }
                };
                self.each(joined)
            }
            SelectStep::Feather(r) => {
                let mut soft = Model { px: self.px.clone(), ..*self };
                for r in [r.div_ceil(3), (r + 1) / 3, r / 3].map(i64::from) {
                    soft.px = soft.blurred(r, (1, 0));
                    soft.px = soft.blurred(r, (0, 1));
                }
                soft.px
            }
            SelectStep::Grow(r) => extreme(*r, f64::max),
            SelectStep::Shrink(r) => extreme(*r, f64::min),
        };
        // It is stored after each step.
        self.px = reference::decode(self.depth, &reference::encode(self.depth, next));
    }
}

/// How much of the pixel at (x, y) is in an area.
fn covered(area: &Area, x: f64, y: f64) -> f64 {
    let part = |from: f64, to: f64| (to.min(x + 1.0) - from.max(x)).max(0.0);
    let line = |n: u32| {
        let y = y + (f64::from(n) + 0.5) / f64::from(LINES);
        match area {
            Area::Rectangle { at, size } => {
                let [x0, y0, w, h] = [at[0], at[1], size[0], size[1]].map(f64::from);
                if (y0..y0 + h).contains(&y) { part(x0, x0 + w) } else { 0.0 }
            }
            Area::Ellipse { at, size } => {
                let [x0, y0, w, h] = [at[0], at[1], size[0], size[1]].map(f64::from);
                let v = (y - y0) / h * 2.0 - 1.0;
                let half = (1.0 - v * v).max(0.0).sqrt() * w / 2.0;
                part(x0 + w / 2.0 - half, x0 + w / 2.0 + half)
            }
            Area::Polygon(corners) => {
                let mut crossings = vec![];
                for (i, a) in corners.iter().enumerate() {
                    let (a, b) = (a.map(f64::from), corners[(i + 1) % corners.len()].map(f64::from));
                    if (a[1] <= y) != (b[1] <= y) {
                        crossings.push((a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]), if a[1] <= y { 1 } else { -1 }));
                    }
                }
                crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
                let round = |i: usize| crossings[..=i].iter().map(|c| c.1).sum::<i32>();
                (1..crossings.len()).filter(|i| round(i - 1) != 0).map(|i| part(crossings[i - 1].0, crossings[i].0)).sum()
            }
        }
    };
    (0..LINES).map(line).sum::<f64>() / f64::from(LINES)
}

/// The document's selection row by row, as the host has it.
fn values(doc: &RasterDoc) -> Option<Vec<f64>> {
    let tiles = doc.selection()?;
    let (w, h) = doc.size();
    let mut out = vec![0.0; (w * h) as usize];
    for ((tx, ty), tile) in tiles {
        for (i, v) in reference::decode(doc.spec().depth, tile).into_iter().enumerate() {
            let (x, y) = (tx * TILE + i as u32 % TILE, ty * TILE + i as u32 / TILE);
            if x < w && y < h {
                out[(y * w + x) as usize] = v;
            }
        }
    }
    Some(out)
}

/// How far two premultiplied pictures may be apart when one was worked out from the other's stored pixels.
fn step(depth: Depth) -> f64 {
    if depth == Depth::U8 { 2.04 / 255.0 } else { 4e-4 }
}

/// Compares two pictures pixel by pixel.
fn same<const N: usize>(what: &str, width: u32, got: &[[f64; N]], want: &[[f64; N]], tolerance: f64) -> Result<(), String> {
    for (i, (got, want)) in got.iter().zip(want).enumerate() {
        // `!(<=)`, so that NaN fails too.
        if !got.iter().zip(want).all(|(g, w)| (g - w).abs() <= tolerance) {
            return Err(format!("{what}: ({}, {}) is {got:.4?}, expected {want:.4?}", i as u32 % width, i as u32 / width));
        }
    }
    Ok(())
}

impl Shown<'_> {
    /// Takes a step and compares what is selected.
    async fn select(&mut self, what: &str, step: SelectStep) -> Result<(), String> {
        let mut model = Model::of(&self.doc);
        model.take(&step);
        let drop = step == SelectStep::Drop;
        self.rc.select(&mut self.doc, step).await.map_err(err(what))?;
        let got = values(&self.doc);
        if got.is_none() != drop {
            return Err(format!("{what}: there is {} selection", if drop { "still a" } else { "no" }));
        }
        let pixels = |px: Vec<f64>| px.into_iter().map(|v| [v]).collect::<Vec<_>>();
        let tolerance = if self.doc.spec().depth == Depth::U8 { 1.02 / 255.0 } else { 1e-4 };
        same(what, self.doc.size().0, &pixels(got.unwrap_or(model.px.clone())), &pixels(model.px), tolerance)
    }

    /// Checks that the adapter has the selection the host has.
    async fn check_selection(&mut self, what: &str) -> Result<(), String> {
        // Brings the adapter up to date.
        self.rc.render(&mut self.doc, 0, &[(0, 0)]).await.map_err(err(what))?;
        for at in all_tiles(self.doc.size(), 0) {
            let out = self.rc.pool.alloc_write().map_err(err("alloc"))?;
            let reply = raw(self.rc, Request::ReadSelection { doc: self.doc.id(), tx: at.0, ty: at.1, out }).await;
            let mut tile = vec![0; selection_tile_bytes(self.doc.spec().depth)];
            let (lease, got) = match reply {
                Ok(Reply::Done) => (out, None),
                Ok(Reply::Rendered { .. }) => {
                    let sealed = self.rc.pool.seal(out).map_err(err("seal"))?;
                    self.rc.pool.read_into(sealed, &mut tile).map_err(err("read"))?;
                    (sealed, Some(tile))
                }
                other => return Err(format!("{what}: reading tile {at:?} returned {other:?}")),
            };
            self.rc.pool.release(lease).map_err(err("release"))?;
            let want = self.doc.selection().and_then(|s| s.get(&at));
            if got.as_deref() != want.map(|t| &t[..]) {
                return Err(format!("{what}: the adapter has another tile {at:?}"));
            }
        }
        Ok(())
    }

    async fn fill(&mut self, layer: u64, plane: Plane, paint: FillPaint) -> Result<(), String> {
        let dirty = self.rc.fill(&mut self.doc, LayerId(layer), plane, paint).await.map_err(err("fill"))?;
        self.forget(&dirty);
        Ok(())
    }

    /// What is shown now.
    async fn now(&mut self) -> Result<Vec<[f64; 4]>, String> {
        self.update("a picture").await?;
        Ok(self.shown())
    }
}

fn area(area: Area, combine: Option<Combine>) -> SelectStep {
    SelectStep::Area { area, combine }
}

/// Across the middle of all four tiles.
fn ellipse() -> Area {
    Area::Ellipse { at: [170.3, 180.0], size: [110.0, 80.6] }
}

pub(crate) fn star() -> Area {
    // Each corner to the one after the next, so the middle is gone round twice.
    let corner = |i: i32| {
        let turn = std::f32::consts::TAU * (i * 2) as f32 / 5.0;
        [235.5 + 90.0 * turn.sin(), 190.0 - 90.0 * turn.cos()]
    };
    Area::Polygon((0..5).map(corner).collect())
}

pub(crate) async fn areas(rc: &RasterClient, depth: Depth) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(depth), vec![pixels(1)]).await?;
    if s.doc.selection().is_some() {
        return Err("a new document has a selection".into());
    }
    let edge = TILE as f32;
    for (what, a) in [
        ("a rectangle", Area::Rectangle { at: [20.0, 30.0], size: [260.0, 200.0] }),
        ("a rectangle between pixels", Area::Rectangle { at: [20.25, 30.5], size: [250.6, 230.125] }),
        ("one inside a pixel", Area::Rectangle { at: [20.25, 30.5], size: [0.5, 0.25] }),
        ("one exact tile", Area::Rectangle { at: [0.0, 0.0], size: [edge, edge] }),
        ("one that reaches far past the canvas", Area::Rectangle { at: [-5000.0, 200.0], size: [1e6, 1e6] }),
        ("one beside the canvas", Area::Rectangle { at: [-50.0, 20.0], size: [40.0, 40.0] }),
        ("an ellipse", ellipse()),
        ("an ellipse past the canvas", Area::Ellipse { at: [-60.5, -30.0], size: [330.0, 400.0] }),
        ("a star", star()),
        ("a bent shape", Area::Polygon(vec![[10.0, 10.0], [290.0, 40.0], [150.0, 120.0], [280.0, 265.0], [-40.0, 200.5]])),
    ] {
        s.select(what, area(a, None)).await?;
    }
    s.check_selection("the last one").await?;
    s.select("dropped", SelectStep::Drop).await
}

pub(crate) async fn joins(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    let first = || area(Area::Rectangle { at: [100.5, 100.0], size: [150.0, 130.0] }, None);
    for combine in [Combine::Add, Combine::Subtract, Combine::Intersect, Combine::Exclude] {
        s.select("dropped", SelectStep::Drop).await?;
        s.select(&format!("{combine:?} without a selection"), area(ellipse(), Some(combine))).await?;
        s.select("a rectangle", first()).await?;
        s.select(&format!("{combine:?}"), area(ellipse(), Some(combine))).await?;
        s.select(&format!("{combine:?}, far from it"), area(Area::Rectangle { at: [0.0, 0.0], size: [30.0, 9.5] }, Some(combine))).await?;
    }
    s.select("a rectangle", first()).await?;
    s.select("inverted", SelectStep::Invert).await?;
    s.select("all", SelectStep::All).await?;
    s.select("all, inverted", SelectStep::Invert).await?;
    s.select("nothing", SelectStep::Nothing).await?;
    s.select("nothing, inverted", SelectStep::Invert).await?;
    s.check_selection("at the end").await
}

pub(crate) async fn edges(rc: &RasterClient, depth: Depth) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(depth), vec![pixels(1)]).await?;
    // To the edge of the canvas on one side, and over the edges of tiles.
    let first = || area(Area::Rectangle { at: [-10.0, 120.5], size: [270.0, 120.0] }, None);
    for radius in [1, 2, 9, 40] {
        s.select("a rectangle", first()).await?;
        s.select(&format!("feathered by {radius}"), SelectStep::Feather(radius)).await?;
    }
    for radius in [1, 2, 9] {
        s.select("a rectangle", first()).await?;
        s.select("with a hole", area(ellipse(), Some(Combine::Subtract))).await?;
        s.select(&format!("grown by {radius}"), SelectStep::Grow(radius)).await?;
        s.select(&format!("shrunk by {radius}"), SelectStep::Shrink(radius)).await?;
    }
    s.select("all", SelectStep::All).await?;
    s.select("all, shrunk", SelectStep::Shrink(5)).await?;
    s.select("all, feathered", SelectStep::Feather(5)).await?;
    s.check_selection("at the end").await
}

/// Paints the same with and without a selection: with it, it is mixed with what was there.
pub(crate) async fn strokes_inside(rc: &RasterClient, depth: Depth) -> Result<(), String> {
    let moved = Layer { content: Content::pixels([-37, 20]), mask: mask(0.6), ..pixels(1) };
    let soft = || hard(60.0).with(Setting::Hardness, 0.3).with(Setting::Opacity, 0.8);
    let brush = |mode| brush_model::Brush { mode, ..soft() };
    for (what, plane, mode) in [
        ("painting", Plane::Pixels, Mode::Paint),
        ("erasing", Plane::Pixels, Mode::Erase),
        ("painting a mask", Plane::Mask(0), Mode::Paint),
    ] {
        let mut s = Shown::open(rc, spec(depth), vec![moved.clone()]).await?;
        s.paint_at(1, &[(0, 0), (1, 0), (1, 1)], noise(96)).await?;
        let before = s.now().await?;
        s.stroke(1, plane, setup(brush(mode)), NONE, &wave(20)).await?;
        let painted = s.now().await?;

        let mut s = Shown::open(rc, spec(depth), vec![moved.clone()]).await?;
        s.paint_at(1, &[(0, 0), (1, 0), (1, 1)], noise(96)).await?;
        s.select("a star", area(star(), None)).await?;
        s.select("feathered", SelectStep::Feather(12)).await?;
        let cover = values(&s.doc).unwrap_or_default();
        let mix = |i: usize| std::array::from_fn(|c| before[i][c] + (painted[i][c] - before[i][c]) * cover[i]);
        let want: Vec<[f64; 4]> = (0..cover.len()).map(mix).collect();
        let width = s.doc.size().0;
        s.update("before").await?;
        s.begin(1, plane, setup(brush(mode)), NONE).await?;
        for some in wave(20).chunks(7) {
            s.add(some).await?;
            s.update("on the way").await?;
        }
        s.end().await?;
        same(&format!("{what} inside"), width, &s.now().await?, &want, 1.5 * step(depth))?;
        s.check(&format!("{what}: the host has it")).await?;

        s.begin(1, plane, setup(soft()), NONE).await?;
        s.add(&wave(9)).await?;
        let dirty = rc.cancel_stroke(&mut s.doc).await.map_err(err("cancel"))?;
        s.forget(&dirty);
        s.forget_all();
        s.check(&format!("{what}: a stroke taken back")).await?;

        s.select("nothing", SelectStep::Nothing).await?;
        let tiles = s.doc.tiles(LayerId(1), plane).cloned();
        s.stroke(1, plane, setup(brush(mode)), NONE, &wave(9)).await?;
        if s.doc.tiles(LayerId(1), plane).cloned().unwrap_or_default() != tiles.unwrap_or_default() {
            return Err(format!("{what} with nothing selected changed the layer"));
        }
    }
    Ok(())
}

/// What a fill makes of a premultiplied pixel, of which `k` is selected, times the opacity.
fn filled([r, g, b, a]: [f64; 4], color: [f64; 3], k: f64, mode: Mode) -> [f64; 4] {
    let was = [r, g, b, a];
    let paint = [color[0], color[1], color[2], 1.0];
    std::array::from_fn(|c| match mode {
        Mode::Paint => paint[c] * k + was[c] * (1.0 - k),
        Mode::Behind => was[c] + paint[c] * k * (1.0 - a),
        Mode::Inside => was[c] * (1.0 - k) + paint[c] * k * a,
        Mode::Erase => was[c] * (1.0 - k),
    })
}

/// Fills in every way, and compares with the formula. `inside`: what is selected first.
pub(crate) async fn fills(rc: &RasterClient, depth: Depth, inside: Option<Area>) -> Result<(), String> {
    let moved = Layer { content: Content::pixels([-37, 20]), ..pixels(1) };
    for mode in [Mode::Paint, Mode::Behind, Mode::Inside, Mode::Erase] {
        let mut s = Shown::open(rc, spec(depth), vec![moved.clone()]).await?;
        // The rest of the canvas has no tiles yet.
        s.paint_at(1, &[(0, 0), (1, 1)], noise(97)).await?;
        let (count, width) = ((s.doc.size().0 * s.doc.size().1) as usize, s.doc.size().0);
        let mut cover = vec![1.0; count];
        if let Some(a) = &inside {
            s.select("an area", area(a.clone(), None)).await?;
            s.select("feathered", SelectStep::Feather(7)).await?;
            cover = values(&s.doc).unwrap_or_default();
        }
        for (color, opacity) in [([0.9, 0.2, 0.4], 0.6), ([0.1, 0.7, 0.3], 1.0)] {
            let before = s.now().await?;
            s.fill(1, Plane::Pixels, FillPaint { color: color.map(|c: f64| c as f32), opacity: opacity as f32, mode }).await?;
            let want: Vec<_> = before.iter().zip(&cover).map(|(px, k)| filled(*px, color, k * opacity, mode)).collect();
            same(&format!("{mode:?} at {opacity}"), width, &s.now().await?, &want, step(depth))?;
            s.check(&format!("{mode:?}: the host has it")).await?;
        }
    }
    // A mask, which has no tiles yet either.
    let mut s = Shown::open(rc, spec(depth), vec![Layer { mask: mask(0.25), ..pixels(1) }]).await?;
    s.paint(1, flat([0.2, 0.4, 0.6, 1.0])).await?;
    let mut cover = vec![1.0; (s.doc.size().0 * s.doc.size().1) as usize];
    if let Some(a) = inside {
        s.select("an area", area(a, None)).await?;
        cover = values(&s.doc).unwrap_or_default();
    }
    let mut strength = vec![0.25; cover.len()];
    for (mode, color, grey) in [(Mode::Paint, [1.0, 0.5, 0.0], 0.595), (Mode::Erase, [1.0; 3], 0.0), (Mode::Paint, [1.0; 3], 1.0)] {
        s.fill(1, Plane::Mask(0), FillPaint { color, opacity: 0.75, mode }).await?;
        strength.iter_mut().zip(&cover).for_each(|(m, k)| *m += (grey - *m) * k * 0.75);
        let want: Vec<_> = strength.iter().map(|m| [0.2, 0.4, 0.6, 1.0].map(|c| c * m)).collect();
        same(&format!("{mode:?} on a mask"), s.doc.size().0, &s.now().await?, &want, 1.5 * step(depth))?;
        s.check(&format!("{mode:?} on a mask: the host has it")).await?;
    }
    Ok(())
}

pub(crate) async fn put_back(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    let mut kept: Vec<Option<SelectionTiles>> = vec![None];
    for step in [area(star(), None), SelectStep::Feather(8), SelectStep::All, SelectStep::Nothing, area(ellipse(), None)] {
        s.select("a step", step).await?;
        kept.push(s.doc.selection().cloned());
    }
    for i in [4, 1, 2, 0, 5, 3, 0, 0, 2] {
        rc.set_selection(&mut s.doc, kept[i].clone()).await.map_err(err("put one back"))?;
        if s.doc.selection() != kept[i].as_ref() {
            return Err(format!("number {i} is not what was put back"));
        }
        // Without a selection there is nothing to read.
        if i == 0 {
            s.paint(1, flat([0.0; 4])).await?;
            s.fill(1, Plane::Pixels, RED).await?;
            s.expect("none: all of it is filled", (5, 5), [1.0, 0.0, 0.0, 1.0]).await?;
        } else {
            s.check_selection(&format!("number {i}")).await?;
        }
    }
    Ok(())
}

const RED: FillPaint = FillPaint { color: [1.0, 0.0, 0.0], opacity: 1.0, mode: Mode::Paint };

pub(crate) async fn refusals(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.paint(1, noise(98)).await?;
    let doc = s.doc.id();
    let out = rc.pool.alloc_write().map_err(err("alloc"))?;
    let read = |tx| Request::ReadSelection { doc, tx, ty: 0, out };
    let write = |tx| Request::WriteSelection { doc, tx, ty: 0, tile: None };
    expect_invalid("reading no selection", raw(rc, read(0)).await)?;
    expect_invalid("writing to no selection", raw(rc, write(0)).await)?;
    s.select("a star", area(star(), None)).await?;
    expect_invalid("a tile past the canvas", raw(rc, read(2)).await)?;
    expect_invalid("a tile past the canvas, written", raw(rc, write(2)).await)?;
    let many = vec![[0.0, 0.0]; MAX_CORNERS + 1];
    for (what, step) in [
        ("an empty rectangle", area(Area::Rectangle { at: [5.0, 5.0], size: [0.0, 9.0] }, None)),
        ("an ellipse that is not a number", area(Area::Ellipse { at: [5.0, f32::NAN], size: [9.0, 9.0] }, None)),
        ("two corners", area(Area::Polygon(vec![[0.0, 0.0], [9.0, 9.0]]), None)),
        ("too many corners", area(Area::Polygon(many), None)),
        ("a corner at infinity", area(Area::Polygon(vec![[0.0, 0.0], [9.0, 9.0], [f32::INFINITY, 0.0]]), None)),
        ("a feather of nothing", SelectStep::Feather(0)),
        ("growing too far", SelectStep::Grow(MAX_SELECT_RADIUS + 1)),
        ("shrinking too far", SelectStep::Shrink(u32::MAX)),
    ] {
        expect_invalid(what, raw(rc, Request::Select { doc, step }).await)?;
    }
    expect_invalid("a selection of no document", raw(rc, Request::Select { doc: u64::MAX, step: SelectStep::All }).await)?;
    let fill = |layer, plane, paint| Request::Fill { doc, layer: LayerId(layer), plane, paint };
    expect_invalid("filling no layer", raw(rc, fill(77, Plane::Pixels, RED)).await)?;
    expect_invalid("filling no mask", raw(rc, fill(1, Plane::Mask(0), RED)).await)?;
    let wide = FillPaint { color: [1.5, 0.0, 0.0], ..RED };
    expect_invalid("a colour past 1", raw(rc, fill(1, Plane::Pixels, wide)).await)?;
    expect_invalid("a fill of nothing", raw(rc, fill(1, Plane::Pixels, FillPaint { opacity: 0.0, ..RED })).await)?;
    s.check_selection("after what was refused").await?;

    s.begin(1, Plane::Pixels, setup(hard(40.0)), NONE).await?;
    s.add(&wave(9)).await?;
    expect_invalid("selecting while painting", raw(rc, Request::Select { doc, step: SelectStep::All }).await)?;
    expect_invalid("a selection tile while painting", raw(rc, write(0)).await)?;
    expect_invalid("reading the selection while painting", raw(rc, read(0)).await)?;
    expect_invalid("filling while painting", raw(rc, fill(1, Plane::Pixels, RED)).await)?;
    s.end().await?;
    s.check("the stroke went on").await?;
    rc.pool.release(out).map_err(err("release"))?;

    s.set(1, |l| l.mask = mask(0.5)).await?;
    for mode in [Mode::Behind, Mode::Inside] {
        expect_invalid(&format!("{mode:?} on a mask"), raw(rc, fill(1, Plane::Mask(0), FillPaint { mode, ..RED })).await)?;
    }
    Ok(())
}

pub(crate) async fn crash(rc: &RasterClient) -> Result<(), String> {
    let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
    s.paint(1, noise(99)).await?;
    s.select("a star", area(star(), None)).await?;
    crash_now(rc).await?;
    s.select("grown by the next adapter", SelectStep::Grow(6)).await?;
    s.check_selection("grown").await?;
    let before = s.now().await?;
    crash_now(rc).await?;
    s.fill(1, Plane::Pixels, RED).await?;
    let cover = values(&s.doc).unwrap_or_default();
    let want: Vec<_> = before.iter().zip(&cover).map(|(px, k)| filled(*px, [1.0, 0.0, 0.0], *k, Mode::Paint)).collect();
    same("filled by the next adapter", s.doc.size().0, &s.now().await?, &want, step(Depth::U8))?;
    s.check("the host has the fill").await?;
    // Outside the star.
    s.stroke(1, Plane::Pixels, setup(hard(30.0)), NONE, &[Point::new(20.0, 20.0, 0.0), Point::new(60.0, 20.0, 9.0)]).await?;
    same("a stroke outside", s.doc.size().0, &s.now().await?, &want, step(Depth::U8))
}

/// The same stroke across a soft star, with and without a crash on the way.
pub(crate) async fn crash_in_stroke(rc: &RasterClient) -> Result<(), String> {
    let mut pictures = vec![];
    for crashes in [false, true] {
        let mut s = Shown::open(rc, spec(Depth::U8), vec![pixels(1)]).await?;
        s.paint(1, noise(99)).await?;
        s.select("a star", area(star(), None)).await?;
        s.select("feathered", SelectStep::Feather(9)).await?;
        s.begin(1, Plane::Pixels, setup(hard(60.0)), NONE).await?;
        for (i, some) in wave(20).chunks(7).enumerate() {
            if crashes && i == 1 {
                crash_now(rc).await?;
            }
            s.add(some).await?;
        }
        s.end().await?;
        pictures.push(s.now().await?);
        s.check("the host has the stroke").await?;
    }
    same("a stroke with a crash on the way", spec(Depth::U8).width, &pictures[1], &pictures[0], 0.0)
}
