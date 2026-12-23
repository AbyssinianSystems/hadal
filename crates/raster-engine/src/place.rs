// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a plane lies on the canvas, and which of its pixels a canvas pixel is made from.
//!
//! A plane that is only moved is read tile by tile (`store.rs`). Any other is resampled: each block of
//! canvas pixels becomes a [`Job`] for the kernels. All decisions are made here in `f64`, from a
//! block's place on the canvas alone, so both devices and every way of cutting the canvas make the
//! same ones.
//!
//! Written from: Heckbert, "Fundamentals of Texture Mapping and Image Warping" (1989), for the inverse
//! mapping, its derivatives and the widened filter; Williams, "Pyramidal Parametrics" (1983), for the
//! smaller copies; Keys, "Cubic Convolution Interpolation for Digital Image Processing" (1981), for
//! the cubic.

use crate::TILE;
use crate::model::{Matrix, Sampling, Transform};
use crate::region::Rect;

/// Planes have negative positions, and a [`Rect`] does not: here a plane's origin is at (BIAS, BIAS).
pub const BIAS: i32 = 1 << 23;
/// The pixels a plane can have, both ways from its origin.
pub const SPACE: (u32, u32) = (1 << 24, 1 << 24);
/// The smallest copy of a plane: 1/2^14, which is 1024 pixels wide for the largest.
const MAX_SHRINK: u8 = 14;
/// Previews up to this level are resampled straight from the plane. Those above are made from this one,
/// or a change to a few pixels would show in a wide area around them.
pub const DIRECT: u8 = 3;
/// The most pixels of a copy that one canvas pixel spans, either way.
pub const MOST: f32 = 8.0;
/// The nearest pixel to a place this close under the border of two is the later one, so that a rounding
/// error does not choose.
pub const NEAREST_TIP: f32 = 1.0 / 1024.0;
/// Pixels along the side of a block where a plane is seen in perspective: each picks its own copy.
const BLOCK: u32 = 32;
/// The most pixels along the side of what such a block reads.
const MAX_READ: f64 = 256.0;
/// Keeps a scale of exactly 1/2 on one side of the choice.
const NUDGE: f64 = 1.0 + 1e-6;

/// Where a plane is, and what it has where no tile was written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub offset: [i32; 2],
    pub outside: f32,
    pub transform: Option<Transform>,
    pub repeat: Option<[u32; 2]>,
}

/// A block of canvas pixels to resample.
#[derive(Clone, Copy, Debug)]
pub struct Job {
    pub rect: Rect,
    /// The copy of the plane it reads: 1/2^shrink of its size.
    pub shrink: u8,
    /// All it can read of that copy.
    pub from: Rect,
    /// Takes a canvas pixel's middle, counted from `middle`, to a place in the copy counted from
    /// `origin`: x and y still to be divided by the third.
    pub matrix: [[f32; 3]; 3],
    pub middle: (i32, i32),
    pub origin: (i32, i32),
    /// How far the filter reaches in pixels of the copy, before it is widened. 0: the nearest pixel.
    pub reach: f32,
}

impl Placed {
    /// Whether its pixels are the canvas's, at another place.
    pub fn only_moved(&self) -> bool {
        self.transform.is_none() && self.repeat.is_none()
    }

    /// Whether smaller copies of the plane itself stay right when `self` becomes `to`.
    pub fn same_plane(&self, to: &Placed) -> bool {
        (self.repeat, self.outside) == (to.repeat, to.outside)
    }

    /// The canvas pixels under one of the plane's tiles, if it is only moved.
    fn moved_tile(&self, size: (u32, u32), at: (i32, i32)) -> Rect {
        let span = |offset: i32, t: i32, size: u32| {
            let start = i64::from(offset) + i64::from(t) * i64::from(TILE);
            let clip = |v: i64| v.clamp(0, i64::from(size)) as u32;
            (clip(start), clip(start + i64::from(TILE)))
        };
        let ((x0, x1), (y0, y1)) = (span(self.offset[0], at.0, size.0), span(self.offset[1], at.1, size.1));
        Rect::new(x0, y0, x1, y1)
    }

