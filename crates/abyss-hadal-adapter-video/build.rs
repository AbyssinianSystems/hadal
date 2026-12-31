// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Finds the FFmpeg that `scripts/build-ffmpeg` made, declares its functions for Rust and links it.
//!
//! Without it the crate still builds, as a program that says so and stops: most work on Hadal does not
//! need the video engine. `HADAL_REQUIRE_FFMPEG=1` makes that an error (CI sets it).

use std::env;
use std::path::{Path, PathBuf};

const LIBRARIES: [&str; 6] = ["avformat", "avcodec", "swscale", "swresample", "avutil", "x264"];

fn main() {
    println!("cargo::rustc-check-cfg=cfg(ffmpeg)");
    // `scripts/build-ffmpeg` touches this file when it is done.
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/ffmpeg.h");
    println!("cargo::rerun-if-env-changed=HADAL_FFMPEG");
    println!("cargo::rerun-if-env-changed=HADAL_REQUIRE_FFMPEG");
    let default = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/engines/ffmpeg");
    let home = env::var_os("HADAL_FFMPEG").map_or(default, PathBuf::from);
    if !home.join("built").exists() {
        if env::var("HADAL_REQUIRE_FFMPEG").is_ok_and(|v| v == "1") {
            panic!("there is no FFmpeg in {}: run scripts/build-ffmpeg", home.display());
        }
        println!("cargo::warning=built without the video engine; scripts/build-ffmpeg gets it");
        return;
    }
    println!("cargo::rerun-if-changed={}", home.join("built").display());
    println!("cargo::rustc-cfg=ffmpeg");

    let include = home.join("include");
    bindgen::Builder::default()
        .header("src/ffmpeg.h")
        .clang_arg(format!("-I{}", include.display()))
        .allowlist_function("(av|avcodec|avformat|avio|sws|swr)_.*")
        .allowlist_var("(AV|FF|SWS|LIBAV).*|NO_TIME|END_OF_FILE|TRY_AGAIN|NOT_ALLOWED|IO_FAILED|NO_SPACE")
        .allowlist_type("SwsFlags|AVColor.*|AVCodecConfig|AVPacketSideDataType")
        // They take a `va_list`, which has no stable form in Rust.
        .blocklist_function(".*(vlog|log_format_line2?|log_default_callback|log_set_callback|vasprintf|vbprintf)")
        .prepend_enum_name(false)
        .layout_tests(false)
        .generate_comments(false)
        .generate()
        .expect("declare FFmpeg's functions")
        .write_to_file(PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets it")).join("ffmpeg.rs"))
        .expect("write the declarations");

    println!("cargo::rustc-link-search=native={}", home.join("lib").display());
    for name in LIBRARIES {
        // With Visual Studio's compiler their names differ from one library to the next.
        let names = [format!("lib{name}.a"), format!("{name}.lib"), format!("lib{name}.lib")];
        let file = names.into_iter().find(|f| home.join("lib").join(f).exists());
        let file = file.unwrap_or_else(|| panic!("{name} is missing from {}", home.join("lib").display()));
        println!("cargo::rustc-link-lib=static:+verbatim={file}");
    }
    let system: &[&str] = match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => &["bcrypt", "ole32", "user32"],
        _ => &["m", "pthread"],
    };
    system.iter().for_each(|name| println!("cargo::rustc-link-lib={name}"));
}
