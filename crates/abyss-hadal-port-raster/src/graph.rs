// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The layer graph: a document's desired state, without its pixels. How it composites is in
//! `docs/design-raster-port.md`, "Compositing".

use crate::Plane;
use port_harness::PortError;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const MAX_LAYERS: usize = 8192;
/// Groups inside groups.
pub const MAX_NESTING: usize = 32;
/// How far a layer or mask can be moved either way, and how far its tiles can reach from its own
/// origin. Keeps every sum of the two far from overflow.
pub const MAX_OFFSET: i32 = 1 << 23;
pub const MAX_BLUR_RADIUS: u32 = 500;

/// Picked by the host; unique in its document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Schema)]
pub struct LayerId(pub u64);

/// Every layer, bottom to top among those with the same `parent`. A flat list, so moving a group
/// moves no children, and where a group stands relative to its own children means nothing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Schema)]
pub struct Graph {
    pub layers: Vec<Layer>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Layer {
    pub id: LayerId,
    /// The group it is in. `None`: the document.
    pub parent: Option<LayerId>,
    pub content: Content,
    pub blend: BlendMode,
    /// 0 to 1.
    pub opacity: f32,
    pub visible: bool,
    /// Shows only where the layer it is clipped to has pixels: the nearest one below it, in the
    /// same group, that is not clipped itself.
    pub clip: bool,
    pub mask: Option<Mask>,
}

impl Layer {
    /// A visible, opaque, `Normal` layer in the document itself.
    pub fn new(id: LayerId, content: Content) -> Layer {
        Layer { id, parent: None, content, blend: BlendMode::Normal, opacity: 1.0, visible: true, clip: false, mask: None }
    }

    /// Where `plane` sits on the canvas. `None` if the layer has no such plane.
    pub fn offset(&self, plane: Plane) -> Option<[i32; 2]> {
        match (plane, &self.content, &self.mask) {
            (Plane::Pixels, Content::Pixels { offset }, _) => Some(*offset),
            (Plane::Mask, _, Some(mask)) => Some(mask.offset),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Content {
    /// Tiles the host writes with `WriteTile`. `offset` moves them on the canvas.
    Pixels { offset: [i32; 2] },
    /// Changes what is below it, in its own group if that is isolated.
    Adjustment(Op),
    /// Layers that name this one as their `parent`. Isolated: they composite on their own, and
    /// the result blends as one layer. Not isolated ("pass through"): they composite straight
    /// onto what is below the group, which must then be `Normal` and not clipped.
    Group { isolated: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Mask {
    pub offset: [i32; 2],
    /// The value where the mask has no tile, 0 to 1.
    pub outside: f32,
    /// Off: the layer shows as if it had no mask. The tiles stay.
    pub enabled: bool,
}

/// An operation an adjustment layer runs. More arrive with the filter batches
/// (`docs/raster-engine.md`). Parameters out of the stated range are refused, never clamped.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Op {
    /// `1 - c` for each colour channel.
    Invert,
    /// Each colour channel: `x = clamp((c - in_black) / (in_white - in_black), 0, 1)`, then
    /// `out_black + x^(1 / gamma) * (out_white - out_black)`. `in_black < in_white`,
    /// `gamma` 0.01 to 100, the outputs 0 to 1 in either order.
    Levels { in_black: f32, in_white: f32, gamma: f32, out_black: f32, out_white: f32 },
    /// The mean of the `2 * radius + 1` square around each pixel, with premultiplied alpha. Past
    /// the canvas edge the nearest canvas pixel repeats. Radius 1 to [`MAX_BLUR_RADIUS`].
    BoxBlur { radius: u32 },
}

impl Op {
    /// What the adapter must declare to run it.
    pub const fn capability(&self) -> &'static str {
        match self {
            Op::Invert => "raster.op.invert",
            Op::Levels { .. } => "raster.op.levels",
            Op::BoxBlur { .. } => "raster.op.box-blur",
        }
    }

    /// How many pixels away it reads: how far it spreads a change below it, and how far past a
    /// tile it needs its input.
    pub const fn reach(&self) -> u32 {
        match self {
            Op::Invert | Op::Levels { .. } => 0,
            Op::BoxBlur { radius } => *radius,
        }
    }

    fn check(&self) -> Result<(), String> {
        let ok = match *self {
            Op::Invert => true,
            Op::Levels { in_black, in_white, gamma, out_black, out_white } => {
                in_black.is_finite()
                    && in_white.is_finite()
                    && in_black < in_white
                    && (0.01..=100.0).contains(&gamma)
                    && (0.0..=1.0).contains(&out_black)
                    && (0.0..=1.0).contains(&out_white)
            }
            Op::BoxBlur { radius } => (1..=MAX_BLUR_RADIUS).contains(&radius),
        };
        if ok { Ok(()) } else { Err(format!("a parameter is out of range: {self:?}")) }
    }
}

/// How a layer's colour `s` mixes with the colour `b` below it. The W3C Compositing Level 1
/// formulas, except the last four, which it does not have.
///
/// `F32` documents can hold colours outside 0 to 1. [`BlendMode::keeps_range`] says which modes
/// use them as they are; the others clamp both colours to 0..=1 first. In `U8` and `U16`
/// documents every result is clamped to 0..=1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// `b + s`
    LinearDodge,
    /// `max(b + s - 1, 0)`
    LinearBurn,
    /// `max(b - s, 0)`
    Subtract,
    /// `min(b / s, 1)`; for `s = 0`, 0 where `b = 0` and 1 elsewhere.
    Divide,
}

impl BlendMode {
    pub const ALL: [BlendMode; 20] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::LinearDodge,
        BlendMode::LinearBurn,
        BlendMode::Subtract,
        BlendMode::Divide,
    ];

    /// What the adapter must declare to use it. `Normal` always works.
    pub const fn capability(self) -> Option<&'static str> {
        Some(match self {
            BlendMode::Normal => return None,
            BlendMode::Multiply => "raster.blend.multiply",
            BlendMode::Screen => "raster.blend.screen",
            BlendMode::Overlay => "raster.blend.overlay",
            BlendMode::Darken => "raster.blend.darken",
            BlendMode::Lighten => "raster.blend.lighten",
            BlendMode::ColorDodge => "raster.blend.color-dodge",
            BlendMode::ColorBurn => "raster.blend.color-burn",
            BlendMode::HardLight => "raster.blend.hard-light",
            BlendMode::SoftLight => "raster.blend.soft-light",
            BlendMode::Difference => "raster.blend.difference",
            BlendMode::Exclusion => "raster.blend.exclusion",
            BlendMode::Hue => "raster.blend.hue",
            BlendMode::Saturation => "raster.blend.saturation",
            BlendMode::Color => "raster.blend.color",
            BlendMode::Luminosity => "raster.blend.luminosity",
            BlendMode::LinearDodge => "raster.blend.linear-dodge",
            BlendMode::LinearBurn => "raster.blend.linear-burn",
            BlendMode::Subtract => "raster.blend.subtract",
            BlendMode::Divide => "raster.blend.divide",
        })
    }

