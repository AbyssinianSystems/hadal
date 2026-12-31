// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! FFmpeg's functions, as `build.rs` declares them.
#![allow(unsafe_code, nonstandard_style, dead_code, unnecessary_transmutes, clippy::all, clippy::undocumented_unsafe_blocks)]

include!(concat!(env!("OUT_DIR"), "/ffmpeg.rs"));
