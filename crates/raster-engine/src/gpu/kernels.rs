// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`Kernels`] for the GPU: which entry point of `kernels.wgsl` or `blur.wgsl` does an operation, and
//! with which settings.

use super::Gpu;
use super::memory::{Buffer, Use};
use crate::blend;
use crate::cache::{Cache, Key, Value};
use crate::kernels::{Bytes, Kernels, Raw, Shares};
use crate::model::{Band, Combine, Input, Op};
use crate::op::window;
use crate::paint::{Style, Way, weights};
use crate::place::Job;
use crate::region::{Px, Rect};
use crate::vector::vec4f;
use crate::{Depth, Lost, PlaneId, TILE};
use std::cell::RefCell;
use std::sync::Arc;

/// The entry points.
macro_rules! entry_points {
    ($($kernel:ident: $name:literal,)*) => {
        #[derive(Clone, Copy, Debug)]
        pub enum Kernel {
            $($kernel,)*
        }

        impl Kernel {
            pub const ALL: [Kernel; [$($name),*].len()] = [$(Kernel::$kernel),*];

            pub fn entry_point(self) -> &'static str {
                match self {
                    $(Kernel::$kernel => $name,)*
                }
            }
        }
    };
}

entry_points! {
    Fill: "fill",
    FillMask: "fill_mask",
    Copy: "copy",
    CopyMask: "copy_mask",
    Decode: "decode",
    DecodeMask: "decode_mask",
    Shrink: "shrink",
    ShrinkMask: "shrink_mask",
    Encode: "encode",
    Resample: "resample",
    ResampleMask: "resample_mask",
    Keep: "keep",
    Tone: "tone",
    ToneMask: "tone_mask",
    LimitAlpha: "limit_alpha",
    Brightness: "brightness",
    NearHue: "near_hue",
    Grey: "grey",
    Detail: "detail",
    Combine: "combine",
    Join: "join",
    Sums: "sums_px",
    Blur: "blur_px",
    SumsMask: "sums_mask",
    BlurMask: "blur_mask",
}

/// `Params` in `kernels.wgsl`, padded to the distance a GPU may ask for between two of them.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Params {
    rect: [i32; 4],
    out_at: [i32; 4],
    a_at: [i32; 4],
    b_at: [i32; 4],
    covers: [i32; 4],
    codes: [u32; 4],
    more_codes: [u32; 4],
    u: [f32; 4],
    v: [f32; 4],
    w: [f32; 4],
    ranges: [[f32; 4]; 16],
    padding: [[u32; 4]; 6],
}

/// How many blend ranges `Params` has room for. The port allows as many.
const MAX_RANGES: usize = 8;

/// The settings of an operation, all 0 but for those named.
#[derive(Clone, Copy, Default)]
struct Settings {
    covers: Rect,
    codes: [u32; 4],
    id: u64,
    u: [f32; 4],
    v: [f32; 4],
    w: [f32; 4],
}

/// A buffer and the canvas pixels in it.
pub struct Pixels<const BYTES: u64> {
    buffer: Arc<Buffer>,
    rect: Rect,
}

pub type Picture = Pixels<16>;
pub type Mask = Pixels<4>;

/// Where a buffer lies on the canvas: x, y and the width of a row.
type Lies = [i32; 4];

fn lies(rect: Rect) -> Lies {
    [rect.x0 as i32, rect.y0 as i32, rect.width() as i32, 0]
}

fn corners(rect: Rect) -> [i32; 4] {
    [rect.x0, rect.y0, rect.x1, rect.y1].map(|v| v as i32)
}

fn numbers(v: vec4f) -> [f32; 4] {
    [v.x, v.y, v.z, v.w]
}

impl<const BYTES: u64> Pixels<BYTES> {
    fn at(&self) -> (&Arc<Buffer>, Lies) {
        (&self.buffer, lies(self.rect))
    }
}

impl<const BYTES: u64> Bytes for Pixels<BYTES> {
    fn bytes(&self) -> usize {
        self.buffer.wgpu.size() as usize
    }
}

/// A written tile's samples.
pub struct Tile(Arc<Buffer>);

impl Bytes for Tile {
    fn bytes(&self) -> usize {
        self.0.wgpu.size() as usize
    }
}

