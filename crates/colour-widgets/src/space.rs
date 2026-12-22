// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! RGB colour spaces and the conversion from the space being edited to the display.

/// How a space's stored numbers relate to light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transfer {
    /// The numbers are light: working spaces for compositing, float files.
    Linear,
    Srgb,
    /// A plain power curve, for example 2.2 (Adobe RGB is 563/256).
    Gamma(f32),
}

impl Transfer {
    /// Stored value to light. Negative values mirror, so out-of-range colours survive.
    pub fn decode(self, v: f32) -> f32 {
        let a = v.abs();
        let light = match self {
            Transfer::Linear => a,
            Transfer::Srgb if a <= 0.04045 => a / 12.92,
            Transfer::Srgb => ((a + 0.055) / 1.055).powf(2.4),
            Transfer::Gamma(g) => a.powf(g),
        };
        light.copysign(v)
    }

    /// Light to stored value.
    pub fn encode(self, v: f32) -> f32 {
        let a = v.abs();
        let stored = match self {
            Transfer::Linear => a,
            Transfer::Srgb if a <= 0.0031308 => a * 12.92,
            Transfer::Srgb => 1.055 * a.powf(1.0 / 2.4) - 0.055,
            Transfer::Gamma(g) => a.powf(1.0 / g),
        };
        stored.copysign(v)
    }
}

type Matrix = [[f64; 3]; 3];

/// An RGB space: its primaries, white point and transfer curve.
#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    name: String,
    transfer: Transfer,
    /// Linear RGB to XYZ, adapted to D65.
    to_xyz: Matrix,
}

const D65: [f64; 2] = [0.3127, 0.3290];

impl Space {
    /// A space from the xy chromaticities of its red, green and blue primaries and its white.
    /// `None` when they describe no space (primaries on one line, a y of zero).
    pub fn from_primaries(name: impl Into<String>, rgb: [[f64; 2]; 3], white: [f64; 2], transfer: Transfer) -> Option<Space> {
        if matches!(transfer, Transfer::Gamma(g) if !(g.is_finite() && g > 0.0)) {
            return None;
        }
        let xyz = |[x, y]: [f64; 2]| [x / y, 1.0, (1.0 - x - y) / y];
        let [r, g, b] = rgb.map(xyz);
        let columns = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
        let scale = apply(&invert(&columns)?, xyz(white));
        let native = columns.map(|row| [row[0] * scale[0], row[1] * scale[1], row[2] * scale[2]]);
        let to_xyz = multiply(&adapt(xyz(white), xyz(D65))?, &native);
        // The inverse is needed to show other spaces' colours in this one.
        invert(&to_xyz)?;
        Some(Space { name: name.into(), transfer, to_xyz })
    }

    fn known(name: &str, rgb: [[f64; 2]; 3], transfer: Transfer) -> Space {
        Space::from_primaries(name, rgb, D65, transfer).expect("built-in primaries describe a space")
    }

    pub fn srgb() -> Space {
        Space::known("sRGB", [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]], Transfer::Srgb)
    }

    pub fn display_p3() -> Space {
        Space::known("Display P3", [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06]], Transfer::Srgb)
    }

    pub fn adobe_rgb() -> Space {
        Space::known("Adobe RGB", [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06]], Transfer::Gamma(563.0 / 256.0))
    }

    /// The same primaries with stored values that are light.
    pub fn linear(self) -> Space {
        Space { name: format!("{}, linear", self.name), transfer: Transfer::Linear, ..self }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn transfer(&self) -> Transfer {
        self.transfer
    }

    /// The curve the picker's axes follow. A linear space uses sRGB's: with light on the axes
    /// themselves, nearly all visible dark tones would sit in the bottom few pixels.
    pub(crate) fn axes(&self) -> Transfer {
        if self.transfer == Transfer::Linear { Transfer::Srgb } else { self.transfer }
    }
}

/// A colour as a display shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// Encoded for the display, clipped to 0 to 1.
    pub rgb: [f32; 3],
    /// False when clipping changed the colour: the display cannot show it.
    pub in_gamut: bool,
}

/// From one space's stored values to another's. Relative colorimetric, clipped per channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Convert {
    from: Transfer,
    to: Transfer,
    /// Linear to linear.
    pub(crate) matrix: [[f32; 3]; 3],
}

/// Light this far outside 0 to 1 still counts as in gamut. It absorbs rounding, and is under
/// half an 8-bit step everywhere.
const GAMUT_SLACK: f32 = 1e-4;

impl Convert {
    pub fn new(from: &Space, to: &Space) -> Convert {
        let back = invert(&to.to_xyz).expect("checked when the space was made");
        let matrix = if from.to_xyz == to.to_xyz {
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        } else {
            multiply(&back, &from.to_xyz).map(|row| row.map(|v| v as f32))
        };
        Convert { from: from.transfer, to: to.transfer, matrix }
    }

