// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a widget looks like, as data. `render` draws it; tests read it.

use crate::input::{Point, Rect};

/// sRGB-encoded, straight alpha, 0 to 1.
pub type Rgba = [f32; 4];

/// A gradient over colours of the widget's own space. The renderer converts every pixel to the
/// display's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    /// Saturation left to right, value bottom to top, at one hue (degrees).
    SatVal { hue: f32 },
    /// Hue 0 at the top to 360 at the bottom.
    Hue,
    /// A disc: hue counterclockwise from the right, saturation from the centre out.
    Wheel { value: f32 },
    /// Value bottom to top at one hue and saturation.
    Value { hue: f32, sat: f32 },
    /// Black on the left to white on the right.
    Grey,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Field {
        rect: Rect,
        radius: f32,
        field: Field,
    },
    Fill {
        rect: Rect,
        radius: f32,
        color: Rgba,
    },
    /// A line along the inside of the rectangle's edge.
    Border {
        rect: Rect,
        radius: f32,
        width: f32,
        color: Rgba,
    },
    /// Round ends.
    Line {
        from: Point,
        to: Point,
        width: f32,
        color: Rgba,
    },
    /// A histogram bar. Its sides are not smoothed, so bars that share an edge show no seam.
    Bar {
        rect: Rect,
        color: Rgba,
    },
}

/// The chrome of a curve or levels editor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphLook {
    pub fill: Rgba,
    pub border: Rgba,
    pub radius: f32,
    pub grid: Rgba,
    pub histogram: Rgba,
    /// The curve.
    pub line: Rgba,
    pub line_width: f32,
    pub handle: Rgba,
    /// The selected or dragged handle.
    pub handle_active: Rgba,
    /// Around each handle, to keep it visible over the graph.
    pub handle_edge: Rgba,
    pub handle_radius: f32,
}

/// A filled circle with a 1 px edge.
pub(crate) fn dot(out: &mut Vec<Shape>, at: Point, radius: f32, fill: Rgba, edge: Rgba) {
    let circle = |r: f32| Rect::new(at.x - r, at.y - r, r * 2.0, r * 2.0);
    out.push(Shape::Fill { rect: circle(radius + 1.0), radius: radius + 1.0, color: edge });
    out.push(Shape::Fill { rect: circle(radius), radius, color: fill });
}

/// The graph's surface, histogram and quarter lines.
pub(crate) fn graph(out: &mut Vec<Shape>, rect: Rect, histogram: Option<&crate::Histogram>, look: &GraphLook) {
    out.push(Shape::Fill { rect, radius: look.radius, color: look.fill });
    if let Some(h) = histogram {
        let bins = h.heights();
        let edge = |i: usize| rect.x + rect.width * i as f32 / bins.len() as f32;
        for (i, b) in bins.iter().enumerate().filter(|(_, b)| **b > 0.0) {
            let (left, height) = (edge(i), rect.height * b);
            let bar = Rect::new(left, rect.y + rect.height - height, edge(i + 1) - left, height);
            out.push(Shape::Bar { rect: bar, color: look.histogram });
        }
    }
    for q in [0.25, 0.5, 0.75] {
        let p = rect.at(q, q);
        out.push(Shape::Fill { rect: Rect::new(p.x - 0.5, rect.y, 1.0, rect.height), radius: 0.0, color: look.grid });
        out.push(Shape::Fill { rect: Rect::new(rect.x, p.y - 0.5, rect.width, 1.0), radius: 0.0, color: look.grid });
    }
}
