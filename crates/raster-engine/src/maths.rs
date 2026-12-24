// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Small functions on numbers, plain enough for the compiler to run several at a time.
//!
//! `f32::powf` comes from the system's maths library: slow, and not the same on every system.

/// `if a < b`, because `f32::min` also sorts out NaN, which costs.
#[inline(always)]
pub fn min(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

#[inline(always)]
pub fn max(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// `x^y` for `x >= 0` and `y > 0`. Relative error under about `1e-6 * max(1, |log2 of the result|)`.
#[inline(always)]
pub fn pow(x: f32, y: f32) -> f32 {
    let r = exp2(y * log2(x));
    if x > 0.0 { r } else { 0.0 }
}

/// For normal positive numbers.
#[inline(always)]
fn log2(x: f32) -> f32 {
    const SQRT_HALF: u32 = 0x3F35_04F3;
    // x = m * 2^e with m between sqrt(0.5) and sqrt(2).
    let shifted = x.to_bits().wrapping_sub(SQRT_HALF);
    let e = (shifted as i32 >> 23) as f32;
    let m = f32::from_bits((shifted & 0x007F_FFFF) + SQRT_HALF);
    // ln m = 2 atanh(t), and |t| < 0.172, so five terms of its series are enough.
    let t = (m - 1.0) / (m + 1.0);
    let q = t * t;
    let atanh = t * (1.0 + q * (1.0 / 3.0 + q * (1.0 / 5.0 + q * (1.0 / 7.0 + q * (1.0 / 9.0)))));
    e + atanh * (2.0 * std::f32::consts::LOG2_E)
}

#[inline(always)]
fn exp2(x: f32) -> f32 {
    // Adding 1.5 * 2^23 rounds to a whole number and leaves it in the low bits.
    const ROUND: f32 = 12_582_912.0;
    let x = min(max(x, -126.0), 127.99);
    let shifted = x + ROUND;
    let n = shifted - ROUND;
    let f = (x - n) * std::f32::consts::LN_2;
    // e^f for |f| < 0.347: the series to f^6.
    let e = 1.0 + f * (1.0 + f * (0.5 + f * (1.0 / 6.0 + f * (1.0 / 24.0 + f * (1.0 / 120.0 + f * (1.0 / 720.0))))));
    // n is -126..=128. Half of it at a time, so that 2^128 is never written out.
    let n = shifted.to_bits() as i32 - ROUND.to_bits() as i32;
    let scale = |n: i32| f32::from_bits(((n + 127) << 23) as u32);
    let half = n >> 1;
    e * scale(half) * scale(n - half)
}

/// The nearest whole number to `v` in 0..=65535, the even one of two.
#[inline(always)]
pub fn whole(v: f32) -> u32 {
    // In 2^23..2^24 floats are whole numbers, and their low bits count them.
    const SHIFT: f32 = 8_388_608.0;
    (v + SHIFT).to_bits() & 0xFFFF
}

/// What 1 is in 16 bits.
pub const FULL: f32 = 65535.0;
/// How far a smaller copy's values lean down before they are rounded, in steps. The average of two
/// pixels is often exactly between two steps, where a rounding error, or how a GPU rounds, would choose.
pub const LEAN: f32 = 1.0 / 32.0;

#[inline(always)]
pub fn to_whole(v: f32) -> u16 {
    whole(min(max(v, 0.0), 1.0) * FULL) as u16
}

/// As a smaller copy keeps it.
#[inline(always)]
pub fn to_kept(v: f32) -> u16 {
    whole(crate::formulas::kept_steps(v)) as u16
}

#[inline(always)]
pub fn from_whole(v: u16) -> f32 {
    f32::from(v) * (1.0 / FULL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pow_is_close_to_the_exact_one() {
        for i in 1..2000 {
            let x = i as f32 / 700.0;
            for y in [0.01, 0.4545, 0.9, 1.0, 2.2, 7.0, 100.0] {
                let want = f64::from(x).powf(f64::from(y));
                if want < 1e-30 || want > 1e30 {
                    continue;
                }
                let got = f64::from(pow(x, y));
                let room = 1e-6 * want.log2().abs().max(1.0);
                assert!((got / want - 1.0).abs() < room, "{x}^{y} is {want}, got {got}");
            }
        }
        assert_eq!([pow(0.0, 0.3), pow(1.0, 5.0)], [0.0, 1.0]);
    }

    #[test]
    fn whole_rounds() {
        assert_eq!([0.0, 0.49, 0.51, 254.6, 65535.0].map(whole), [0, 0, 1, 255, 65535]);
        assert!((0..=65535).all(|v| whole(v as f32 / 65535.0 * 65535.0) == v));
    }

    #[test]
    fn a_rounding_error_does_not_choose_what_a_copy_keeps() {
        for v in 0..65535_u16 {
            let (low, high) = (from_whole(v), from_whole(v + 1));
            assert_eq!([to_kept(low), to_kept(high)], [v, v + 1]);
            let half = (low + high) * 0.5;
            for off in -3..=3 {
                let half = f32::from_bits(half.to_bits().wrapping_add_signed(off));
                assert_eq!(to_kept(half), v, "{off} from the middle");
            }
        }
    }
}
