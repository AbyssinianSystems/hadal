// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The video port (`docs/design-video-port.md`) on FFmpeg's libraries (ADR-067). FFmpeg reads and writes
//! files and codecs. What is on the timeline, how it is mixed and when it is made ready is decided here.
//!
//! - `media`: files and their packets. `pictures` and `sound`: the exact picture or sample at a moment.
//! - `readers`: the open decoders. `scene`: the timeline. `draw`: scaling and colours. `export`: MP4 files.
//! - `engine`: the port's requests.
//!
//! Built without FFmpeg (see `build.rs`) there is no engine, and the program says so and stops.

#[cfg(ffmpeg)]
mod draw;
#[cfg(ffmpeg)]
mod engine;
#[cfg(ffmpeg)]
mod export;
#[cfg(ffmpeg)]
mod media;
#[cfg(ffmpeg)]
mod pictures;
#[cfg(ffmpeg)]
mod readers;
#[cfg(ffmpeg)]
mod scene;
#[cfg(ffmpeg)]
mod sound;
#[cfg(ffmpeg)]
mod sys;

#[cfg(ffmpeg)]
pub use engine::VideoEngine;

#[cfg(not(ffmpeg))]
use {abyss_hadal_port_video as _, port_harness as _};

/// The shipped manifest, the one with debug operations, and the one that reports port major 2.
pub const MANIFEST: &[u8] = include_bytes!("../video.toml");
pub const MANIFEST_DEBUG: &[u8] = include_bytes!("../video-debug.toml");
pub const MANIFEST_FAKE_MAJOR: &[u8] = include_bytes!("../video-fake-major.toml");

/// Runs the adapter.
pub fn main() -> std::process::ExitCode {
    #[cfg(ffmpeg)]
    return port_harness::adapter::adapter_main_checked::<abyss_hadal_port_video::VideoPort, _>(VideoEngine::from_args);
    #[cfg(not(ffmpeg))]
    {
        eprintln!("hadal-adapter-video was built without FFmpeg: run scripts/build-ffmpeg and build it again");
        std::process::ExitCode::FAILURE
    }
}
