// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Test pictures, and a host's view of a document compared with the reference.

use crate::reference::{self, Tiles};
use abyss_hadal_port_raster::{
    Content, Depth, DocSpec, Graph, GraphDelta, Layer, LayerId, Plane, RasterClient, RasterDoc, Rect, Request, TILE, tile_grid, tiles_under,
};
use port_harness::PortError;
use port_harness::supervisor::CallOptions;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

/// Not a multiple of the tile edge, so edge tiles are partial.
pub const SIZE: (u32, u32) = (300, 270);

pub fn err(what: &str) -> impl Fn(PortError) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// Hash of a pixel position (the finaliser of MurmurHash3).
fn hash(seed: u32, x: i32, y: i32) -> u32 {
    let mut h = seed.wrapping_mul(0x9E37_79B1) ^ (x as u32).wrapping_mul(0x85EB_CA6B) ^ (y as u32).wrapping_mul(0xC2B2_AE35);
    h = (h ^ (h >> 16)).wrapping_mul(0x85EB_CA6B);
    h = (h ^ (h >> 13)).wrapping_mul(0xC2B2_AE35);
    h ^ (h >> 16)
}

/// Unrelated colours in every pixel, with plenty of greys, pure channels, and full, partial and no
/// alpha.
///
/// Colours of 0 and 1 come only with full alpha: dodge and burn jump there, and an engine that gets
/// 0.9999999 back from premultiplied 1.0 is not wrong.
pub fn noise(seed: u32) -> impl Fn(i32, i32) -> [f64; 4] {
    move |x, y| {
        let [r, g, b, a] = hash(seed, x, y).to_le_bytes();
        let kind = hash(seed ^ 0xA5A5, x, y);
        let alpha = match kind % 8 {
            0 => 0,
            1..=3 => 255,
            _ => a.max(1),
        };
        let mut c = match kind / 8 % 8 {
            0 => [r, r, r],
            1 => [r, g, b].map(|v| if v < 128 { 0 } else { 255 }),
            _ => [r, g, b],
        };
        if alpha < 255 {
            c = c.map(|v| v.clamp(1, 254));
        }
        [c[0], c[1], c[2], alpha].map(|v| f64::from(v) / 255.0)
    }
}

/// Slow changes only, so a preview of the blend and a blend of previews agree.
pub fn smooth(phase: f64) -> impl Fn(i32, i32) -> [f64; 4] {
    move |x, y| {
        let wave = |v: i32, len: f64| 0.5 + 0.4 * ((f64::from(v) / len + phase) * std::f64::consts::TAU).sin();
        [wave(x, 400.0), wave(y, 500.0), wave(x + y, 600.0), 1.0]
    }
}

pub fn flat(c: [f64; 4]) -> impl Fn(i32, i32) -> [f64; 4] {
    move |_, _| c
}

/// One RGBA tile of a picture given in the plane's coordinates.
pub fn pixel_tile(depth: Depth, (tx, ty): (i32, i32), picture: &impl Fn(i32, i32) -> [f64; 4]) -> Arc<[u8]> {
    reference::encode(depth, positions(tx, ty).flat_map(|(x, y)| picture(x, y))).into()
}

pub fn mask_tile(depth: Depth, (tx, ty): (i32, i32), picture: &impl Fn(i32, i32) -> f64) -> Arc<[u8]> {
    reference::encode(depth, positions(tx, ty).map(|(x, y)| picture(x, y))).into()
}

fn positions(tx: i32, ty: i32) -> impl Iterator<Item = (i32, i32)> {
    let edge = TILE as i32;
    (0..edge * edge).map(move |i| (tx * edge + i % edge, ty * edge + i / edge))
}

/// The tiles that cover the canvas for a plane at offset 0.
pub const COVER: [(i32, i32); 4] = [(0, 0), (1, 0), (0, 1), (1, 1)];

pub fn pixels(id: u64) -> Layer {
    Layer::new(LayerId(id), Content::pixels([0, 0]))
}

pub fn all_tiles(size: (u32, u32), level: u8) -> Vec<(u32, u32)> {
    let (cols, rows) = tile_grid(size, level);
    (0..rows).flat_map(|ty| (0..cols).map(move |tx| (tx, ty))).collect()
}

