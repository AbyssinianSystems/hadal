// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The same kernels in CubeCL: one source, compiled at run time for the GPU or for the CPU.

use crate::cpu::Pixel;
use crate::{HEIGHT, WIDTH};
use cubecl::client::Client;
use cubecl::prelude::*;
use cubecl::server::Handle;

#[cube(launch_unchecked)]
fn multiply<N: Size>(a: &[Vector<f32, N>], b: &[Vector<f32, N>], out: &mut [Vector<f32, N>]) {
    if ABSOLUTE_POS < out.len() {
        let s = a[ABSOLUTE_POS];
        let d = b[ABSOLUTE_POS];
        let one = Vector::<f32, N>::new(1.0);
        let sa = Vector::<f32, N>::new(s.extract(3usize));
        let da = Vector::<f32, N>::new(d.extract(3usize));
        out[ABSOLUTE_POS] = s * (one - da) + d * (one - sa) + s * d;
    }
}

/// One pass of the blur. `across`: along rows, else along columns.
#[cube(launch_unchecked)]
fn blur<N: Size>(
    a: &[Vector<f32, N>],
    weights: &[f32],
    out: &mut [Vector<f32, N>],
    width: u32,
    height: u32,
    #[comptime] across: bool,
    #[comptime] taps: u32,
) {
    if ABSOLUTE_POS < out.len() {
        let pos = ABSOLUTE_POS as u32;
        let x = (pos % width) as i32;
        let y = (pos / width) as i32;
        let r = (taps / 2) as i32;
        let mut sum = Vector::<f32, N>::new(0.0);
        for k in 0..taps {
            let at = if comptime![across] {
                y * width as i32 + clamp(x + k as i32 - r, 0, width as i32 - 1)
            } else {
                clamp(y + k as i32 - r, 0, height as i32 - 1) * width as i32 + x
            };
            sum += a[at as usize] * Vector::<f32, N>::new(weights[k as usize]);
        }
        out[ABSOLUTE_POS] = sum;
    }
}

const PIXELS: usize = (WIDTH * HEIGHT) as usize;
const LANES: usize = 4;

pub struct Kernels {
    client: Client,
    a: Handle,
    b: Handle,
    mid: Handle,
    pub out: Handle,
    weights: Handle,
    taps: usize,
}

impl Kernels {
    pub fn new(client: Client, a: &[Pixel], b: &[Pixel], weights: &[f32]) -> Kernels {
        let bytes = PIXELS * 16;
        Kernels {
            a: client.create_from_slice(bytemuck::cast_slice(a)),
            b: client.create_from_slice(bytemuck::cast_slice(b)),
            mid: client.empty(bytes),
            out: client.empty(bytes),
            weights: client.create_from_slice(bytemuck::cast_slice(weights)),
            taps: weights.len(),
            client,
        }
    }

    fn size(&self) -> (CubeCount, CubeDim) {
        let dim = CubeDim::new(&self.client, PIXELS);
        (cubecl::calculate_cube_count_elemwise(&self.client, PIXELS, dim), dim)
    }

    pub fn multiply(&self) {
        let (count, dim) = self.size();
        // SAFETY: every index is below `out.len()`, and all three buffers hold PIXELS pixels.
        unsafe {
            multiply::launch_unchecked(
                &self.client,
                count,
                dim,
                LANES,
                BufferArg::from_raw_parts(self.a.clone(), PIXELS),
                BufferArg::from_raw_parts(self.b.clone(), PIXELS),
                BufferArg::from_raw_parts(self.out.clone(), PIXELS),
            )
        }
    }

    pub fn blur(&self) {
        for (from, to, across) in [(&self.a, &self.mid, true), (&self.mid, &self.out, false)] {
            let (count, dim) = self.size();
            // SAFETY: coordinates are clamped to the image; `weights` holds `taps` values.
            unsafe {
                blur::launch_unchecked(
                    &self.client,
                    count,
                    dim,
                    LANES,
                    BufferArg::from_raw_parts(from.clone(), PIXELS),
                    BufferArg::from_raw_parts(self.weights.clone(), self.taps),
                    BufferArg::from_raw_parts(to.clone(), PIXELS),
                    WIDTH,
                    HEIGHT,
                    across,
                    self.taps as u32,
                )
            }
        }
    }

    /// Waits for everything launched so far.
    pub fn wait(&self) -> Result<(), String> {
        cubecl::future::block_on(self.client.sync()).map_err(|e| format!("{e:?}"))
    }

    pub fn read(&self) -> Result<Vec<Pixel>, String> {
        let bytes = self.client.read_one(self.out.clone()).map_err(|e| format!("{e:?}"))?;
        Ok(bytemuck::pod_collect_to_vec(&bytes))
    }
}
