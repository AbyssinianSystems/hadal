// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Writes a timeline as an MP4 file.
#![allow(unsafe_code)]

use crate::draw::Canvas;
use crate::media::{Codec, Frame, Io, Packet, Stop, check, engine};
use crate::scene::{Scene, Tools};
use crate::sound::Stereo;
use crate::sys::*;
use abyss_hadal_port_video::{ExportSpec, Rate};
use port_harness::PortError;
use std::ffi::{CStr, c_int};
use std::fs::File;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;

/// An H.264 encoder that FFmpeg may have been built with, and its settings.
struct Encoder {
    name: &'static CStr,
    settings: &'static [(&'static CStr, &'static CStr)],
}

/// The first of these that is there is used. This list, and the build in `scripts/build-ffmpeg`, are all
/// that knows which encoder it is. x264 is a suggestion of ADR-067 that is not confirmed.
const H264: &[Encoder] =
    &[Encoder { name: c"libx264", settings: &[(c"preset", c"veryfast")] }, Encoder { name: c"libopenh264", settings: &[] }];

/// Sample rates AAC has. Others are exported at 48,000.
const AAC_RATES: [u32; 12] = [96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000];

fn h264() -> Option<(&'static Encoder, *const AVCodec)> {
    // SAFETY: looks a name up.
    H264.iter().map(|e| (e, unsafe { avcodec_find_encoder_by_name(e.name.as_ptr()) })).find(|(_, c)| !c.is_null())
}

pub fn has_h264() -> bool {
    h264().is_some()
}

struct Output {
    fmt: *mut AVFormatContext,
    io: Io,
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: made in `new` and freed once, before `io`.
        unsafe { avformat_free_context(self.fmt) }
    }
}

struct Stream {
    enc: Codec,
    index: c_int,
    /// A tick of the encoder.
    tick: AVRational,
}

impl Output {
    fn new(file: File) -> Result<Output, PortError> {
        let io = Io::new(Arc::new(file), true)?;
        let mut fmt = null_mut();
        // SAFETY: it fills `fmt` or fails.
        check(unsafe { avformat_alloc_output_context2(&mut fmt, null_mut(), c"mp4".as_ptr(), null_mut()) }, "the file format")?;
        // SAFETY: it is ours, and `io` goes after it.
        unsafe {
            (*fmt).pb = io.ctx;
            (*fmt).flags |= AVFMT_FLAG_CUSTOM_IO as c_int;
        }
        Ok(Output { fmt, io })
    }

    /// Starts an encoder that `set` has filled in, with a track of its own.
    fn add(
        &mut self,
        codec: *const AVCodec,
        settings: &[(&CStr, &CStr)],
        tick: AVRational,
        set: impl FnOnce(&mut AVCodecContext),
    ) -> Result<Stream, PortError> {
        // SAFETY: the codec exists, the context is owned by `Codec`, and the stream by the format context.
        unsafe {
            let enc = Codec(avcodec_alloc_context3(codec));
            if enc.0.is_null() {
                return Err(PortError::ResourceLimit("no memory for an encoder".into()));
            }
            let c = &mut *enc.0;
            c.time_base = tick;
            c.flags |= AV_CODEC_FLAG_GLOBAL_HEADER as c_int;
            set(c);
            for (name, value) in settings {
                check(av_opt_set((*enc.0).priv_data, name.as_ptr(), value.as_ptr(), 0), "a setting of the encoder")?;
            }
            check(avcodec_open2(enc.0, codec, null_mut()), "the encoder does not start")?;
            let s = avformat_new_stream(self.fmt, null_mut());
            if s.is_null() {
                return Err(PortError::ResourceLimit("no memory for a track".into()));
            }
            (*s).time_base = tick;
            check(avcodec_parameters_from_context((*s).codecpar, enc.0), "the encoder")?;
            Ok(Stream { enc, index: (*s).index, tick })
        }
    }

    fn failed(&self, code: c_int, what: &str) -> Result<(), PortError> {
        match self.io.error() {
            // What the system says is of more use than FFmpeg's number for it.
            Some(why) => Err(engine(format!("{what}: {why}"))),
            None => check(code, what).map(drop),
        }
    }