    pub fn show(&self, rgb: [f32; 3]) -> Shown {
        let light = rgb.map(|v| self.from.decode(v));
        let there = self.matrix.map(|row| row[0] * light[0] + row[1] * light[1] + row[2] * light[2]);
        Shown {
            rgb: there.map(|v| self.to.encode(v.clamp(0.0, 1.0))),
            in_gamut: there.iter().all(|v| (-GAMUT_SLACK..=1.0 + GAMUT_SLACK).contains(v)),
        }
    }
}

fn apply(m: &Matrix, v: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    a.map(|r| std::array::from_fn(|c| r[0] * b[0][c] + r[1] * b[1][c] + r[2] * b[2][c]))
}

fn invert(m: &Matrix) -> Option<Matrix> {
    let minor = |r: usize, c: usize| {
        let (r1, r2, c1, c2) = ((r + 1) % 3, (r + 2) % 3, (c + 1) % 3, (c + 2) % 3);
        m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
    };
    let det = m[0][0] * minor(0, 0) + m[0][1] * minor(0, 1) + m[0][2] * minor(0, 2);
    (det.is_finite() && det.abs() > 1e-12).then(|| std::array::from_fn(|r| std::array::from_fn(|c| minor(c, r) / det)))
}

/// Bradford chromatic adaptation between two whites in XYZ.
fn adapt(from: [f64; 3], to: [f64; 3]) -> Option<Matrix> {
    const CONES: Matrix = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let (a, b) = (apply(&CONES, from), apply(&CONES, to));
    let scaled: Matrix = std::array::from_fn(|r| CONES[r].map(|v| v * b[r] / a[r]));
    Some(multiply(&invert(&CONES)?, &scaled))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 3], b: [f32; 3], by: f32) {
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by), "{a:?} is not {b:?}");
    }

    /// Published matrix (IEC 61966-2-1), so the derivation from primaries is right.
    #[test]
    fn srgb_matrix_matches_the_standard() {
        let want = [[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]];
        for (row, w) in Space::srgb().to_xyz.iter().zip(want) {
            assert!(row.iter().zip(w).all(|(a, b)| (a - b).abs() < 1e-3), "{row:?} is not {w:?}");
        }
    }

    #[test]
    fn p3_red_is_outside_srgb_and_srgb_red_is_inside_p3() {
        let out = Convert::new(&Space::display_p3(), &Space::srgb()).show([1.0, 0.0, 0.0]);
        assert!(!out.in_gamut);
        near(out.rgb, [1.0, 0.0, 0.0], 1e-6);
        let inside = Convert::new(&Space::srgb(), &Space::display_p3()).show([1.0, 0.0, 0.0]);
        assert!(inside.in_gamut);
        // CSS Color 4: sRGB red is color(display-p3 0.9175 0.2003 0.1386).
        near(inside.rgb, [0.9175, 0.2003, 0.1386], 1e-3);
    }

    #[test]
    fn white_and_grey_stay_neutral_whatever_the_white_point() {
        // ProPhoto RGB: D50.
        let prophoto = Space::from_primaries(
            "ProPhoto",
            [[0.7347, 0.2653], [0.1596, 0.8404], [0.0366, 0.0001]],
            [0.3457, 0.3585],
            Transfer::Gamma(1.8),
        )
        .unwrap();
        for s in [Space::display_p3(), Space::adobe_rgb(), prophoto] {
            let c = Convert::new(&s, &Space::srgb());
            let white = c.show([1.0; 3]);
            assert!(white.in_gamut, "{}", s.name());
            near(white.rgb, [1.0; 3], 1e-4);
            let grey = c.show([s.transfer().encode(0.18); 3]).rgb;
            near(grey, [Transfer::Srgb.encode(0.18); 3], 1e-4);
        }
    }

    #[test]
    fn linear_values_are_encoded_for_the_display() {
        let c = Convert::new(&Space::srgb().linear(), &Space::srgb());
        near(c.show([0.5; 3]).rgb, [0.7354; 3], 1e-3);
    }

    #[test]
    fn nonsense_primaries_are_refused() {
        let line = [[0.1, 0.1], [0.2, 0.2], [0.3, 0.3]];
        assert_eq!(Space::from_primaries("line", line, D65, Transfer::Srgb), None);
        let good = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
        assert_eq!(Space::from_primaries("white", good, [0.3, 0.0], Transfer::Srgb), None);
        assert_eq!(Space::from_primaries("gamma", good, D65, Transfer::Gamma(0.0)), None);
    }
}