    /// The canvas pixels that can show anything of tiles `first` to `last`, at any level.
    pub fn shows(&self, size: (u32, u32), first: (i32, i32), last: (i32, i32)) -> Option<Rect> {
        let canvas = Rect::new(0, 0, size.0, size.1);
        let shown = if self.only_moved() {
            self.moved_tile(size, first).hull(self.moved_tile(size, last))
        } else if let Some([w, h]) = self.repeat {
            // Every pixel that repeats is everywhere, as far as anybody can tell quickly.
            let meets = |a: i32, b: i32, len: u32| b >= 0 && i64::from(a) * i64::from(TILE) < i64::from(len);
            if meets(first.0, last.0, w) && meets(first.1, last.1, h) { canvas } else { Rect::default() }
        } else {
            let tiles = biased(first).hull(biased(last));
            let inverse = self.inverse();
            let reads = |cell: Rect| {
                (0..=DIRECT).any(|level| {
                    let part = Rect::new(cell.x0 >> level, cell.y0 >> level, cell.x1.div_ceil(1 << level), cell.y1.div_ceil(1 << level));
                    self.jobs_of(&inverse, level, part).any(|job| !job.from.and(shrunk(tiles, job.shrink)).is_empty())
                })
            };
            canvas.tiles().map(|at| Rect::of_tile(at).and(canvas)).filter(|cell| reads(*cell)).reduce(|a, b| a.hull(b))?
        };
        Some(shown).filter(|r| !r.is_empty())
    }

    /// From canvas pixels at full size to the plane, whose origin is at `BIAS`.
    fn inverse(&self) -> Matrix {
        let forward = self.transform.map_or(IDENTITY, |t| t.matrix);
        let bias = f64::from(BIAS);
        let offset = self.offset.map(f64::from);
        times(&moved(bias, bias), &times(&inverse(&forward), &moved(-offset[0], -offset[1])))
    }

    /// How to fill `rect`, which lies in one canvas tile, at `level`. Parts that show nothing are left
    /// out.
    pub fn jobs(&self, level: u8, rect: Rect) -> impl Iterator<Item = Job> {
        self.jobs_of(&self.inverse(), level, rect)
    }

    fn jobs_of(&self, inverse: &Matrix, level: u8, rect: Rect) -> impl Iterator<Item = Job> + use<> {
        let repeat = self.repeat;
        let reach = match self.transform.map(|t| t.sampling) {
            None | Some(Sampling::Nearest) => 0.0,
            Some(Sampling::Linear) => 1.0,
            Some(Sampling::Cubic) => 2.0,
        };
        let scale = f64::from(1u32 << level);
        let to_plane = times(inverse, &[[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, 1.0]]);
        let flat = to_plane[2][0] == 0.0 && to_plane[2][1] == 0.0;
        let edge = if flat { TILE } else { BLOCK };
        let (cols, rows) = (rect.x0 / edge..rect.x1.div_ceil(edge), rect.y0 / edge..rect.y1.div_ceil(edge));
        rows.flat_map(move |y| cols.clone().map(move |x| (x, y))).filter_map(move |(x, y)| {
            job(&to_plane, flat, reach, repeat, Rect::new(x * edge, y * edge, (x + 1) * edge, (y + 1) * edge), rect)
        })
    }
}

