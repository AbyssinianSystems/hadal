// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Plain Rust versions of the kernels: rows split over every core, no SIMD written by hand.

use crate::{HEIGHT, WIDTH};

pub type Pixel = [f32; 4];
const W: usize = WIDTH as usize;
const H: usize = HEIGHT as usize;

fn rows(out: &mut [Pixel], f: impl Fn(usize, &mut [Pixel]) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = H.div_ceil(threads);
    std::thread::scope(|s| {
        for (i, part) in out.chunks_mut(chunk * W).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (y, row) in part.chunks_mut(W).enumerate() {
                    f(i * chunk + y, row);
                }
            });
        }
    });
}

pub fn multiply(a: &[Pixel], b: &[Pixel], out: &mut [Pixel]) {
    rows(out, |y, row| {
        let (a, b) = (&a[y * W..][..W], &b[y * W..][..W]);
        for ((o, s), d) in row.iter_mut().zip(a).zip(b) {
            for c in 0..4 {
                o[c] = s[c] * (1.0 - d[3]) + d[c] * (1.0 - s[3]) + s[c] * d[c];
            }
        }
    });
}

pub fn blur_x(a: &[Pixel], weights: &[f32], out: &mut [Pixel]) {
    let r = weights.len() / 2;
    rows(out, |y, row| {
        let a = &a[y * W..][..W];
        for (x, o) in row.iter_mut().enumerate() {
            let mut sum = [0.0; 4];
            for (k, w) in weights.iter().enumerate() {
                let p = &a[(x + k).saturating_sub(r).min(W - 1)];
                for c in 0..4 {
                    sum[c] += p[c] * w;
                }
            }
            *o = sum;
        }
    });
}

pub fn blur_y(a: &[Pixel], weights: &[f32], out: &mut [Pixel]) {
    let r = weights.len() / 2;
    rows(out, |y, row| {
        row.fill([0.0; 4]);
        for (k, w) in weights.iter().enumerate() {
            let line = &a[(y + k).saturating_sub(r).min(H - 1) * W..][..W];
            for (o, p) in row.iter_mut().zip(line) {
                for c in 0..4 {
                    o[c] += p[c] * w;
                }
            }
        }
    });
}

/// Gaussian weights for `radius` pixels each way, sigma a third of it, summing to one.
pub fn gaussian(radius: usize) -> Vec<f32> {
    let sigma = radius as f64 / 3.0;
    let raw: Vec<f64> = (0..=2 * radius).map(|i| (-((i as f64 - radius as f64) / sigma).powi(2) / 2.0).exp()).collect();
    let sum: f64 = raw.iter().sum();
    raw.iter().map(|v| (v / sum) as f32).collect()
}

/// A premultiplied test layer: smooth ramps with fine detail, partly transparent.
pub fn layer(seed: u32) -> Vec<Pixel> {
    let mut out = vec![[0.0; 4]; W * H];
    rows(&mut out, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let h = (x as u32 ^ (y as u32).rotate_left(11) ^ seed.wrapping_mul(0x9E37_79B9)).wrapping_mul(0x85EB_CA6B);
            let noise = (h >> 24) as f32 / 255.0;
            let a = 0.25 + 0.75 * (((x as u32 + seed * 300) % 1024) as f32 / 1023.0);
            *o = [a * x as f32 / W as f32, a * y as f32 / H as f32, a * noise, a];
        }
    });
    out
}

pub fn max_diff(a: &[Pixel], b: &[Pixel]) -> f32 {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .fold(0.0, |m, (x, y)| if x.is_nan() || y.is_nan() { f32::INFINITY } else { m.max((x - y).abs()) })
}