struct Dispatch {
    kernel: Kernel,
    /// The output and the inputs.
    buffers: [Option<Arc<Buffer>>; 3],
    groups: (u32, u32),
}

/// Notes down work for the GPU, for one thread. What it makes is there for others only after the work
/// was sent, which [`Kernels::apart`] and [`Kernels::finish`] do.
pub struct Recorder {
    gpu: Arc<Gpu>,
    work: RefCell<Work>,
}

#[derive(Default)]
struct Work {
    dispatches: Vec<Dispatch>,
    params: Vec<Params>,
    /// Of buffers taken since the last time work was sent.
    bytes: u64,
}

/// Work is sent early once it holds this much memory: a document may have thousands of layers.
const MAX_BYTES: u64 = 128 << 20;

impl Recorder {
    pub fn new(gpu: &Arc<Gpu>) -> Recorder {
        Recorder { gpu: gpu.clone(), work: RefCell::default() }
    }

    fn buffer(&self, bytes: u64) -> Arc<Buffer> {
        if self.work.borrow().bytes > MAX_BYTES {
            self.send(None);
        }
        self.work.borrow_mut().bytes += bytes;
        Arc::new(self.gpu.pool.get(Use::Storage, bytes))
    }

    fn pixels<const BYTES: u64>(&self, rect: Rect) -> Pixels<BYTES> {
        Pixels { buffer: self.buffer(rect.area() as u64 * BYTES), rect }
    }

    /// Notes down that `kernel` works on the pixels of `rect`.
    fn note(&self, kernel: Kernel, rect: Rect, out: (&Arc<Buffer>, Lies), inputs: &[(&Arc<Buffer>, Lies)], s: Settings) {
        self.note_with(kernel, rect, out, inputs, s, [[0.0; 4]; 2 * MAX_RANGES]);
    }

    fn note_with(
        &self,
        kernel: Kernel,
        rect: Rect,
        out: (&Arc<Buffer>, Lies),
        inputs: &[(&Arc<Buffer>, Lies)],
        s: Settings,
        ranges: [[f32; 4]; 2 * MAX_RANGES],
    ) {
        if rect.is_empty() {
            return;
        }
        let lies = |i: usize| inputs.get(i).map_or([0; 4], |(_, lies)| *lies);
        let mut work = self.work.borrow_mut();
        work.params.push(Params {
            rect: corners(rect),
            out_at: out.1,
            a_at: lies(0),
            b_at: lies(1),
            covers: corners(s.covers),
            codes: s.codes,
            more_codes: [s.id as u32, (s.id >> 32) as u32, 0, 0],
            u: s.u,
            v: s.v,
            w: s.w,
            ranges,
            padding: [[0; 4]; 6],
        });
        let input = |i: usize| inputs.get(i).map(|(buffer, _)| (*buffer).clone());
        work.dispatches.push(Dispatch {
            kernel,
            buffers: [Some(out.0.clone()), input(0), input(1)],
            groups: ((rect.width() as u32).div_ceil(8), (rect.height() as u32).div_ceil(8)),
        });
    }