    /// Whether colours outside 0 to 1 pass through it in an `F32` document.
    pub const fn keeps_range(self) -> bool {
        matches!(
            self,
            BlendMode::Normal
                | BlendMode::Multiply
                | BlendMode::Darken
                | BlendMode::Lighten
                | BlendMode::Difference
                | BlendMode::LinearDodge
        )
    }
}

/// One edit. Each states its result and not a difference, so applying it twice is harmless.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum GraphDelta {
    /// Replaces the layer with the same id, where it stands. For every property change.
    Set(Layer),
    /// Puts the layer in the list right before `before` (so under it, among siblings), or last
    /// (on top). A layer with the same id moves there: this adds, reorders and regroups.
    Place { layer: Layer, before: Option<LayerId> },
    /// Takes out the layer and everything inside it. One that is not there is fine.
    Remove(LayerId),
}

fn invalid(m: String) -> PortError {
    PortError::InvalidRequest(m)
}

impl Graph {
    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    /// The layers directly in `parent`, bottom to top.
    pub fn children(&self, parent: Option<LayerId>) -> impl Iterator<Item = &Layer> {
        self.layers.iter().filter(move |l| l.parent == parent)
    }

    /// Whether the graph has a place for tiles of `plane` on `layer`.
    pub fn has_plane(&self, layer: LayerId, plane: Plane) -> bool {
        self.layer(layer).is_some_and(|l| l.offset(plane).is_some())
    }

