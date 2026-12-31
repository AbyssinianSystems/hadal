// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The adapter's pixel memory budget, so files opened at once cannot add up to more than the
//! manifest's memory limit: hitting that limit aborts the process and every open image with it.

use abyss_hadal_port_image::{Channels, Depth, MAX_PIXEL_BYTES, MAX_PIXELS};
use port_harness::PortError;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Budget(Arc<Mutex<u64>>);

/// Zeroed pixels that count against the budget until dropped.
pub struct Pixels {
    pub bytes: Vec<u8>,
    budget: Budget,
}

impl Budget {
    fn used(&self) -> std::sync::MutexGuard<'_, u64> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The bytes of a whole image, if they could fit a budget with nothing in it.
    pub fn check(width: u32, height: u32, depth: Depth, channels: Channels) -> Result<u64, PortError> {
        if width == 0 || height == 0 {
            return Err(PortError::EngineError(format!("empty image ({width} x {height})")));
        }
        let pixels = u64::from(width) * u64::from(height);
        let mp = pixels as f64 / 1e6;
        if pixels > MAX_PIXELS {
            let max = MAX_PIXELS / 1_000_000;
            return Err(PortError::ResourceLimit(format!("image too large: {width} x {height} is {mp:.0} MP; the limit is {max} MP")));
        }
        let bytes = pixels * (channels.count() * depth.sample_bytes()) as u64;
        fits(width, height, bytes, 0)?;
        Ok(bytes)
    }

    /// A buffer for a whole image. The size comes from an untrusted header, so every limit is
    /// checked before anything is allocated.
    pub fn alloc(&self, width: u32, height: u32, depth: Depth, channels: Channels) -> Result<Pixels, PortError> {
        let bytes = Budget::check(width, height, depth, channels)?;
        let mut used = self.used();
        fits(width, height, bytes, *used)?;
        let mut buf = Vec::new();
        buf.try_reserve_exact(bytes as usize).map_err(|e| PortError::ResourceLimit(format!("no memory for {width} x {height}: {e}")))?;
        buf.resize(bytes as usize, 0);
        *used += bytes;
        Ok(Pixels { bytes: buf, budget: self.clone() })
    }
}

fn fits(width: u32, height: u32, bytes: u64, used: u64) -> Result<(), PortError> {
    if used + bytes <= MAX_PIXEL_BYTES {
        return Ok(());
    }
    let mib = |b: u64| b >> 20;
    Err(PortError::ResourceLimit(format!(
        "image too large: {width} x {height} needs {} MiB of pixels; {} of {} MiB are free",
        mib(bytes),
        mib(MAX_PIXEL_BYTES - used),
        mib(MAX_PIXEL_BYTES)
    )))
}

impl Drop for Pixels {
    fn drop(&mut self) {
        // `alloc` counted the full length, and nothing resizes the buffer.
        *self.budget.used() -= self.bytes.len() as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_hold_across_images_and_come_back_on_drop() {
        let b = Budget::default();
        let too_big = |r: Result<Pixels, PortError>| matches!(r, Err(PortError::ResourceLimit(_)));
        assert!(too_big(b.alloc(20_000, 20_000, Depth::U8, Channels::Gray)), "over the pixel limit");
        assert!(too_big(b.alloc(10_000, 10_000, Depth::F32, Channels::Rgba)), "over the byte limit");
        assert!(matches!(b.alloc(0, 5, Depth::U8, Channels::Gray), Err(PortError::EngineError(_))));
        let one = b.alloc(100, 100, Depth::U16, Channels::Rgb).unwrap();
        assert_eq!((one.bytes.len(), *b.used()), (60_000, 60_000));
        *b.used() = MAX_PIXEL_BYTES;
        assert!(too_big(b.alloc(1, 1, Depth::U8, Channels::Gray)), "the budget is shared");
        *b.used() = 60_000;
        drop(one);
        assert_eq!(*b.used(), 0);
    }
}