    /// Sends the work so far to the GPU, and after it a copy of the first buffer to the second.
    fn send(&self, copy: Option<(&Buffer, &Buffer)>) -> Option<wgpu::SubmissionIndex> {
        let work = self.work.take();
        if work.dispatches.is_empty() && copy.is_none() {
            return None;
        }
        let gpu = &self.gpu;
        let params: &[u8] = bytemuck::cast_slice(&work.params);
        let settings = gpu.pool.get(Use::Params, params.len() as u64);
        gpu.queue.write_buffer(&settings.wgpu, 0, params);
        // Something to bind where a kernel takes fewer inputs.
        let nothing = gpu.pool.get(Use::Storage, 256);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            // wgpu has each dispatch wait for the ones it reads from.
            let mut pass = encoder.begin_compute_pass(&Default::default());
            for (i, d) in work.dispatches.iter().enumerate() {
                let storage = |n: usize| {
                    let b = d.buffers[n].as_deref().unwrap_or(&nothing);
                    bind(n as u32 + 1, &b.wgpu, b.bytes)
                };
                let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &gpu.bindings,
                    entries: &[bind(0, &settings.wgpu, size_of::<Params>() as u64), storage(0), storage(1), storage(2)],
                });
                pass.set_pipeline(gpu.pipeline(d.kernel));
                pass.set_bind_group(0, &group, &[(i * size_of::<Params>()) as u32]);
                pass.dispatch_workgroups(d.groups.0, d.groups.1, 1);
            }
        }
        if let Some((from, to)) = copy {
            encoder.copy_buffer_to_buffer(&from.wgpu, 0, &to.wgpu, 0, from.bytes);
        }
        // Until here `work` held its buffers: from now on the GPU does things in the order they are
        // sent, so another use of one comes after this.
        Some(gpu.queue.submit([encoder.finish()]))
    }

    /// Copies a buffer to `out`, after all work so far.
    fn fetch(&self, from: &Buffer, out: &mut [u8]) -> Result<(), Lost> {
        let gpu = &self.gpu;
        let back = gpu.pool.get(Use::Back, from.bytes);
        let sent = self.send(Some((from, &back)));
        gpu.state()?;
        let lost = |e: &dyn std::fmt::Display| gpu.state().err().unwrap_or_else(|| Lost(e.to_string()));
        let part = back.wgpu.slice(..from.bytes);
        let (done, wait) = std::sync::mpsc::channel();
        part.map_async(wgpu::MapMode::Read, move |result| drop(done.send(result)));
        gpu.device.poll(wgpu::PollType::Wait { submission_index: sent, timeout: None }).map_err(|e| lost(&e))?;
        // Another thread's poll may be the one that calls back.
        wait.recv().map_err(|e| lost(&e))?.map_err(|e| lost(&e))?;
        out.copy_from_slice(&part.get_mapped_range());
        back.wgpu.unmap();
        gpu.state()
    }

    #[cfg(test)]
    pub(crate) fn upload<const BYTES: u64>(&self, rect: Rect, values: &[u8]) -> Pixels<BYTES> {
        let out = self.pixels(rect);
        self.gpu.queue.write_buffer(&out.buffer.wgpu, 0, values);
        out
    }

    #[cfg(test)]
    pub(crate) fn download<const BYTES: u64>(&self, pixels: &Pixels<BYTES>) -> Result<Vec<f32>, Lost> {
        let mut out = vec![0.0; pixels.buffer.bytes as usize / 4];
        self.fetch(&pixels.buffer, bytemuck::cast_slice_mut(&mut out))?;
        Ok(out)
    }

    /// A tile's samples on the GPU, from the cache.
    fn tile(&self, cache: &Cache<Recorder>, tile: Raw) -> Arc<Tile> {
        let make = || {
            let buffer = self.buffer(tile.samples.len() as u64);
            // Comes before all work sent from now on, whoever sends it.
            self.gpu.queue.write_buffer(&buffer.wgpu, 0, tile.samples);
            Value::Tile(Arc::new(Tile(buffer)))
        };
        match cache.get(Key::Tile { plane: tile.id, at: tile.at }, make) {
            Value::Tile(tile) => tile,
            _ => unreachable!("a tile's key holds a tile"),
        }
    }

    fn decode_with(&self, kernel: Kernel, cache: &Cache<Recorder>, onto: (&Arc<Buffer>, Lies), rect: Rect, tile: Raw) {
        let ((x, y), edge) = (tile.origin, TILE as i32);
        let on_canvas = |v: i32| v.max(0) as u32;
        let covers = Rect::new(on_canvas(x), on_canvas(y), on_canvas(x + edge), on_canvas(y + edge)).and(rect);
        if !covers.is_empty() {
            let samples = self.tile(cache, tile);
            self.note(
                kernel,
                covers,
                onto,
                &[(&samples.0, [x, y, edge, 0])],
                Settings { codes: [tile.depth as u32, 0, 0, 0], ..Default::default() },
            );
        }
    }

    /// A box blur, across and then down.
    fn blur<const BYTES: u64>(&self, [sums, blur]: [Kernel; 2], input: &Pixels<BYTES>, radius: u32, level: u8) -> Pixels<BYTES> {
        let (w, rect) = (window(radius, level), input.rect);
        let u = [w.part as f32, w.share() as f32, 0.0, 0.0];
        let pass = |from: &Pixels<BYTES>, down: u32| {
            let blocks = if down == 0 {
                Rect::new(rect.x0 / 16, rect.y0, rect.x1.div_ceil(16), rect.y1)
            } else {
                Rect::new(rect.x0, rect.y0 / 16, rect.x1, rect.y1.div_ceil(16))
            };
            let settings = Settings { covers: rect, codes: [down, w.whole as u32, 0, 0], u, ..Default::default() };
            let (summed, out) = (self.pixels::<BYTES>(blocks), self.pixels::<BYTES>(rect));
            self.note(sums, blocks, summed.at(), &[from.at()], settings);
            self.note(blur, rect, out.at(), &[from.at(), summed.at()], settings);
            out
        };
        pass(&pass(input, 0), 1)
    }

    /// A mask made from each pixel of a picture.
    fn follow(&self, kernel: Kernel, of: &Picture, rect: Rect, u: [f32; 4]) -> Mask {
        let out = self.pixels(rect);
        self.note(kernel, rect, out.at(), &[of.at()], Settings { u, ..Default::default() });
        out
    }
}

