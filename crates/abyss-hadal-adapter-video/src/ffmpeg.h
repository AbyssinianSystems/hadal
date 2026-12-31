// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

// What the adapter uses of FFmpeg. build.rs turns it into Rust declarations.
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/display.h>
#include <libavutil/imgutils.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>

// Macros that bindgen cannot read.
static const int64_t NO_TIME = AV_NOPTS_VALUE;
static const int END_OF_FILE = AVERROR_EOF;
static const int TRY_AGAIN = AVERROR(EAGAIN);
static const int NOT_ALLOWED = AVERROR(EPERM);
static const int IO_FAILED = AVERROR(EIO);
static const int NO_SPACE = AVERROR(ENOSPC);
