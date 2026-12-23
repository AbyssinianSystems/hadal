// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an edit can have changed on the canvas. Too much costs time, too little leaves old pixels.

use crate::model::{Content, Layer, MaskStep};
use crate::region::Rect;
use crate::{Document, PlaneId};
use std::collections::HashMap;

/// More rectangles than this become one around them all.
const MAX_RECTS: usize = 64;

/// Everything a change to layer `id` itself can show in. `None`: nothing.
pub fn of_layer(doc: &Document, id: u64) -> Option<Rect> {
    let place = find(&doc.layers, id)?;
    // What is clipped to a layer changes it only where it is.
    Some(extent(doc, place.shown_in)?.grow(place.spread, doc.canvas(0)))
}

/// How far a change to `plane` spreads at full size. `None`: it shows nowhere.
pub fn spread(layers: &[Layer], plane: PlaneId) -> Option<u32> {
    let (PlaneId::Pixels(id) | PlaneId::Mask(id, _)) = plane;
    Some(find(layers, id)?.spread)
}

struct Place<'a> {
    /// The layer whose pixels limit the change: itself, or what it is clipped to.
    shown_in: &'a Layer,
    /// How far everything that reads the change reads, added up.
    spread: u32,
}

/// `None` also if it is hidden.
fn find(layers: &[Layer], id: u64) -> Option<Place<'_>> {
    layers.iter().enumerate().filter(|(_, l)| l.visible).find_map(|(i, layer)| {
        let place = within(layer, id)?;
        Some(Place { spread: place.spread + reads_below(&layers[i + 1..]), ..place })
    })
}

fn within(layer: &Layer, id: u64) -> Option<Place<'_>> {
    let mask = mask_reach(layer);
    if layer.id == id {
        let own = if let Content::Adjustment(op) = &layer.content { op.reach() } else { 0 };
        return Some(Place { shown_in: layer, spread: own + mask + reads_below(&layer.clipped) });
    }
    if let Some(place) = find(&layer.clipped, id) {
        return Some(Place { shown_in: layer, spread: place.spread + mask });
    }
    let Content::Group { layers, .. } = &layer.content else { return None };
    let place = find(layers, id)?;
    Some(Place { spread: place.spread + reads_below(&layer.clipped) + mask, ..place })
}

fn mask_reach(layer: &Layer) -> u32 {
    layer.mask.iter().map(MaskStep::reach).sum()
}

/// How far these layers read what is below them.
fn reads_below(layers: &[Layer]) -> u32 {
    let one = |l: &Layer| {
        mask_reach(l)
            + match &l.content {
                Content::Adjustment(op) => op.reach(),
                Content::Group { isolated: false, layers } => reads_below(layers),
                _ => 0,
            }
    };
    layers.iter().filter(|l| l.visible).map(one).sum()
}

/// Where a layer has pixels, or can change what is below.
fn extent(doc: &Document, layer: &Layer) -> Option<Rect> {
    if !layer.visible {
        return None;
    }
    if layer.composite.clears() {
        return Some(doc.canvas(0));
    }
    match &layer.content {
        Content::Pixels { .. } => doc.planes.get(&PlaneId::Pixels(layer.id))?.extent(doc.size),
        Content::Fill(_) | Content::Adjustment(_) => Some(doc.canvas(0)),
        Content::Group { layers, .. } => layers.iter().filter_map(|l| extent(doc, l)).reduce(|a, b| a.hull(b)),
    }
}

/// The layers that lose or gain something clipped to them although nobody names either: a layer put
/// between two takes over what was clipped to the lower one.
pub fn rebased(old: &[Layer], new: &[Layer]) -> Vec<u64> {
    let (old, new) = (bases(old), bases(new));
    let mut out = vec![];
    for (id, base) in &old {
        match new.get(id) {
            Some(now) if now == base => {}
            now => out.extend([Some(*base), now.copied()].into_iter().flatten()),
        }
    }
    out.extend(new.iter().filter(|(id, _)| !old.contains_key(id)).map(|(_, base)| *base));
    out
}

/// Each clipped layer, and what it is clipped to.
fn bases(layers: &[Layer]) -> HashMap<u64, u64> {
    let mut out = HashMap::new();
    for layer in layers {
        out.extend(layer.clipped.iter().map(|c| (c.id, layer.id)));
        for l in std::iter::once(layer).chain(&layer.clipped) {
            if let Content::Group { layers, .. } = &l.content {
                out.extend(bases(layers));
            }
        }
    }
    out
}

/// Fewer rectangles for the same pixels, or some more.
pub fn tidy(rects: Vec<Rect>) -> Vec<Rect> {
    let mut out: Vec<Rect> = vec![];
    for r in rects.into_iter().filter(|r| !r.is_empty()) {
        if !out.iter().any(|o| o.and(r) == r) {
            out.retain(|o| r.and(*o) != *o);
            out.push(r);
        }
    }
    if out.len() > MAX_RECTS { out.into_iter().reduce(|a, b| a.hull(b)).into_iter().collect() } else { out }
}