/// The settings of the kernels `Tone` and `ToneMask`. `None` for operations with a kernel of their
/// own.
fn op_codes(op: &Op) -> Option<Settings> {
    let rest = Settings::default();
    Some(match *op {
        Op::Invert => rest,
        Op::Levels { in_black, in_white, gamma, out_black, out_white } => Settings {
            codes: [if gamma == 1.0 { 2 } else { 1 }, 0, 0, 0],
            u: [in_black, 1.0 / (in_white - in_black), 1.0 / gamma, 0.0],
            v: [out_black, out_white - out_black, 0.0, 0.0],
            ..rest
        },
        Op::SlopeOffsetPower { slope: [sr, sg, sb], offset: [or, og, ob], power: [pr, pg, pb] } => {
            Settings { codes: [3, 0, 0, 0], u: [sr, sg, sb, 0.0], v: [or, og, ob, 0.0], w: [pr, pg, pb, 0.0], ..rest }
        }
        Op::BoxBlur { .. } | Op::ClampAlpha { .. } => return None,
    })
}

/// The settings of the kernels `Resample` and `ResampleMask`. `more`: `float` as 0 or 1, or `outside`.
fn job_settings(job: &Job, from: Rect, more: f32) -> Settings {
    let [[ux, uy, u1], [vx, vy, v1], [wx, wy, w1]] = job.matrix;
    Settings {
        covers: from,
        codes: [job.middle.0, job.middle.1, job.origin.0, job.origin.1].map(|v| v as u32),
        u: [ux, uy, u1, job.reach],
        v: [vx, vy, v1, more],
        w: [wx, wy, w1, 0.0],
        ..Default::default()
    }
}

impl Kernels for Recorder {
    type Picture = Picture;
    type Mask = Mask;
    type View = Pixels<0>;
    type Tile = Tile;

    const BAND: u32 = TILE;

    fn apart<R>(&self, work: impl FnOnce(&Recorder) -> R) -> R {
        let own = Recorder::new(&self.gpu);
        let result = work(&own);
        own.send(None);
        result
    }

    fn rect(picture: &Picture) -> Rect {
        picture.rect
    }

    fn filled(&self, rect: Rect, value: Px) -> Picture {
        let out = self.pixels(rect);
        self.note(Kernel::Fill, rect, out.at(), &[], Settings { u: value, ..Default::default() });
        out
    }

    fn filled_mask(&self, rect: Rect, value: f32) -> Mask {
        let out = self.pixels(rect);
        self.note(Kernel::FillMask, rect, out.at(), &[], Settings { u: [value, 0.0, 0.0, 0.0], ..Default::default() });
        out
    }

    fn duplicate(&self, picture: &Picture) -> Picture {
        let out = self.pixels(picture.rect);
        self.note(Kernel::Copy, picture.rect, out.at(), &[picture.at()], Settings::default());
        out
    }

    fn copy(&self, onto: &mut Picture, from: &Picture, by: (i32, i32)) {
        let (buffer, [x, y, width, _]) = from.at();
        let there = (buffer, [x + by.0, y + by.1, width, 0]);
        self.note(Kernel::Copy, onto.rect.and(from.rect.moved(by)), onto.at(), &[there], Settings::default());
    }

    fn decode(&self, cache: &Cache<Recorder>, onto: &mut Picture, tile: Raw) {
        self.decode_with(Kernel::Decode, cache, onto.at(), onto.rect, tile);
    }