    /// The graph after `deltas`, checked. `self` is what remains if they are refused.
    pub fn applied(&self, deltas: &[GraphDelta]) -> Result<Graph, PortError> {
        let mut layers = self.layers.clone();
        for delta in deltas {
            match delta {
                GraphDelta::Set(layer) => {
                    let at = layers.iter().position(|l| l.id == layer.id);
                    layers[at.ok_or_else(|| invalid(format!("cannot set {:?}: no such layer", layer.id)))?] = layer.clone();
                }
                GraphDelta::Place { layer, before } => {
                    layers.retain(|l| l.id != layer.id);
                    let at = match before {
                        None => layers.len(),
                        Some(b) => {
                            let at = layers.iter().position(|l| l.id == *b);
                            at.ok_or_else(|| invalid(format!("cannot place {:?} before {b:?}: no such layer", layer.id)))?
                        }
                    };
                    layers.insert(at, layer.clone());
                }
                GraphDelta::Remove(id) => {
                    let mut gone = HashSet::from([*id]);
                    // A child can stand before its group in the list, so repeat until nothing is added.
                    while layers.iter().any(|l| l.parent.is_some_and(|p| gone.contains(&p)) && gone.insert(l.id)) {}
                    layers.retain(|l| !gone.contains(&l.id));
                }
            }
        }
        let next = Graph { layers };
        next.validate()?;
        Ok(next)
    }

    /// The checks both sides make on a whole graph.
    pub fn validate(&self) -> Result<(), PortError> {
        if self.layers.len() > MAX_LAYERS {
            return Err(PortError::ResourceLimit(format!("{} layers, the limit is {MAX_LAYERS}", self.layers.len())));
        }
        let by_id: HashMap<LayerId, &Layer> = self.layers.iter().map(|l| (l.id, l)).collect();
        if by_id.len() != self.layers.len() {
            return Err(invalid("two layers have the same id".into()));
        }
        // The last layer that is not clipped, per group: what a clipped one above it clips to.
        let mut base: HashMap<Option<LayerId>, &Layer> = HashMap::new();
        for layer in &self.layers {
            let refuse = |m: &str| Err(invalid(format!("{:?}: {m}", layer.id)));
            if let Err(m) = check_values(layer) {
                return refuse(&m);
            }
            let (mut parent, mut depth) = (layer.parent, 0);
            while let Some(id) = parent {
                match by_id.get(&id) {
                    Some(Layer { content: Content::Group { .. }, parent: up, .. }) => parent = *up,
                    Some(_) => return refuse("its parent is not a group"),
                    None => return refuse("its parent does not exist"),
                }
                depth += 1;
                // Also ends a cycle of groups.
                if depth > MAX_NESTING {
                    return refuse("groups are nested too deep, or in a circle");
                }
            }
            if layer.content == (Content::Group { isolated: false }) && (layer.clip || layer.blend != BlendMode::Normal) {
                return refuse("a pass-through group must be Normal and not clipped");
            }
            if !layer.clip {
                base.insert(layer.parent, layer);
            } else {
                match base.get(&layer.parent).map(|b| &b.content) {
                    Some(Content::Pixels { .. } | Content::Group { isolated: true }) => {}
                    Some(_) => return refuse("it is clipped to a layer without pixels of its own"),
                    None => return refuse("it is clipped, with nothing below it"),
                }
            }
        }
        Ok(())
    }
}