    /// Gives the encoder a frame, or tells it that there are no more, and writes what comes out.
    fn put(&mut self, s: &Stream, frame: Option<&Frame>, packet: &Packet) -> Result<(), PortError> {
        // SAFETY: all of them are open and valid. The muxer takes over what is in the packet.
        unsafe {
            check(avcodec_send_frame(s.enc.0, frame.map_or(null_mut(), |f| f.0)), "encoding")?;
            loop {
                let code = avcodec_receive_packet(s.enc.0, packet.0);
                if code == TRY_AGAIN || code == END_OF_FILE {
                    return Ok(());
                }
                check(code, "encoding")?;
                (*packet.0).stream_index = s.index;
                // x264 names no length for a picture. Without one the file would end before its last picture.
                if (*packet.0).duration == 0 {
                    (*packet.0).duration = 1;
                }
                av_packet_rescale_ts(packet.0, s.tick, (**(*self.fmt).streams.add(s.index as usize)).time_base);
                self.failed(av_interleaved_write_frame(self.fmt, packet.0), "writing the file")?;
            }
        }
    }
}

fn ratio(num: u32, den: u32) -> AVRational {
    AVRational { num: num as c_int, den: den as c_int }
}

/// Pictures that are drawn before the encoder takes them.
const DRAWN: usize = 3;

struct SetOnDrop<'a>(&'a AtomicBool);
impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Writes frame by frame. `progress` hears how many are done. Returns the size of the file.
pub fn export(scene: &Scene, tools: &Tools, spec: &ExportSpec, file: File, progress: impl Fn(u64), stop: Stop) -> Result<u64, PortError> {
    let t = &scene.timeline;
    let mut out = Output::new(file)?;
    let video = match spec.video {
        None => None,
        Some((_, bits)) => {
            let (encoder, codec) = h264().ok_or_else(|| PortError::Unsupported("H.264 export".into()))?;
            let Rate { num, den } = t.rate;
            Some(out.add(codec, encoder.settings, ratio(den, num), |c| {
                (c.width, c.height) = (t.width as c_int, t.height as c_int);
                c.pix_fmt = AV_PIX_FMT_YUV420P;
                c.framerate = ratio(num, den);
                c.sample_aspect_ratio = ratio(1, 1);
                c.bit_rate = bits.into();
                // A key picture every two seconds, so that jumping in the file stays quick.
                c.gop_size = (2 * num).div_ceil(den) as c_int;
                (c.color_primaries, c.color_trc, c.colorspace) = (AVCOL_PRI_BT709, AVCOL_TRC_BT709, AVCOL_SPC_BT709);
                c.color_range = AVCOL_RANGE_MPEG;
                c.chroma_sample_location = AVCHROMA_LOC_LEFT;
            })?)
        }
    };
    let rate = if AAC_RATES.contains(&t.sample_rate) { t.sample_rate } else { 48_000 };
    let sound = match spec.sound {
        None => None,
        Some((_, bits)) => {
            // SAFETY: looks a constant up.
            let codec = unsafe { avcodec_find_encoder(AV_CODEC_ID_AAC) };
            if codec.is_null() {
                return Err(PortError::Unsupported("AAC export".into()));
            }
            Some(out.add(codec, &[], ratio(1, rate), |c| {
                c.sample_rate = rate as c_int;
                c.sample_fmt = AV_SAMPLE_FMT_FLTP;
                c.bit_rate = bits.into();
                // SAFETY: fills in a layout that needs no memory of its own.
                unsafe { av_channel_layout_default(&mut c.ch_layout, 2) };
            })?)
        }
    };
    // SAFETY: the context has its tracks and its file.
    let code = unsafe { avformat_write_header(out.fmt, null_mut()) };
    out.failed(code, "writing the file")?;

    let packet = Packet::new()?;
    // The same timeline with the samples the encoder takes.
    let heard = Scene {
        id: scene.id,
        timeline: abyss_hadal_port_video::Timeline { sample_rate: rate, ..t.clone() },
        media: scene.media.clone(),
        gone: Default::default(),
    };
    let mut mixed: Vec<Stereo> = vec![];
    let mut written = 0;
    let begin = heard.timeline.first_sample(spec.first);
    let ended = AtomicBool::new(false);
    let draw = |i| {
        let (canvas, _) = scene.draw(tools, spec.first + i, 0, &|| ended.load(Ordering::Relaxed))?;
        let mut f = picture(&canvas)?;
        tools.scalers.encode(&canvas, &mut f)?;
        Ok(f)
    };
    // One thread draws the next pictures while this one encodes.
    let (to_encode, drawn) = sync_channel::<Result<Frame, PortError>>(DRAWN);
    std::thread::scope(|threads| {
        if video.is_some() {
            let each = || (0..spec.frames).map(&draw).try_for_each(|f| to_encode.send(f));
            // It ends when nobody takes the pictures any more.
            let run = move || drop(each());
            std::thread::Builder::new()
                .name("video-export".into())
                .spawn_scoped(threads, run)
                .map_err(|e| engine(format!("a thread: {e}")))?;
        }
        let drawn = drawn;
        let _end = SetOnDrop(&ended);
        for i in 0..spec.frames {
            if stop() {
                return Err(PortError::Cancelled);
            }
            let frame = spec.first + i;
            if let Some(s) = &video {
                let f = drawn.recv().map_err(|_| engine("the pictures stopped"))??;
                // SAFETY: the frame is ours alone.
                unsafe { (*f.0).pts = i as i64 };
                out.put(s, Some(&f), &packet)?;
            }
            if let Some(s) = &sound {
                let (mut from, to) = (heard.timeline.first_sample(frame), heard.timeline.first_sample(frame + 1));
                // SAFETY: the encoder is open.
                let size = unsafe { (*s.enc.0).frame_size }.max(1) as usize;
                // At a frame rate below one there are more in a frame than fit in memory at once.
                while from < to || i + 1 == spec.frames && !mixed.is_empty() {
                    let count = (to - from).min(1 << 16);
                    mixed.extend(heard.mix(tools, from, count as usize, stop)?);
                    from += count;
                    let last = i + 1 == spec.frames && from == to;
                    let mut done = 0;
                    while mixed.len() - done >= size || last && done < mixed.len() {
                        let part = &mixed[done..mixed.len().min(done + size)];
                        out.put(s, Some(&samples(part, rate, written)?), &packet)?;
                        written += part.len() as i64;
                        done += part.len();
                    }
                    mixed.drain(..done);
                }
            }
            progress(i + 1);
        }
        Ok(())
    })?;
    debug_assert!(sound.is_none() || written as u64 == heard.timeline.first_sample(spec.first + spec.frames) - begin);
    for s in video.iter().chain(&sound) {
        out.put(s, None, &packet)?;
    }
    // SAFETY: the header was written, and every encoder is empty.
    let code = unsafe { av_write_trailer(out.fmt) };
    out.failed(code, "finishing the file")?;
    // SAFETY: the file is still open.
    unsafe { avio_flush(out.io.ctx) };
    out.failed(0, "finishing the file")?;
    Ok(out.io.len())
}