    fn decode_mask(&self, cache: &Cache<Recorder>, onto: &mut Mask, tile: Raw) {
        self.decode_with(Kernel::DecodeMask, cache, onto.at(), onto.rect, tile);
    }

    fn shrink(&self, from: &Picture, rect: Rect, shares: Shares, depth: Depth) -> Pixels<0> {
        let kept = kept(depth);
        let out = Pixels { buffer: self.buffer((rect.area() * 4 * kept.sample_bytes()) as u64), rect };
        let settings =
            Settings { covers: from.rect, codes: [kept as u32, 0, 0, 0], u: [shares.across, shares.down, 0.0, 0.0], ..Default::default() };
        self.note(Kernel::Shrink, rect, out.at(), &[from.at()], settings);
        out
    }

    fn shrink_mask(&self, from: &Mask, rect: Rect, shares: Shares, depth: Depth) -> Pixels<0> {
        let out = Pixels { buffer: self.buffer(rect.area() as u64 * 4), rect };
        let codes = [kept(depth) as u32, 0, 0, 0];
        let settings = Settings { covers: from.rect, codes, u: [shares.across, shares.down, 0.0, 0.0], ..Default::default() };
        self.note(Kernel::ShrinkMask, rect, out.at(), &[from.at()], settings);
        out
    }

    fn read(&self, onto: &mut Picture, view: &Pixels<0>) {
        // Which of the two depths it was kept in shows in its size.
        let depth = if view.buffer.bytes == view.rect.area() as u64 * 16 { Depth::F32 } else { Depth::U16 };
        let settings = Settings { codes: [depth as u32, 1, 0, 0], ..Default::default() };
        self.note(Kernel::Decode, onto.rect.and(view.rect), onto.at(), &[view.at()], settings);
    }

    fn read_mask(&self, onto: &mut Mask, view: &Pixels<0>) {
        self.note(Kernel::CopyMask, onto.rect.and(view.rect), onto.at(), &[view.at()], Settings::default());
    }

    fn resample(&self, onto: &mut Picture, from: &Picture, job: &Job, float: bool) {
        self.note(Kernel::Resample, job.rect, onto.at(), &[from.at()], job_settings(job, from.rect, f32::from(u8::from(float))));
    }

    fn resample_mask(&self, onto: &mut Mask, from: &Mask, job: &Job, outside: f32) {
        self.note(Kernel::ResampleMask, job.rect, onto.at(), &[from.at()], job_settings(job, from.rect, outside));
    }

    fn keep(&self, picture: Picture, depth: Depth) -> Pixels<0> {
        let kept = kept(depth);
        let out = Pixels { buffer: self.buffer((picture.rect.area() * 4 * kept.sample_bytes()) as u64), rect: picture.rect };
        let settings = Settings { codes: [kept as u32, 0, 0, 0], ..Default::default() };
        self.note(Kernel::Keep, picture.rect, out.at(), &[picture.at()], settings);
        out
    }

    fn keep_mask(&self, mask: Mask) -> Pixels<0> {
        Pixels { buffer: mask.buffer, rect: mask.rect }
    }

    fn run(&self, op: &Op, input: &Picture, level: u8, float: bool) -> Picture {
        if let Op::BoxBlur { radius } = *op {
            return self.blur([Kernel::Sums, Kernel::Blur], input, radius, level);
        }
        let out = self.pixels(input.rect);
        let (kernel, mut settings) = match (op_codes(op), *op) {
            (None, Op::ClampAlpha { low, high }) => (Kernel::LimitAlpha, Settings { u: [low, high, 0.0, 0.0], ..Default::default() }),
            (settings, _) => (Kernel::Tone, settings.expect("the others have codes")),
        };
        settings.codes[1] = u32::from(float);
        self.note(kernel, input.rect, out.at(), &[input.at()], settings);
        out
    }

    fn run_on_mask(&self, op: &Op, mask: &Mask, level: u8) -> Mask {
        if let Op::BoxBlur { radius } = *op {
            return self.blur([Kernel::SumsMask, Kernel::BlurMask], mask, radius, level);
        }
        let out = self.pixels(mask.rect);
        let settings = op_codes(op).expect("alpha is not clamped on masks");
        self.note(Kernel::ToneMask, mask.rect, out.at(), &[mask.at()], settings);
        out
    }

