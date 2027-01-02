// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Conversions against the colour maths written out here, so an engine bug cannot hide.

use colour_convert::{Convert, Sample, Space, ToSrgb, profile_of};
use moxcms::ColorProfile;

const D65: [f64; 2] = [0.3127, 0.3290];
const SRGB: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
const ADOBE: [[f64; 2]; 3] = [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06]];
const P3: [[f64; 2]; 3] = [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06]];
const BT2020: [[f64; 2]; 3] = [[0.708, 0.292], [0.17, 0.797], [0.131, 0.046]];

type M = [[f64; 3]; 3];

fn mul(m: &M, v: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

fn inverse(m: &M) -> M {
    let at = |r: usize, c: usize| m[r % 3][c % 3];
    let cofactor = |r: usize, c: usize| at(r + 1, c + 1) * at(r + 2, c + 2) - at(r + 1, c + 2) * at(r + 2, c + 1);
    let det: f64 = (0..3).map(|c| m[0][c] * cofactor(0, c)).sum();
    std::array::from_fn(|r| std::array::from_fn(|c| cofactor(c, r) / det))
}

/// RGB to XYZ for primaries with a D65 white.
fn to_xyz(p: [[f64; 2]; 3]) -> M {
    let xyz = |[x, y]: [f64; 2]| [x / y, 1.0, (1.0 - x - y) / y];
    let cols = p.map(xyz);
    let m: M = std::array::from_fn(|r| std::array::from_fn(|c| cols[c][r]));
    let s = mul(&inverse(&m), xyz(D65));
    std::array::from_fn(|r| std::array::from_fn(|c| m[r][c] * s[c]))
}

fn srgb_curve(v: f64) -> f64 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn srgb_decode(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// SMPTE ST 2084, scaled so that 203 nits is 1.
fn pq_decode(v: f64) -> f64 {
    let p = v.powf(1.0 / 78.84375);
    ((p - 0.8359375).max(0.0) / (18.8515625 - 18.6875 * p)).powf(1.0 / 0.1593017578125) * 10_000.0 / 203.0
}

fn expected(primaries: [[f64; 2]; 3], decode: impl Fn(f64) -> f64, rgb: [f64; 3]) -> [u8; 3] {
    let linear = mul(&inverse(&to_xyz(SRGB)), mul(&to_xyz(primaries), rgb.map(decode)));
    linear.map(|v| (srgb_curve(v.clamp(0.0, 1.0)) * 255.0).round() as u8)
}

/// Runs a grid of colours through `space` at every sample size: at most `off` levels from
/// `expected`.
fn check(off: u8, space: Space<'_>, primaries: [[f64; 2]; 3], decode: impl Fn(f64) -> f64) {
    let steps = || (0..=255u8).step_by(15);
    let grid: Vec<[u8; 4]> = steps().flat_map(|r| steps().flat_map(move |g| steps().map(move |b| [r, g, b, r ^ g]))).collect();
    for sample in [Sample::U8, Sample::U16, Sample::F32] {
        let to = ToSrgb::new(space, sample).unwrap();
        let bytes: Vec<u8> = grid
            .iter()
            .flatten()
            .flat_map(|v| match sample {
                Sample::U8 => vec![*v],
                Sample::U16 => (u16::from(*v) * 257).to_ne_bytes().to_vec(),
                Sample::F32 => (f32::from(*v) / 255.0).to_ne_bytes().to_vec(),
            })
            .collect();
        let mut out = vec![0; grid.len() * 4];
        to.convert(&bytes, &mut out);
        for (px, got) in grid.iter().zip(out.as_chunks::<4>().0) {
            let want = expected(primaries, &decode, [px[0], px[1], px[2]].map(|v| f64::from(v) / 255.0));
            assert!(want.iter().zip(got).all(|(a, b)| a.abs_diff(*b) <= off), "{sample:?} {px:?}: {got:?}, not {want:?}");
            assert_eq!(got[3], px[3], "{sample:?} alpha");
        }
    }
}

fn chrm(p: [[f64; 2]; 3]) -> Option<[u32; 8]> {
    let v: Vec<u32> = [D65, p[0], p[1], p[2]].iter().flatten().map(|v| (v * 100_000.0).round() as u32).collect();
    Some(v.try_into().unwrap())
}

#[test]
fn icc_profiles_convert() {
    let adobe = ColorProfile::new_adobe_rgb().encode().unwrap();
    check(1, Space::Icc(&adobe), ADOBE, |v| v.powf(563.0 / 256.0));
    let p3 = ColorProfile::new_display_p3().encode().unwrap();
    check(1, Space::Icc(&p3), P3, srgb_decode);
}

#[test]
fn png_colour_chunks_convert() {
    check(1, Space::Gamma { gama: 45455, chrm: chrm(ADOBE) }, ADOBE, |v| v.powf(2.2));
    check(1, Space::Gamma { gama: 100_000, chrm: None }, SRGB, |v| v);
    check(1, Space::Cicp([12, 13, 0, 1]), P3, srgb_decode);
    check(1, Space::LinearSrgb, SRGB, |v| v);
}

#[test]
fn a_profile_made_from_png_chunks_means_the_same() {
    let gamma = profile_of(Space::Gamma { gama: 80_000, chrm: chrm(ADOBE) }).unwrap();
    check(1, Space::Icc(&gamma), ADOBE, |v| v.powf(1.25));
    let p3 = profile_of(Space::Cicp([12, 13, 0, 1])).unwrap();
    check(1, Space::Icc(&p3), P3, srgb_decode);
    for none in [Space::Cicp([9, 16, 0, 1]), Space::Cicp([12, 13, 0, 0]), Space::Gamma { gama: 1, chrm: None }, Space::Srgb] {
        assert_eq!(profile_of(none), None, "{none:?}");
    }
}

#[test]
fn hdr_shows_white_as_white_and_clips_above_it() {
    let pq = Space::Cicp([9, 16, 0, 1]);
    assert!(pq.is_hdr() && Space::Cicp([9, 18, 0, 1]).is_hdr() && !Space::Cicp([9, 13, 0, 1]).is_hdr());
    // PQ is steep: a little rounding in the dark shows.
    check(3, pq, BT2020, pq_decode);
    // ITU-R BT.2408: SDR white is 58% in PQ and 75% in HLG.
    for (code, white) in [(16, 0.5807f32), (18, 0.75)] {
        let to = ToSrgb::new(Space::Cicp([9, code, 0, 1]), Sample::F32).unwrap();
        let grey = |v: f32| {
            let mut out = [0; 4];
            to.convert(&[v, v, v, 1.0].map(f32::to_ne_bytes).concat(), &mut out);
            out[1]
        };
        assert!(grey(white) >= 253, "{code}: {}", grey(white));
        assert!((150..245).contains(&grey(white - 0.1)), "{code}: {}", grey(white - 0.1));
        assert_eq!(grey(1.0), 255);
    }
}

#[test]
fn srgb_stays_exact() {
    let icc = ColorProfile::new_srgb().encode().unwrap();
    let px: Vec<u8> = (0..=255).collect();
    for space in [Space::Srgb, Space::Icc(&icc), Space::Cicp([1, 13, 0, 1])] {
        let to = ToSrgb::new(space, Sample::U8).unwrap();
        assert!(to.is_srgb(), "{space:?}");
        let mut out = vec![0; 256];
        to.convert(&px, &mut out);
        assert_eq!(out, px);
    }
    assert!(!ToSrgb::new(Space::Gamma { gama: 45455, chrm: None }, Sample::U8).unwrap().is_srgb());
}

#[test]
fn grey_profiles_convert_grey_pixels() {
    let icc = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
    let mut out = [0; 8];
    ToSrgb::new(Space::Icc(&icc), Sample::U8).unwrap().convert(&[128, 128, 128, 9, 255, 255, 255, 255], &mut out);
    assert_eq!(out, [188, 188, 188, 9, 255, 255, 255, 255]);
}

/// An RGB profile with one tag: gamma 2.2 curves and a 2 x 2 x 2 table (`mft2`) from P3 to XYZ,
/// the kind scanners and printers have instead of a matrix.
fn table_profile() -> Vec<u8> {
    let p3 = ColorProfile::new_display_p3();
    let columns = [p3.red_colorant, p3.green_colorant, p3.blue_colorant];
    let mut lut = b"mft2\0\0\0\0\x03\x03\x02\0".to_vec();
    for i in 0..9 {
        lut.extend(if i % 4 == 0 { 0x10000u32 } else { 0 }.to_be_bytes());
    }
    // Entries in the input and output curves, then the input curves.
    lut.extend([256u16, 2].map(u16::to_be_bytes).concat());
    let curve: Vec<u8> = (0..256).flat_map(|i| (((f64::from(i) / 255.0).powf(2.2) * 65535.0).round() as u16).to_be_bytes()).collect();
    lut.extend(curve.repeat(3));
    for i in 0..8 {
        let on = [i & 4, i & 2, i & 1].map(|b| f64::from(u8::from(b != 0)));
        let sum = |f: fn(&moxcms::Xyzd) -> f64| columns.iter().zip(on).map(|(c, on)| f(c) * on).sum::<f64>();
        for v in [sum(|c| c.x), sum(|c| c.y), sum(|c| c.z)] {
            lut.extend(((v * 32768.0).round() as u16).to_be_bytes());
        }
    }
    lut.extend([0u16, 65535, 0, 65535, 0, 65535].map(u16::to_be_bytes).concat());
    let mut icc = vec![0; 128];
    icc[8] = 2;
    icc[12..24].copy_from_slice(b"scnrRGB XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    for (at, v) in [(68, 0xF6D6u32), (72, 0x10000), (76, 0xD32D)] {
        icc[at..at + 4].copy_from_slice(&v.to_be_bytes());
    }
    icc.extend(1u32.to_be_bytes());
    icc.extend(b"A2B0");
    icc.extend([144, lut.len() as u32].map(u32::to_be_bytes).concat());
    icc.extend(lut);
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    icc
}

#[test]
fn table_profiles_convert() {
    // Engines resample a profile's table to a coarser one. Little CMS 2.19 is up to 10 off here.
    check(12, Space::Icc(&table_profile()), P3, |v| v.powf(2.2));
}

#[test]
fn bad_colour_data_is_refused_not_a_panic() {
    let refused = |s| ToSrgb::new(s, Sample::U8).unwrap_err().to_string();
    assert!(!refused(Space::Icc(b"")).is_empty());
    assert!(!refused(Space::Icc(&[7; 5000])).is_empty());
    let mut cmyk = ColorProfile::new_srgb().encode().unwrap();
    cmyk[16..20].copy_from_slice(b"CMYK");
    assert!(refused(Space::Icc(&cmyk)).contains("Cmyk"));
    for code in [[2, 13, 0, 1], [1, 2, 0, 1], [0, 13, 0, 1], [10, 13, 0, 1], [1, 13, 1, 1], [1, 13, 0, 0], [99, 99, 0, 1]] {
        assert!(!refused(Space::Cicp(code)).is_empty(), "{code:?}");
    }
    for (gama, c) in [(0, None), (u32::MAX, None), (45455, Some([0; 8])), (45455, Some([33000; 8])), (45455, Some([u32::MAX; 8]))] {
        assert!(!refused(Space::Gamma { gama, chrm: c }).is_empty(), "{gama} {c:?}");
    }
}

/// Cuts and damaged bytes of a good profile: an answer each time, never a panic.
fn damage(good: &[u8]) {
    let try_it = |p: &[u8]| {
        if let Ok(to) = ToSrgb::new(Space::Icc(p), Sample::U8) {
            to.convert(&[1, 2, 3, 4], &mut [0; 4]);
        }
    };
    (0..good.len()).step_by(5).for_each(|n| try_it(&good[..n]));
    // All of the headers, then a sample of the numbers in curves and tables.
    for i in (0..good.len().min(256)).chain((256..good.len()).step_by(17)) {
        let mut p = good.to_vec();
        p[i] = [0, 0x7F, 0xFF][i % 3];
        try_it(&p);
    }
}

#[test]
fn damaged_matrix_profiles_never_panic() {
    damage(&ColorProfile::new_adobe_rgb().encode().unwrap());
}

#[test]
fn damaged_table_profiles_never_panic() {
    damage(&table_profile());
}

#[test]
fn odd_floats_are_clipped() {
    let icc = ColorProfile::new_adobe_rgb().encode().unwrap();
    for space in [Space::LinearSrgb, Space::Srgb, Space::Icc(&icc)] {
        let mut out = [0; 4];
        let px = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 7.0].map(f32::to_ne_bytes).concat();
        ToSrgb::new(space, Sample::F32).unwrap().convert(&px, &mut out);
        assert_eq!((out[1], out[3]), (255, 255), "{space:?}");
    }
}

/// `rgb` in one space as numbers of another, at every pair of sample sizes, against `want`.
fn check_between(from: Space<'_>, to: Space<'_>, off: f64, want: impl Fn([f64; 3]) -> [f64; 3]) {
    let samples = [(Sample::U8, 1.0 / 255.0), (Sample::U16, 1.0 / 65535.0), (Sample::F32, 0.0)];
    let steps = || (0..=255u8).step_by(51);
    let grid: Vec<[u8; 4]> = steps().flat_map(|r| steps().flat_map(move |g| steps().map(move |b| [r, g, b, r ^ g]))).collect();
    for (a, _) in samples {
        for (b, step) in samples {
            let t = Convert::new(from, a, to, b).unwrap();
            assert!(t.changes_colours());
            let bytes: Vec<u8> = grid
                .iter()
                .flatten()
                .flat_map(|v| match a {
                    Sample::U8 => vec![*v],
                    Sample::U16 => (u16::from(*v) * 257).to_ne_bytes().to_vec(),
                    Sample::F32 => (f32::from(*v) / 255.0).to_ne_bytes().to_vec(),
                })
                .collect();
            let size = match b {
                Sample::U8 => 1,
                Sample::U16 => 2,
                Sample::F32 => 4,
            };
            let mut out = vec![0; grid.len() * 4 * size];
            t.convert(&bytes, &mut out);
            let got: Vec<f64> = out
                .chunks_exact(size)
                .map(|s| match *s {
                    [v] => f64::from(v) / 255.0,
                    [x, y] => f64::from(u16::from_ne_bytes([x, y])) / 65535.0,
                    [x, y, z, w] => f64::from(f32::from_ne_bytes([x, y, z, w])),
                    _ => unreachable!(),
                })
                .collect();
            for (px, got) in grid.iter().zip(got.as_chunks::<4>().0) {
                let v = px.map(|v| f64::from(v) / 255.0);
                let want = want([v[0], v[1], v[2]]);
                assert!(want.iter().zip(got).all(|(w, g)| (w - g).abs() <= off + step), "{a:?} to {b:?} {px:?}: {got:?}, not {want:?}");
                assert!((got[3] - v[3]).abs() <= step + 1e-6, "alpha {px:?}: {got:?}");
            }
        }
    }
}

#[test]
fn colours_go_from_any_space_to_any_other() {
    let into = |from, to, rgb| mul(&inverse(&to_xyz(to)), mul(&to_xyz(from), rgb)).map(|v: f64| v.clamp(0.0, 1.0));
    let p3 = Space::Cicp([12, 13, 0, 1]);
    check_between(Space::Srgb, Space::LinearSrgb, 0.002, |v| v.map(srgb_decode));
    check_between(Space::LinearSrgb, Space::Srgb, 0.004, |v| v.map(srgb_curve));
    check_between(Space::Srgb, p3, 0.004, |v| into(SRGB, P3, v.map(srgb_decode)).map(srgb_curve));
    check_between(p3, Space::Srgb, 0.004, |v| into(P3, SRGB, v.map(srgb_decode)).map(srgb_curve));
    let icc = profile_of(p3).unwrap();
    check_between(Space::Icc(&icc), Space::LinearSrgb, 0.004, |v| into(P3, SRGB, v.map(srgb_decode)));
}

#[test]
fn spaces_that_are_the_same_change_only_the_sample_size() {
    let srgb = ColorProfile::new_srgb().encode().unwrap();
    let t = Convert::new(Space::Icc(&srgb), Sample::U8, Space::Srgb, Sample::U8).unwrap();
    assert!(t.changes_nothing() && !t.changes_colours());
    let t = Convert::new(Space::Srgb, Sample::U8, Space::Srgb, Sample::U16).unwrap();
    assert!(!t.changes_nothing() && !t.changes_colours());
    let mut out = [0; 8];
    t.convert(&[0, 128, 255, 7], &mut out);
    assert_eq!(out.as_chunks().0.iter().map(|v| u16::from_ne_bytes(*v)).collect::<Vec<_>>(), [0, 128 * 257, 65535, 7 * 257]);
    assert!(Convert::new(Space::Icc(&[1; 200]), Sample::U8, Space::Srgb, Sample::U8).is_err());
}

#[test]
fn white_stays_white_in_an_hdr_space() {
    let pq = Space::Cicp([9, 16, 0, 1]);
    let there = Convert::new(Space::Srgb, Sample::F32, pq, Sample::F32).unwrap();
    let white: Vec<u8> = [1.0f32; 4].iter().flat_map(|v| v.to_ne_bytes()).collect();
    let mut signal = [0; 16];
    there.convert(&white, &mut signal);
    let v = f64::from(f32::from_ne_bytes(signal[..4].try_into().unwrap()));
    assert!((pq_decode(v) - 1.0).abs() < 0.03, "{v}");
}