/// How far a stored sample may be from the exact value, on the 0..=1 scale: one step in `U8` (half
/// each for colour and alpha), and room for `f32` arithmetic in the others.
fn tolerance(depth: Depth) -> f64 {
    match depth {
        Depth::U8 => 1.02 / 255.0,
        Depth::U16 => 4.0 / 65535.0,
        Depth::F32 => 1e-4,
    }
}

/// How far a preview may be: engines are free in how they shrink.
const PREVIEW_TOLERANCE: f64 = 0.03;

/// A document and its tiles as a host keeps them: after an edit only the tiles the adapter
/// reported are rendered again, so a report that misses some leaves old pixels here.
pub struct Shown<'a> {
    pub rc: &'a RasterClient,
    pub doc: RasterDoc,
    tiles: BTreeMap<(u32, u32), Arc<[u8]>>,
    /// The document's tiles decoded for the reference, each with the tile it was made from.
    decoded: Mutex<Decoded>,
}

type Decoded = HashMap<(LayerId, Plane, (i32, i32)), (Arc<[u8]>, Arc<[f64]>)>;

impl Drop for Shown<'_> {
    /// Closes the document: the next case may run on the same adapter, whose cache open documents share.
    fn drop(&mut self) {
        // Sent now, and nobody waits for the reply.
        drop(self.rc.client.start_call(Request::Close { doc: self.doc.id() }, CallOptions::default()));
    }
}

impl<'a> Shown<'a> {
    pub async fn open(rc: &'a RasterClient, spec: DocSpec, layers: Vec<Layer>) -> Result<Shown<'a>, String> {
        let doc = rc.create(spec, Graph { layers }).await.map_err(err("create"))?;
        Ok(Shown { rc, doc, tiles: BTreeMap::new(), decoded: Mutex::default() })
    }

    /// Fills the canvas on one layer. Meant for before the first check.
    pub async fn paint(&mut self, id: u64, picture: impl Fn(i32, i32) -> [f64; 4]) -> Result<(), String> {
        self.paint_at(id, &COVER, picture).await
    }

    pub async fn paint_at(&mut self, id: u64, at: &[(i32, i32)], picture: impl Fn(i32, i32) -> [f64; 4]) -> Result<(), String> {
        let depth = self.doc.spec().depth;
        let edits = at.iter().map(|&at| (at, Some(pixel_tile(depth, at, &picture)))).collect();
        self.write(id, Plane::Pixels, edits).await
    }

    /// Paints the plain mask's tiles.
    pub async fn paint_mask(&mut self, id: u64, at: &[(i32, i32)], picture: impl Fn(i32, i32) -> f64) -> Result<(), String> {
        self.paint_shape(id, 0, at, picture).await
    }

    /// Paints the tiles of one painted shape in a mask.
    pub async fn paint_shape(&mut self, id: u64, shape: u32, at: &[(i32, i32)], picture: impl Fn(i32, i32) -> f64) -> Result<(), String> {
        let depth = self.doc.spec().depth;
        let edits = at.iter().map(|&at| (at, Some(mask_tile(depth, at, &picture)))).collect();
        self.write(id, Plane::Mask(shape), edits).await
    }

    pub async fn write(&mut self, id: u64, plane: Plane, edits: Vec<abyss_hadal_port_raster::TileEdit>) -> Result<(), String> {
        let dirty = self.rc.write_tiles(&mut self.doc, LayerId(id), plane, edits).await.map_err(err("write tiles"))?;
        self.forget(&dirty);
        Ok(())
    }

    pub async fn apply(&mut self, deltas: Vec<GraphDelta>) -> Result<(), String> {
        let dirty = self.rc.apply(&mut self.doc, deltas).await.map_err(err("apply"))?;
        self.forget(&dirty);
        Ok(())
    }

    /// Changes one layer in place.
    pub async fn set(&mut self, id: u64, change: impl FnOnce(&mut Layer)) -> Result<(), String> {
        let mut layer = self.doc.graph().layer(LayerId(id)).cloned().ok_or("no such layer in the test")?;
        change(&mut layer);
        self.apply(vec![GraphDelta::Set(layer)]).await
    }

    pub fn forget(&mut self, dirty: &[Rect]) {
        for at in tiles_under(self.doc.size(), 0, dirty) {
            self.tiles.remove(&at);
        }
    }

    /// Throws away what is shown, so the next check compares the adapter's current state.
    pub fn forget_all(&mut self) {
        self.tiles.clear();
    }

    /// Renders what is missing and compares the whole canvas with the reference.
    pub async fn check(&mut self, what: &str) -> Result<(), String> {
        self.update(what).await?;
        self.compare(0, &self.tiles, tolerance(self.doc.spec().depth)).map_err(|e| format!("{what}: {e}"))
    }

    /// Renders what is missing.
    pub async fn update(&mut self, what: &str) -> Result<(), String> {
        let missing: Vec<_> = all_tiles(self.doc.size(), 0).into_iter().filter(|at| !self.tiles.contains_key(at)).collect();
        self.tiles.extend(self.rc.render(&mut self.doc, 0, &missing).await.map_err(err(what))?);
        Ok(())
    }

    /// Every pixel shown, row by row, premultiplied. Missing ones are transparent.
    pub fn shown(&self) -> Vec<[f64; 4]> {
        let (w, h) = self.doc.size();
        let depth = self.doc.spec().depth;
        let tiles: BTreeMap<_, _> = self.tiles.iter().map(|(at, t)| (*at, reference::decode(depth, t))).collect();
        let pixel = |x: u32, y: u32| {
            let tile = tiles.get(&(x / TILE, y / TILE))?;
            let &[r, g, b, a] = tile[((y % TILE * TILE + x % TILE) * 4) as usize..].first_chunk()?;
            Some(reference::premultiply(([r, g, b], a)))
        };
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| pixel(x, y).unwrap_or_default()).collect()
    }