/// An empty picture for the encoder.
fn picture(canvas: &Canvas) -> Result<Frame, PortError> {
    let frame = Frame::new()?;
    // SAFETY: the frame is ours alone.
    unsafe {
        let f = &mut *frame.0;
        (f.width, f.height, f.format) = (canvas.width as c_int, canvas.height as c_int, AV_PIX_FMT_YUV420P as c_int);
        (f.color_primaries, f.color_trc, f.colorspace) = (AVCOL_PRI_BT709, AVCOL_TRC_BT709, AVCOL_SPC_BT709);
        f.color_range = AVCOL_RANGE_MPEG;
        check(av_frame_get_buffer(frame.0, 0), "memory for a picture")?;
    }
    Ok(frame)
}

fn samples(from: &[Stereo], rate: u32, at: i64) -> Result<Frame, PortError> {
    let frame = Frame::new()?;
    // SAFETY: the frame is ours alone, and each of its two planes holds `nb_samples` floats.
    unsafe {
        let f = &mut *frame.0;
        (f.format, f.nb_samples, f.sample_rate, f.pts) = (AV_SAMPLE_FMT_FLTP as c_int, from.len() as c_int, rate as c_int, at);
        av_channel_layout_default(&mut f.ch_layout, 2);
        check(av_frame_get_buffer(frame.0, 0), "memory for sound")?;
        for side in 0..2 {
            let to = std::slice::from_raw_parts_mut(f.data[side].cast::<f32>(), from.len());
            // Louder than full scale, a player would clip it anyway, and the encoder does worse.
            to.iter_mut().zip(from).for_each(|(to, s)| *to = s[side].clamp(-1.0, 1.0));
        }
    }
    Ok(frame)
}