fn check_values(layer: &Layer) -> Result<(), String> {
    let unit = |what: &str, v: f32| if (0.0..=1.0).contains(&v) { Ok(()) } else { Err(format!("{what} {v} is not in 0..=1")) };
    unit("opacity", layer.opacity)?;
    if let Some(mask) = &layer.mask {
        unit("mask value", mask.outside)?;
    }
    if let Content::Adjustment(op) = &layer.content {
        op.check()?;
    }
    for plane in [Plane::Pixels, Plane::Mask] {
        if let Some(offset) = layer.offset(plane)
            && offset.iter().any(|v| v.unsigned_abs() > MAX_OFFSET.unsigned_abs())
        {
            return Err(format!("offset {offset:?} is past {MAX_OFFSET}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(id: u64) -> Layer {
        Layer::new(LayerId(id), Content::Pixels { offset: [0, 0] })
    }
    fn group(id: u64) -> Layer {
        Layer::new(LayerId(id), Content::Group { isolated: true })
    }
    fn within(parent: u64, layer: Layer) -> Layer {
        Layer { parent: Some(LayerId(parent)), ..layer }
    }
    fn clipped(layer: Layer) -> Layer {
        Layer { clip: true, ..layer }
    }
    fn place(layer: Layer, before: Option<u64>) -> GraphDelta {
        GraphDelta::Place { layer, before: before.map(LayerId) }
    }
    fn ids(g: &Graph) -> Vec<u64> {
        g.layers.iter().map(|l| l.id.0).collect()
    }
    fn refused(layers: Vec<Layer>) -> String {
        match (Graph { layers }).validate() {
            Err(PortError::InvalidRequest(m)) => m,
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn place_adds_moves_and_regroups() {
        let g = Graph::default().applied(&[place(pixels(1), None), place(pixels(2), None), place(pixels(3), Some(2))]).unwrap();
        assert_eq!(ids(&g), [1, 3, 2]);
        let moved = g.applied(&[place(pixels(1), None)]).unwrap();
        assert_eq!(ids(&moved), [3, 2, 1]);
        assert_eq!(moved.applied(&[place(pixels(1), None)]).unwrap(), moved, "twice is harmless");
        let grouped = g.applied(&[place(group(9), None), place(within(9, pixels(1)), None)]).unwrap();
        assert_eq!(grouped.children(Some(LayerId(9))).map(|l| l.id.0).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn remove_takes_the_whole_group() {
        let g = Graph { layers: vec![within(5, pixels(1)), within(6, group(5)), group(6), pixels(2)] };
        g.validate().unwrap();
        assert_eq!(ids(&g.applied(&[GraphDelta::Remove(LayerId(6))]).unwrap()), [2]);
        assert_eq!(g.applied(&[GraphDelta::Remove(LayerId(77))]).unwrap(), g);
    }

    #[test]
    fn only_the_result_of_a_list_is_checked() {
        let g = Graph { layers: vec![pixels(1), clipped(pixels(2))] };
        assert!(g.applied(&[GraphDelta::Remove(LayerId(1))]).is_err());
        let both = [GraphDelta::Remove(LayerId(1)), GraphDelta::Set(pixels(2))];
        assert_eq!(ids(&g.applied(&both).unwrap()), [2]);
    }

    #[test]
    fn broken_graphs_are_refused() {
        assert!(refused(vec![pixels(1), pixels(1)]).contains("same id"));
        assert!(refused(vec![within(9, pixels(1))]).contains("does not exist"));
        assert!(refused(vec![pixels(1), within(1, pixels(2))]).contains("not a group"));
        assert!(refused(vec![within(2, group(1)), within(1, group(2))]).contains("circle"));
        assert!(refused(vec![clipped(pixels(1))]).contains("nothing below"));
        let invert = Layer::new(LayerId(1), Content::Adjustment(Op::Invert));
        assert!(refused(vec![invert, clipped(pixels(2))]).contains("without pixels"));
        // Clipping never crosses into another group.
        assert!(refused(vec![pixels(1), group(2), within(2, clipped(pixels(3)))]).contains("nothing below"));
        let pass = Layer { blend: BlendMode::Multiply, ..Layer::new(LayerId(1), Content::Group { isolated: false }) };
        assert!(refused(vec![pass]).contains("pass-through"));
    }

    #[test]
    fn values_out_of_range_are_refused() {
        for opacity in [-0.1, 1.1, f32::NAN] {
            assert!(refused(vec![Layer { opacity, ..pixels(1) }]).contains("opacity"));
        }
        assert!(refused(vec![Layer::new(LayerId(1), Content::Pixels { offset: [0, i32::MIN] })]).contains("offset"));
        for op in [
            Op::BoxBlur { radius: 0 },
            Op::BoxBlur { radius: MAX_BLUR_RADIUS + 1 },
            Op::Levels { in_black: 0.5, in_white: 0.5, gamma: 1.0, out_black: 0.0, out_white: 1.0 },
            Op::Levels { in_black: 0.0, in_white: 1.0, gamma: f32::NAN, out_black: 0.0, out_white: 1.0 },
        ] {
            assert!(refused(vec![Layer::new(LayerId(1), Content::Adjustment(op))]).contains("out of range"));
        }
    }

    #[test]
    fn nesting_has_a_limit() {
        let nested =
            |n: usize| Graph { layers: (0..n as u64).map(|i| Layer { parent: i.checked_sub(1).map(LayerId), ..group(i) }).collect() };
        nested(MAX_NESTING + 1).validate().unwrap();
        assert!(nested(MAX_NESTING + 2).validate().is_err());
    }

    #[test]
    fn capabilities_are_distinct() {
        let names: HashSet<_> = BlendMode::ALL.iter().map(|m| m.capability()).collect();
        assert_eq!(names.len(), BlendMode::ALL.len());
    }
}