/// The job for `block`, of which only what is in `rect` is wanted.
fn job(to_plane: &Matrix, flat: bool, reach: f64, repeat: Option<[u32; 2]>, block: Rect, rect: Rect) -> Option<Job> {
    let middle = (((block.x0 + block.x1) / 2) as i32, ((block.y0 + block.y1) / 2) as i32);
    let ([u, v], wide) = seen(to_plane, middle)?;
    let mut shrink = shrink_for(wide);
    let corners = [(block.x0, block.y0), (block.x1, block.y0), (block.x0, block.y1), (block.x1, block.y1)];
    let mut span = Some([f64::MAX, f64::MAX, f64::MIN, f64::MIN]);
    for (x, y) in corners {
        // Between corners that can all be seen, everything is.
        span = match (span, seen(to_plane, (x as i32, y as i32))) {
            (Some([x0, y0, x1, y1]), Some(([u, v], _))) => Some([x0.min(u), y0.min(v), x1.max(u), y1.max(v)]),
            _ => None,
        };
    }
    let size = |[x0, y0, x1, y1]: [f64; 4]| f64::max(x1 - x0, y1 - y0);
    match span {
        _ if flat => {}
        Some(span) => {
            while shrink < MAX_SHRINK && size(span) / part(shrink) > MAX_READ {
                shrink += 1;
            }
        }
        // It has the horizon in it.
        None => shrink = MAX_SHRINK,
    }
    // How many pixels of the copy one of the plane is. Where the origin lies in the copy.
    let by = repeat.map_or([1.0 / part(shrink); 2], |period| period.map(|len| repeat_scale(len, shrink)));
    let (bias, start) = (f64::from(BIAS), f64::from(BIAS >> shrink));
    let space = shrunk(Rect::new(0, 0, SPACE.0, SPACE.1), shrink);
    let from = span.map_or(space, |span| {
        let around = |k: usize| reach * if flat { (wide[k] * by[k]).clamp(1.0, MOST.into()) } else { MOST.into() } + 1.0;
        let clip = |v: f64| v.clamp(0.0, space.x1.into()) as u32;
        let place = |v: f64, k: usize| (v - bias) * by[k] + start;
        Rect::new(
            clip((place(span[0], 0) - around(0)).floor()),
            clip((place(span[1], 1) - around(1)).floor()),
            clip((place(span[2], 0) + around(0)).ceil()),
            clip((place(span[3], 1) + around(1)).ceil()),
        )
    });
    if from.is_empty() {
        return None;
    }

    let origin = [(u - bias) * by[0] + start, (v - bias) * by[1] + start].map(f64::floor);
    let shift = [[by[0], 0.0, start - bias * by[0] - origin[0]], [0.0, by[1], start - bias * by[1] - origin[1]], [0.0, 0.0, 1.0]];
    let m = times(&times(&shift, to_plane), &moved(middle.0.into(), middle.1.into()));
    let whole = 1.0 / m[2][2];
    Some(Job {
        rect: block.and(rect),
        shrink,
        from,
        matrix: m.map(|row| row.map(|v| (v * whole) as f32)),
        middle,
        origin: (origin[0] as i32, origin[1] as i32),
        reach: reach as f32,
    })
}

/// Where a canvas position is in the plane, and how many of the plane's pixels a canvas pixel there
/// spans across and down. `None` if it is on or behind the horizon.
fn seen(m: &Matrix, (x, y): (i32, i32)) -> Option<([f64; 2], [f64; 2])> {
    let (x, y) = (f64::from(x), f64::from(y));
    let [u, v, w] = m.map(|[a, b, c]| a * x + b * y + c);
    // Far past anything a plane can have, long before it is 0.
    if w.is_nan() || w <= 1e-12 {
        return None;
    }
    let at = [u / w, v / w];
    let wide = [0, 1].map(|k| f64::hypot((m[k][0] - at[k] * m[2][0]) / w, (m[k][1] - at[k] * m[2][1]) / w));
    at.iter().chain(&wide).all(|v| v.is_finite()).then_some((at, wide))
}

/// The copy in which a canvas pixel spans at least one pixel and under two the way it spans fewer, or
/// at most [`MOST`] the other way.
fn shrink_for([a, b]: [f64; 2]) -> u8 {
    let halvings = |v: f64| (v * NUDGE).max(1.0).log2().floor();
    f64::max(halvings(a.min(b)), halvings(a.max(b)) - f64::from(MOST).log2() + 1.0).clamp(0.0, MAX_SHRINK.into()) as u8
}

fn part(shrink: u8) -> f64 {
    f64::from(1u32 << shrink)
}

/// After how many pixels the copy of a plane that repeats after `len` does. Always a whole number, so
/// what one of its pixels stands for is not always 2^shrink.
pub fn repeat_at(len: u32, shrink: u8) -> u32 {
    len.div_ceil(1 << shrink)
}

fn repeat_scale(len: u32, shrink: u8) -> f64 {
    match repeat_at(len, shrink) {
        // It is the same everywhere, so any scale is right.
        1 => 1.0 / part(shrink),
        copied => f64::from(copied) / f64::from(len),
    }
}

/// Where the first pixel lies in the picture that a [`shrink_job`] reads.
pub const AROUND: i32 = 8;

/// Makes `rect` of a copy from a larger one, `by` times as large each way, up to 2.
pub fn shrink_job(rect: Rect, by: [f64; 2]) -> Job {
    let around = f64::from(AROUND);
    let low = |v: u32, k: usize| (f64::from(v) * by[k] + around - 3.0).floor() as u32;
    let high = |v: u32, k: usize| (f64::from(v) * by[k] + around + 3.0).ceil() as u32;
    let middle = [rect.x0 / TILE, rect.y0 / TILE].map(|t| t * TILE + TILE / 2);
    let at = [0, 1].map(|k| f64::from(middle[k]) * by[k] + around);
    let row = |k: usize| {
        std::array::from_fn(|i| {
            if i == k {
                by[k] as f32
            } else if i == 2 {
                at[k].fract() as f32
            } else {
                0.0
            }
        })
    };
    Job {
        rect,
        shrink: 0,
        from: Rect::new(low(rect.x0, 0), low(rect.y0, 1), high(rect.x1, 0), high(rect.y1, 1)),
        matrix: [row(0), row(1), [0.0, 0.0, 1.0]],
        middle: (middle[0] as i32, middle[1] as i32),
        origin: (at[0] as i32, at[1] as i32),
        reach: 1.0,
    }
}