    fn brightness(&self, of: &Picture, rect: Rect, band: Band) -> Mask {
        self.follow(Kernel::Brightness, of, rect, numbers(band.numbers()))
    }

    fn hue(&self, of: &Picture, rect: Rect, center: f32, width: f32, softness: f32) -> Mask {
        self.follow(Kernel::NearHue, of, rect, [center, width, softness, 0.0])
    }

    fn detail(&self, of: &Picture, rect: Rect, radius: u32, level: u8, band: Band) -> Mask {
        let grey = self.follow(Kernel::Grey, of, rect, [0.0; 4]);
        let mean = self.blur([Kernel::SumsMask, Kernel::BlurMask], &grey, radius, level);
        self.note(Kernel::Detail, rect, grey.at(), &[mean.at()], Settings { u: numbers(band.numbers()), ..Default::default() });
        grey
    }

    fn combine(&self, mask: &mut Mask, shape: &Mask, combine: Combine, invert: bool) {
        let u = if invert { [-1.0, 1.0, 0.0, 0.0] } else { [1.0, 0.0, 0.0, 0.0] };
        let settings = Settings { codes: [combine as u32, 0, 0, 0], u, ..Default::default() };
        self.note(Kernel::Combine, mask.rect, mask.at(), &[shape.at()], settings);
    }

    fn join(&self, style: &Style, onto: &mut Picture, own: &Picture, mask: Option<&Mask>) {
        let (way, factors) = match style.way() {
            Way::Show => (0, None),
            Way::Cover => (1, None),
            Way::Fade => (2, None),
            Way::Blend => (3, None),
            Way::Combine(factors) => (4, Some(factors)),
            Way::Adjust => (5, None),
            Way::TintByAlpha => (6, None),
            Way::Tint => (7, None),
        };
        let flags = [mask.is_some(), style.dissolves(), style.has_alpha(), style.on_solid()];
        let flags = flags.iter().rev().fold(0, |all, flag| all << 1 | u32::from(*flag));
        let how = style.how;
        assert!(how.blend_if.len() <= MAX_RANGES, "at most {MAX_RANGES} blend ranges");
        let mut ranges = [[0.0; 4]; 2 * MAX_RANGES];
        for (range, to) in how.blend_if.iter().zip(ranges.as_chunks_mut::<2>().0) {
            let c = weights(range.channel);
            *to = [[c.x, c.y, c.z, if range.of == Input::Own { 1.0 } else { 0.0 }], numbers(range.band.numbers())];
        }
        let settings = Settings {
            codes: [way, how.blend as u32, flags, how.blend_if.len() as u32],
            id: how.id,
            u: [how.opacity, blend::most(style.float), 0.0, 0.0],
            v: factors.map_or([0.0; 4], numbers),
            w: numbers(style.most()),
            ..Default::default()
        };
        let inputs = [Some(own.at()), mask.map(Pixels::at)];
        let inputs: Vec<_> = inputs.into_iter().flatten().collect();
        self.note_with(Kernel::Join, onto.rect, onto.at(), &inputs, settings, ranges);
    }

    fn finish(&self, depth: Depth, done: &Picture, tile: Rect, out: &mut [u8]) -> Result<(), Lost> {
        let samples = self.buffer(PlaneId::Pixels(0).tile_bytes(depth) as u64);
        let settings = Settings { covers: done.rect, codes: [depth as u32, 0, 0, 0], ..Default::default() };
        self.note(Kernel::Encode, tile, (&samples, lies(tile)), &[done.at()], settings);
        self.fetch(&samples, out)
    }
}

/// The first `bytes` of a buffer, or a pixel's worth: WGSL refuses less, though a mask of one value has
/// only 4.
fn bind(binding: u32, buffer: &wgpu::Buffer, bytes: u64) -> wgpu::BindGroupEntry<'_> {
    let part = wgpu::BufferBinding { buffer, offset: 0, size: wgpu::BufferSize::new(bytes.max(16)) };
    wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::Buffer(part) }
}

/// How smaller copies are kept.
fn kept(depth: Depth) -> Depth {
    if depth == Depth::F32 { Depth::F32 } else { Depth::U16 }
}
