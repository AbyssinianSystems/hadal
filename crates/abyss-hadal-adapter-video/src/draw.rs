// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Puts pictures of files on the canvas, and turns canvases into pictures for an encoder.
#![allow(unsafe_code)]

use crate::media::{Frame, check};
use crate::sys::*;
use port_harness::PortError;
use std::ffi::c_int;
use std::ptr::null_mut;
use std::sync::{Mutex, PoisonError};

/// 8-bit RGBA, rows top to bottom without gaps.
#[derive(Clone)]
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub px: Vec<u8>,
}

impl Canvas {
    pub fn black((width, height): (u32, u32)) -> Canvas {
        let (width, height) = (width as usize, height as usize);
        Canvas { width, height, px: [0, 0, 0, 255].repeat(width * height) }
    }

    /// `weight` of `other` and the rest of this one.
    pub fn mix(&mut self, other: &Canvas, weight: f64) {
        let new = (weight * 65536.0).round() as u32;
        let old = 65536 - new;
        for (a, b) in self.px.iter_mut().zip(&other.px) {
            *a = ((u32::from(*a) * old + u32::from(*b) * new + 32768) >> 16) as u8;
        }
    }
}

/// Everything a scaler is made for.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Job {
    from: (c_int, c_int, c_int),
    to: (c_int, c_int, c_int),
    /// The matrix of the side that is not RGB, and whether each side uses the full range.
    matrix: c_int,
    full: (bool, bool),
}

struct Scaler(*mut SwsContext);
// SAFETY: FFmpeg does not tie it to a thread.
unsafe impl Send for Scaler {}
impl Drop for Scaler {
    fn drop(&mut self) {
        // SAFETY: made by `sws_alloc_context` and freed once.
        unsafe { sws_freeContext(self.0) }
    }
}

impl Scaler {
    fn new(job: Job) -> Result<Scaler, PortError> {
        // Colour is stored at half the size, and curves through so few points overshoot at its edges.
        let kind = if job.to.0 < job.from.0 { SWS_AREA } else { SWS_BICUBLIN };
        let flags = kind | SWS_ACCURATE_RND | SWS_FULL_CHR_H_INT | SWS_FULL_CHR_H_INP;
        // SAFETY: plain values. The tables are constants of FFmpeg.
        unsafe {
            let ctx = sws_alloc_context();
            let Some(c) = ctx.as_mut() else { return Err(PortError::ResourceLimit("no memory to scale a picture".into())) };
            // Constants of C enums are signed with Visual Studio, and unsigned elsewhere.
            c.flags = flags as _;
            // With more, rows where two threads meet come out in slightly wrong colours.
            c.threads = 1;
            (c.src_w, c.src_h, c.src_format) = job.from;
            (c.dst_w, c.dst_h, c.dst_format) = job.to;
            let scaler = Scaler(ctx);
            let table = sws_getCoefficients(job.matrix);
            // It says no where neither side has a matrix, and then none is needed.
            sws_setColorspaceDetails(ctx, table, job.full.0.into(), table, job.full.1.into(), 0, 1 << 16, 1 << 16);
            if sws_init_context(ctx, null_mut(), null_mut()) < 0 {
                return Err(PortError::Unsupported("the way the file stores colours".into()));
            }
            Ok(scaler)
        }
    }
}

/// An empty picture with room for its pixels.
pub fn blank(width: c_int, height: c_int, format: c_int) -> Result<Frame, PortError> {
    let to = Frame::new()?;
    // SAFETY: the frame is ours alone.
    unsafe {
        ((*to.0).width, (*to.0).height, (*to.0).format) = (width, height, format);
        check(av_frame_get_buffer(to.0, 0), "memory for a picture")?;
    }
    Ok(to)
}

/// Scalers take a while to set up, so they are kept.
#[derive(Default)]
pub struct Scalers(Mutex<Vec<(Job, Scaler)>>);

impl Scalers {
    fn with<T>(&self, job: Job, f: impl FnOnce(&Scaler) -> T) -> Result<T, PortError> {
        let lock = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let ready = {
            let mut all = lock();
            all.iter().rposition(|(j, _)| *j == job).map(|i| all.remove(i).1)
        };
        let scaler = match ready {
            Some(s) => s,
            None => Scaler::new(job)?,
        };
        let done = f(&scaler);
        let mut all = lock();
        if all.len() >= 12 {
            all.remove(0);
        }
        all.push((job, scaler));
        Ok(done)
    }