    /// The same, as far as a preview has to agree.
    pub async fn check_roughly(&mut self, what: &str) -> Result<(), String> {
        self.check_preview(0).await.map_err(|e| format!("{what}: {e}"))
    }

    pub async fn check_preview(&mut self, level: u8) -> Result<(), String> {
        let at = all_tiles(self.doc.size(), level);
        let tiles = self.rc.render(&mut self.doc, level, &at).await.map_err(err("preview"))?;
        self.compare(level, &tiles.into_iter().collect(), PREVIEW_TOLERANCE).map_err(|e| format!("level {level}: {e}"))
    }

    fn compare(&self, level: u8, got: &BTreeMap<(u32, u32), Arc<[u8]>>, tolerance: f64) -> Result<(), String> {
        let (spec, graph) = (self.doc.spec(), self.doc.graph());
        let mut tiles = Tiles::default();
        let mut decoded = self.decoded.lock().unwrap_or_else(PoisonError::into_inner);
        let mut before = std::mem::take(&mut *decoded);
        for layer in &graph.layers {
            for plane in layer.planes() {
                for (at, tile) in self.doc.tiles(layer.id, plane).into_iter().flatten() {
                    let key = (layer.id, plane, *at);
                    let samples = match before.remove(&key) {
                        Some((of, samples)) if Arc::ptr_eq(&of, tile) => samples,
                        _ => reference::stored(spec.depth, plane, tile),
                    };
                    tiles.insert(layer.id, plane, *at, samples.clone());
                    decoded.insert(key, (tile.clone(), samples));
                }
            }
        }
        let want = reference::composite(spec, graph, &tiles);
        for (&at, got) in got {
            let got = reference::decode(spec.depth, got);
            for (i, (got, want)) in got.as_chunks::<4>().0.iter().zip(want.tile(level, at)).enumerate() {
                let &[r, g, b, a] = got;
                // Premultiplied, so colour counts as much as it shows.
                let shown = reference::premultiply(([r, g, b], a));
                // `!(<=)`, so that NaN fails too.
                if !shown.iter().zip(want).all(|(g, w)| (g - w).abs() <= tolerance * w.abs().max(1.0)) {
                    let (x, y) = (i as u32 % TILE, i as u32 / TILE);
                    return Err(format!("tile {at:?} is wrong from pixel ({x}, {y}): {shown:.4?}, expected {want:.4?} (premultiplied)"));
                }
            }
        }
        Ok(())
    }
}