/// The pixels of a smaller copy that have any of `rect` in them.
pub fn shrunk(rect: Rect, shrink: u8) -> Rect {
    let up = |v: u32| v.div_ceil(1 << shrink);
    Rect::new(rect.x0 >> shrink, rect.y0 >> shrink, up(rect.x1), up(rect.y1))
}

/// Where a tile lies when the plane's origin is at [`BIAS`].
pub fn biased(at: (i32, i32)) -> Rect {
    let start = |t: i32| (i64::from(BIAS) + i64::from(t) * i64::from(TILE)).clamp(0, SPACE.0.into()) as u32;
    Rect::new(start(at.0), start(at.1), start(at.0 + 1), start(at.1 + 1))
}

const IDENTITY: Matrix = moved(0.0, 0.0);

const fn moved(x: f64, y: f64) -> Matrix {
    [[1.0, 0.0, x], [0.0, 1.0, y], [0.0, 0.0, 1.0]]
}

fn times(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|i| std::array::from_fn(|j| a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j]))
}

/// The true inverse, not a multiple of it: the sign of its third row says what is behind the viewer.
fn inverse(m: &Matrix) -> Matrix {
    let minor = |i: usize, j: usize| {
        let ([a, b], [c, d]) = ([(i + 1) % 3, (i + 2) % 3], [(j + 1) % 3, (j + 2) % 3]);
        m[a][c] * m[b][d] - m[a][d] * m[b][c]
    };
    let by = 1.0 / (0..3).map(|j| m[0][j] * minor(0, j)).sum::<f64>();
    std::array::from_fn(|i| std::array::from_fn(|j| minor(j, i) * by))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(matrix: Matrix, sampling: Sampling) -> Placed {
        Placed { offset: [0, 0], outside: 0.0, transform: Some(Transform { matrix, sampling }), repeat: None }
    }

    #[test]
    fn inverses_undo() {
        for m in [[[2.0, 0.5, 9.0], [-1.0, 3.0, 4.0], [0.0, 0.0, 1.0]], [[0.9, 0.1, 40.0], [0.0, 1.2, -7.0], [1e-3, -2e-4, 1.0]]] {
            let one = times(&m, &inverse(&m));
            for (i, row) in one.iter().enumerate() {
                for (j, v) in row.iter().enumerate() {
                    assert!((v - f64::from(u8::from(i == j))).abs() < 1e-12, "{one:?}");
                }
            }
        }
    }

    #[test]
    fn copies_are_as_small_as_the_scale_allows() {
        assert_eq!(
            [[1.0, 1.0], [0.1, 0.1], [2.0, 2.0], [2.0 - 1e-12, 2.0], [7.9, 4.0], [1.0, 7.9], [1.0, 64.0]].map(shrink_for),
            [0, 0, 1, 1, 2, 0, 4]
        );
    }

    /// A picture shrunk to almost nothing, one that is far away, and the horizon.
    #[test]
    fn no_job_reads_much() {
        let tile = Rect::new(256, 0, 512, 256);
        let scale = |by: f64| [[by, 0.0, 0.0], [0.0, by, 0.0], [0.0, 0.0, 1.0]];
        for m in [scale(1e-7), scale(0.01), scale(1e6), [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, 0.0, 1.0]]] {
            for sampling in [Sampling::Nearest, Sampling::Linear, Sampling::Cubic] {
                for level in [0, DIRECT] {
                    for job in placed(m, sampling).jobs(level, tile) {
                        assert!(job.from.width().max(job.from.height()) <= 3000, "{m:?}: {job:?}");
                        assert!(job.matrix.iter().flatten().all(|v| v.is_finite()), "{m:?}: {job:?}");
                    }
                }
            }
        }
        assert_eq!(placed([[1.0, 0.0, 1e9], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], Sampling::Linear).jobs(0, tile).count(), 0);
    }
}
