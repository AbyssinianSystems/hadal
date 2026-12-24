// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Compares transforms with what GEGL makes of the same picture. Only its output: nothing here comes
//! from its source.
//!
//! `testdata/gegl-transforms.bin` holds pixels as RGBA, `u16`, little endian, in linear light: a random
//! picture of 32 x 24 with straight alpha, then a premultiplied result per case. They were made on
//! 2026-12-23 with the command line tool of GEGL 0.4.48 (Ubuntu 24.04), from the picture as a 16-bit
//! sRGB PNG: `gegl in.png -o out.png -- <operation> crop x=.. y=.. width=.. height=..`.
//!
//! `cubic` is not here, because GEGL's differs on purpose (`docs/raster-engine.md`, "Batch 2").

use super::*;

const SIZE: [u32; 2] = [32, 24];

struct Case {
    gegl: &'static str,
    matrix: Matrix,
    sampling: Sampling,
    /// Where the result was cut out: x, y, width, height.
    cut: [usize; 4],
}

fn cases() -> [Case; 9] {
    use Sampling::{Linear, Nearest};
    let (sin, cos) = 30f64.to_radians().sin_cos();
    let last = [0.0, 0.0, 1.0];
    let scale = |x, y| [[x, 0.0, 0.0], [0.0, y, 0.0], last];
    let turn = [[cos, sin, 0.0], [-sin, cos, 0.0], last];
    let far = [[1.4, 0.1, 0.0], [0.05, 1.3, 0.0], [0.004, 0.003, 1.0]];
    let case = |gegl, matrix, sampling, cut| Case { gegl, matrix, sampling, cut };
    [
        case("translate x=2.5 y=-1.25 sampler=linear", [[1.0, 0.0, 2.5], [0.0, 1.0, -1.25], last], Linear, [4, 2, 16, 16]),
        case("scale-ratio x=1.7 y=1.3 sampler=nearest", scale(1.7, 1.3), Nearest, [5, 4, 16, 16]),
        case("scale-ratio x=1.7 y=1.3 sampler=linear", scale(1.7, 1.3), Linear, [0, 0, 16, 16]),
        case("scale-ratio x=0.5 y=0.5 sampler=linear", scale(0.5, 0.5), Linear, [0, 0, 16, 12]),
        case("rotate degrees=30 sampler=nearest", turn, Nearest, [14, 0, 16, 16]),
        case("rotate degrees=30 sampler=linear", turn, Linear, [14, 0, 16, 16]),
        case("shear x=0.3 y=0.1 sampler=nearest", [[1.0, 0.3, 0.0], [0.1, 1.0, 0.0], last], Nearest, [6, 3, 16, 16]),
        case("transform transform=matrix(1.4,0.05,0.004,0.1,1.3,0.003,0,0,1) sampler=linear", far, Linear, [4, 2, 16, 16]),
        case("tile", scale(1.0, 1.0), Nearest, [26, 18, 16, 16]),
    ]
}

#[test]
fn transforms_match_gegl() {
    let (data, _) = include_bytes!("testdata/gegl-transforms.bin").as_chunks::<2>();
    let mut data = data.iter().map(|&v| f32::from(u16::from_le_bytes(v)) / 65535.0);
    let edge = TILE as usize;
    let mut picture = vec![0f32; edge * edge * 4];
    for row in picture.chunks_mut(edge * 4).take(SIZE[1] as usize) {
        row[..SIZE[0] as usize * 4].iter_mut().for_each(|v| *v = data.next().expect("the picture"));
    }
    let bytes: Vec<u8> = picture.iter().flat_map(|v| v.to_ne_bytes()).collect();
    for Case { gegl, matrix, sampling, cut: [x, y, w, h] } in cases() {
        let mut doc = Document::new((64, 64), Depth::F32, 1 << 24);
        let layer = Layer {
            id: 1,
            content: Content::Pixels {
                offset: [0, 0],
                transform: Some(Transform { matrix, sampling }),
                repeat: (gegl == "tile").then_some(SIZE),
            },
            blend: BlendMode::Normal,
            composite: Composite::Over,
            blend_if: vec![],
            opacity: 1.0,
            visible: true,
            mask: vec![],
            mask_enabled: true,
            clipped: vec![],
        };
        doc.set_layers(vec![layer], &[]);
        doc.write_tile(PlaneId::Pixels(1), (0, 0), Some(&bytes));
        let mut out = vec![0; bytes.len()];
        doc.render_tile(0, (0, 0), &mut out).unwrap();
        let ours: Vec<f32> = out.as_chunks::<4>().0.iter().map(|&v| f32::from_ne_bytes(v)).collect();
        for i in 0..w * h {
            let at = ((y + i / w) * edge + x + i % w) * 4;
            let alpha = ours[at + 3];
            for c in 0..4 {
                let (ours, theirs) = (if c == 3 { alpha } else { ours[at + c] * alpha }, data.next().expect("a result"));
                assert!((ours - theirs).abs() < 1e-4, "{gegl}: pixel {i}, channel {c}: {ours}, GEGL has {theirs}");
            }
        }
    }
    assert_eq!(data.next(), None);
}
