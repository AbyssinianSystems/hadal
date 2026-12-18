// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A fixed pan and zoom path and frame statistics, so runs compare across machines and builds.

/// Frames in the benchmark path (15 s at 60 fps).
pub const FRAMES: u32 = 15 * 60;

/// View centre and zoom for `frame`, indexed by frame so the same views replay at any frame
/// rate. `fit_zoom` is the zoom that fits the image in the viewport.
pub fn path(frame: u32, image: [f64; 2], fit_zoom: f64) -> ([f64; 2], f64) {
    let t = frame as f64 / 60.0;
    let lerp = |a: f64, b: f64, u: f64| a + (b - a) * u.clamp(0.0, 1.0);
    let zlerp = |a: f64, b: f64, u: f64| (a.ln() + (b.ln() - a.ln()) * u.clamp(0.0, 1.0)).exp();
    let c = [image[0] / 2.0, image[1] / 2.0];
    let p1 = [image[0] * 0.15, image[1] * 0.2];
    let p2 = [image[0] * 0.8, image[1] * 0.75];
    match t {
        t if t < 3.0 => (c, zlerp(fit_zoom, 1.0, t / 3.0)),
        t if t < 8.0 => ([lerp(c[0], p1[0], (t - 3.0) / 5.0), lerp(c[1], p1[1], (t - 3.0) / 5.0)], 1.0),
        t if t < 10.0 => (p1, zlerp(1.0, 4.0, (t - 8.0) / 2.0)),
        t if t < 13.0 => ([lerp(p1[0], p2[0], (t - 10.0) / 3.0), lerp(p1[1], p2[1], (t - 10.0) / 3.0)], 4.0),
        t => ([lerp(p2[0], c[0], (t - 13.0) / 2.0), lerp(p2[1], c[1], (t - 13.0) / 2.0)], zlerp(4.0, fit_zoom, (t - 13.0) / 2.0)),
    }
}

/// Statistics over samples in milliseconds.
#[derive(Debug)]
pub struct Stats {
    pub count: usize,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    /// Samples over 1.5x the median: dropped or doubled frames, with or without vsync.
    pub over_1_5x_median: usize,
}

pub fn stats(mut ms: Vec<f64>) -> Option<Stats> {
    if ms.is_empty() {
        return None;
    }
    ms.sort_by(|a, b| a.total_cmp(b));
    let q = |p: f64| ms[((ms.len() as f64 - 1.0) * p).round() as usize];
    let p50 = q(0.5);
    Some(Stats {
        count: ms.len(),
        p50,
        p95: q(0.95),
        p99: q(0.99),
        max: *ms.last().unwrap(),
        over_1_5x_median: ms.iter().filter(|&&m| m > p50 * 1.5).count(),
    })
}

impl std::fmt::Display for Stats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "n {} p50 {:.2} p95 {:.2} p99 {:.2} max {:.2} ms, over 1.5x median {}",
            self.count, self.p50, self.p95, self.p99, self.max, self.over_1_5x_median
        )
    }
}
