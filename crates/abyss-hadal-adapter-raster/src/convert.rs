// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The port's flat layer list as the engine's tree. The port has checked it by now.

use abyss_hadal_port_raster as port;
use raster_engine as engine;
use raster_engine::selection::{Area, Select};
use std::collections::HashMap;

type Children<'a> = HashMap<Option<port::LayerId>, Vec<&'a port::Layer>>;

pub fn layers(graph: &port::Graph) -> Vec<engine::Layer> {
    let mut children = Children::new();
    for layer in &graph.layers {
        children.entry(layer.parent).or_default().push(layer);
    }
    siblings(&children, None)
}

fn siblings(children: &Children<'_>, parent: Option<port::LayerId>) -> Vec<engine::Layer> {
    let mut out: Vec<engine::Layer> = vec![];
    for l in children.get(&parent).into_iter().flatten() {
        let layer = layer(children, l);
        match out.last_mut() {
            Some(base) if l.clip => base.clipped.push(layer),
            _ => out.push(layer),
        }
    }
    out
}

fn layer(children: &Children<'_>, l: &port::Layer) -> engine::Layer {
    let content = match &l.content {
        port::Content::Pixels { offset, transform: t, repeat } => {
            engine::Content::Pixels { offset: *offset, transform: t.map(transform), repeat: *repeat }
        }
        port::Content::Fill(c) => engine::Content::Fill(*c),
        port::Content::Adjustment(o) => engine::Content::Adjustment(op(o)),
        port::Content::Group { isolated } => engine::Content::Group { isolated: *isolated, layers: siblings(children, Some(l.id)) },
    };
    engine::Layer {
        id: l.id.0,
        content,
        blend: blend(l.blend),
        composite: composite(l.composite),
        blend_if: l.blend_if.iter().map(blend_range).collect(),
        opacity: l.opacity,
        visible: l.visible,
        mask: l.mask.iter().flat_map(|m| &m.steps).map(mask_step).collect(),
        mask_enabled: l.mask.as_ref().is_some_and(|m| m.enabled),
        clipped: vec![],
    }
}

fn transform(port::Transform { matrix, sampling: s }: port::Transform) -> engine::Transform {
    engine::Transform { matrix, sampling: sampling(s) }
}

fn op(o: &port::Op) -> engine::Op {
    match *o {
        port::Op::Invert => engine::Op::Invert,
        port::Op::Levels { in_black, in_white, gamma, out_black, out_white } => {
            engine::Op::Levels { in_black, in_white, gamma, out_black, out_white }
        }
        port::Op::BoxBlur { radius } => engine::Op::BoxBlur { radius },
        port::Op::SlopeOffsetPower { slope, offset, power } => engine::Op::SlopeOffsetPower { slope, offset, power },
        port::Op::ClampAlpha { low, high } => engine::Op::ClampAlpha { low, high },
    }
}

fn mask_step(step: &port::MaskStep) -> engine::MaskStep {
    match step {
        port::MaskStep::Filter(o) => engine::MaskStep::Filter(op(o)),
        port::MaskStep::Shape(port::Shape { source, invert, combine }) => {
            engine::MaskStep::Shape { source: mask_source(source), invert: *invert, combine: self::combine(*combine) }
        }
    }
}

fn combine(c: port::Combine) -> engine::Combine {
    match c {
        port::Combine::Intersect => engine::Combine::Intersect,
        port::Combine::Add => engine::Combine::Add,
        port::Combine::Subtract => engine::Combine::Subtract,
        port::Combine::Exclude => engine::Combine::Exclude,
    }
}

/// `None`: there is no selection any more.
pub fn select(step: &port::SelectStep) -> Option<Select> {
    let wide = |v: [f32; 2]| v.map(f64::from);
    Some(match step {
        port::SelectStep::Drop => return None,
        port::SelectStep::Nothing => Select::Nothing,
        port::SelectStep::All => Select::All,
        port::SelectStep::Area { area, combine } => {
            let area = match area {
                port::Area::Rectangle { at, size } => Area::Rectangle { at: wide(*at), size: wide(*size) },
                port::Area::Ellipse { at, size } => Area::Ellipse { at: wide(*at), size: wide(*size) },
                port::Area::Polygon(corners) => Area::Polygon(corners.clone()),
            };
            Select::Area(area, combine.map(self::combine))
        }
        port::SelectStep::Invert => Select::Invert,
        port::SelectStep::Feather(r) => Select::Feather(*r),
        port::SelectStep::Grow(r) => Select::Grow(*r),
        port::SelectStep::Shrink(r) => Select::Shrink(*r),
    })
}

fn mask_source(source: &port::MaskSource) -> engine::MaskSource {
    match *source {
        port::MaskSource::Painted(port::Painted { id, offset, transform: t, outside }) => {
            engine::MaskSource::Painted { id, offset, transform: t.map(transform), outside }
        }
        port::MaskSource::Brightness { of, band: b } => engine::MaskSource::Brightness { of: input(of), band: band(b) },
        port::MaskSource::Hue { of, center, width, softness } => engine::MaskSource::Hue { of: input(of), center, width, softness },
        port::MaskSource::Detail { of, radius, band: b } => engine::MaskSource::Detail { of: input(of), radius, band: band(b) },
    }
}

fn input(of: port::MaskInput) -> engine::Input {
    match of {
        port::MaskInput::Below => engine::Input::Below,
        port::MaskInput::Own => engine::Input::Own,
    }
}

fn band(port::Band { rise, fall }: port::Band) -> engine::Band {
    engine::Band { rise, fall }
}

fn blend_range(r: &port::BlendRange) -> engine::BlendRange {
    let channel = match r.channel {
        port::Channel::Brightness => engine::Channel::Brightness,
        port::Channel::Red => engine::Channel::Red,
        port::Channel::Green => engine::Channel::Green,
        port::Channel::Blue => engine::Channel::Blue,
    };
    engine::BlendRange { of: input(r.of), channel, band: band(r.band) }
}

/// Maps variants of the same name.
macro_rules! same_names {
    ($fn:ident, $type:ident: $($name:ident)*) => {
        fn $fn(v: port::$type) -> engine::$type {
            match v {
                $(port::$type::$name => engine::$type::$name,)*
            }
        }
    };
}

same_names!(blend, BlendMode: Normal Multiply Screen Overlay Darken Lighten ColorDodge ColorBurn HardLight SoftLight
    Difference Exclusion Hue Saturation Color Luminosity LinearDodge LinearBurn Subtract Divide Dissolve DarkerColor
    LighterColor VividLight LinearLight PinLight HardMix);
same_names!(sampling, Sampling: Nearest Linear Cubic);
same_names!(composite, Composite: Over Behind Copy In BelowIn Out BelowOut Atop BelowAtop Xor Lighter);

pub fn depth(depth: port::Depth) -> engine::Depth {
    match depth {
        port::Depth::U8 => engine::Depth::U8,
        port::Depth::U16 => engine::Depth::U16,
        port::Depth::F32 => engine::Depth::F32,
    }
}

pub fn plane(layer: port::LayerId, plane: port::Plane) -> engine::PlaneId {
    match plane {
        port::Plane::Pixels => engine::PlaneId::Pixels(layer.0),
        port::Plane::Mask(id) => engine::PlaneId::Mask(layer.0, id),
    }
}