    /// Draws a picture of a file into `[x0, y0, x1, y1]`, turned clockwise by quarters.
    pub fn draw(&self, picture: &Frame, turns: u8, [x0, y0, x1, y1]: [usize; 4], canvas: &mut Canvas) -> Result<(), PortError> {
        // SAFETY: a finished frame is not changed while it is shared.
        let f = unsafe { &*picture.0 };
        let (w, h) = (x1 - x0, y1 - y0);
        // As stored, before the turn.
        let (sw, sh) = if turns % 2 == 1 { (h, w) } else { (w, h) };
        // A file that names no matrix is BT.601 up to 576 rows, and BT.709 above (design-video-port.md).
        let matrix = match f.colorspace {
            AVCOL_SPC_UNSPECIFIED | AVCOL_SPC_RESERVED if f.height <= 576 => AVCOL_SPC_SMPTE170M,
            AVCOL_SPC_UNSPECIFIED | AVCOL_SPC_RESERVED => AVCOL_SPC_BT709,
            named => named,
        };
        let job = Job {
            from: (f.width, f.height, f.format),
            to: (sw as c_int, sh as c_int, AV_PIX_FMT_RGBA as c_int),
            matrix: matrix as c_int,
            full: (f.color_range == AVCOL_RANGE_JPEG, true),
        };
        let out = blank(job.to.0, job.to.1, job.to.2)?;
        // SAFETY: the scaler was made for the sizes and formats of these two frames.
        let rows = self.with(job, |s| unsafe { sws_scale_frame(s.0, out.0, picture.0) })?;
        check(rows, "the colours")?;
        // SAFETY: nothing writes to it any more. It has `sh` rows of `stride` bytes.
        let (out, stride) = unsafe {
            let stride = (*out.0).linesize[0] as usize;
            (std::slice::from_raw_parts((*out.0).data[0], stride * (sh - 1) + sw * 4), stride)
        };
        for (y, row) in canvas.px.chunks_exact_mut(canvas.width * 4).skip(y0).take(h).enumerate() {
            let row = &mut row[x0 * 4..x1 * 4];
            if turns == 0 {
                row.copy_from_slice(&out[y * stride..][..w * 4]);
            } else {
                for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (sx, sy) = match turns {
                        1 => (y, sh - 1 - x),
                        2 => (sw - 1 - x, sh - 1 - y),
                        _ => (sw - 1 - y, x),
                    };
                    px.copy_from_slice(&out[sy * stride + sx * 4..][..4]);
                }
            }
            // Some files have see-through pictures. The port has none.
            row.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px[3] = 255);
        }
        Ok(())
    }

    /// BT.709 in limited range, for an encoder. `to` has its size, format and memory.
    pub fn encode(&self, canvas: &Canvas, to: &mut Frame) -> Result<(), PortError> {
        // SAFETY: the frame is ours alone.
        let f = unsafe { &mut *to.0 };
        let size = (canvas.width as c_int, canvas.height as c_int);
        let job = Job {
            from: (size.0, size.1, AV_PIX_FMT_RGBA as c_int),
            to: (f.width, f.height, f.format),
            matrix: AVCOL_SPC_BT709 as c_int,
            full: (true, false),
        };
        let from = blank(size.0, size.1, job.from.2)?;
        // SAFETY: it was just made with `size.1` rows of `linesize` bytes, and is ours alone.
        unsafe {
            let stride = (*from.0).linesize[0] as usize;
            for (y, row) in canvas.px.chunks_exact(canvas.width * 4).enumerate() {
                std::ptr::copy_nonoverlapping(row.as_ptr(), (*from.0).data[0].add(y * stride), row.len());
            }
        }
        // SAFETY: the scaler was made for the sizes and formats of these two frames.
        let rows = self.with(job, |s| unsafe { sws_scale_frame(s.0, to.0, from.0) })?;
        check(rows, "the colours").map(drop)
    }
}
