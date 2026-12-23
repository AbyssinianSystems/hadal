// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The layer tree as straight lists of steps.
//!
//! A scope is a picture that starts out transparent: the document, an isolated group, or a layer
//! with others clipped to it. Its steps change that picture one after another, so "what is below a
//! layer" is always "what the steps before it make", also inside pass-through groups.

use crate::formulas::unit;
use crate::model::{BlendMode, BlendRange, Composite, Content, Input, Layer, MaskSource, MaskStep, Op};
use crate::op::blur_reach;
use crate::region::Px;
use crate::{Depth, PlaneId};

#[derive(Default)]
pub struct Program {
    pub scopes: Vec<Scope>,
    /// The document's.
    pub root: Option<usize>,
}

#[derive(Default)]
pub struct Scope {
    pub steps: Vec<Step>,
}

pub enum Step {
    /// Puts a picture on what is below, or on what it is clipped to.
    Paint { source: Source, how: How, clip: bool },
    /// Changes what is below, or what it is clipped to.
    Adjust { op: Op, how: How, clip: bool },
    /// Starts a pass-through group: what is below is needed again at its end.
    Enter,
    /// Ends the group that started at step `enter`.
    Leave { enter: usize, how: How },
}

pub enum Source {
    Pixels,
    /// Premultiplied.
    Fill(Px),
    Scope(usize),
}

/// How a layer joins what is below it.
pub struct How {
    pub id: u64,
    pub blend: BlendMode,
    pub composite: Composite,
    pub opacity: f32,
    pub blend_if: Vec<BlendRange>,
    pub mask: Vec<MaskStep>,
}

impl How {
    fn of(layer: &Layer) -> How {
        How {
            id: layer.id,
            blend: layer.blend,
            composite: layer.composite,
            opacity: layer.opacity,
            blend_if: layer.blend_if.clone(),
            mask: if layer.mask_enabled { layer.mask.clone() } else { vec![] },
        }
    }

    /// Straight onto an empty picture.
    fn plain(id: u64) -> How {
        How { id, blend: BlendMode::Normal, composite: Composite::Over, opacity: 1.0, blend_if: vec![], mask: vec![] }
    }

    /// How far its mask reads at `level`, all steps together.
    pub fn mask_reach(&self, level: u8) -> u32 {
        let reach = |s: &MaskStep| match s {
            MaskStep::Shape { source: MaskSource::Detail { radius, .. }, .. } => blur_reach(*radius, level),
            MaskStep::Shape { .. } => 0,
            MaskStep::Filter(op) => op.reach_at(level),
        };
        self.mask.iter().map(reach).sum()
    }

    /// How far its mask reads `input`: 0 if it does not look at it.
    pub fn looks(&self, input: Input, level: u8) -> u32 {
        let looks = self.mask.iter().any(|s| matches!(s, MaskStep::Shape { source, .. } if source.input() == Some(input)));
        if looks { self.mask_reach(level) } else { 0 }
    }
}

impl Step {
    /// How many pixels around its own it needs of what is below it.
    pub fn reach(&self, level: u8) -> u32 {
        match self {
            Step::Paint { how, .. } | Step::Leave { how, .. } => how.looks(Input::Below, level),
            Step::Adjust { op, how, .. } => op.reach_at(level) + how.looks(Input::Below, level).max(how.looks(Input::Own, level)),
            Step::Enter => 0,
        }
    }
}

impl Program {
    pub fn new(layers: &[Layer], depth: Depth) -> Program {
        let mut program = Program::default();
        let mut root = Scope::default();
        program.siblings(layers, depth, &mut root);
        program.root = Some(program.add(root));
        program
    }

    fn add(&mut self, scope: Scope) -> usize {
        self.scopes.push(scope);
        self.scopes.len() - 1
    }

    fn siblings(&mut self, layers: &[Layer], depth: Depth, scope: &mut Scope) {
        // At opacity 0 a layer changes nothing, whatever it is.
        for layer in layers.iter().filter(|l| l.visible && l.opacity > 0.0) {
            match &layer.content {
                Content::Adjustment(op) => scope.steps.push(Step::Adjust { op: *op, how: How::of(layer), clip: false }),
                Content::Group { isolated: false, layers } => {
                    let enter = scope.steps.len();
                    scope.steps.push(Step::Enter);
                    self.siblings(layers, depth, scope);
                    scope.steps.push(Step::Leave { enter, how: How::of(layer) });
                }
                _ => {
                    let mut source = self.source(layer, depth);
                    if layer.clipped.iter().any(|l| l.visible && l.opacity > 0.0) {
                        let mut own = Scope { steps: vec![Step::Paint { source, how: How::plain(layer.id), clip: false }] };
                        for l in layer.clipped.iter().filter(|l| l.visible && l.opacity > 0.0) {
                            own.steps.push(match &l.content {
                                Content::Adjustment(op) => Step::Adjust { op: *op, how: How::of(l), clip: true },
                                _ => Step::Paint { source: self.source(l, depth), how: How::of(l), clip: true },
                            });
                        }
                        source = Source::Scope(self.add(own));
                    }
                    scope.steps.push(Step::Paint { source, how: How::of(layer), clip: false });
                }
            }
        }
    }

    fn source(&mut self, layer: &Layer, depth: Depth) -> Source {
        match &layer.content {
            Content::Fill([r, g, b, a]) => {
                let c = [*r, *g, *b].map(|v| if depth == Depth::F32 { v } else { unit(v) });
                Source::Fill([c[0] * a, c[1] * a, c[2] * a, *a])
            }
            Content::Group { layers, .. } => {
                let mut scope = Scope::default();
                self.siblings(layers, depth, &mut scope);
                Source::Scope(self.add(scope))
            }
            _ => Source::Pixels,
        }
    }

    /// Whether the picture before `step` of `scope` has anything of `plane` in it.
    pub fn depends(&self, scope: usize, step: usize, plane: PlaneId) -> bool {
        let (PlaneId::Pixels(layer) | PlaneId::Mask(layer, _)) = plane;
        self.scopes[scope].steps[..step].iter().any(|s| match s {
            Step::Enter => false,
            Step::Leave { how, .. } | Step::Adjust { how, .. } => how.id == layer,
            Step::Paint { source: Source::Scope(inner), how, .. } => {
                how.id == layer || self.depends(*inner, self.scopes[*inner].steps.len(), plane)
            }
            Step::Paint { how, .. } => how.id == layer,
        })
    }

    /// Whether any step reads past its own pixels.
    pub fn spreads(&self, level: u8) -> bool {
        let own = |s: &Step| matches!(s, Step::Paint { how, .. } if how.mask_reach(level) > 0);
        self.scopes.iter().flat_map(|s| &s.steps).any(|s| s.reach(level) > 0 || own(s))
    }
}
