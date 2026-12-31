// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pen input for a window whose toolkit has none to give.
//!
//! [`listen`] reads the pen from the operating system, beside the window's own event loop, and hands on
//! every [`Event`] of a pen that touches down inside a [`Region`]. The toolkit does not hear of that pen
//! until it lifts. A pen anywhere else reaches the toolkit as before.
//!
//! What an operating system does is behind [`listen`], so that a reader can be added or replaced
//! without a change to its callers. There is one for Windows. Elsewhere the answer is
//! [`Unavailable::System`].

#[cfg(windows)]
mod windows;

#[cfg(all(windows, feature = "inject"))]
pub use windows::inject;

use raw_window_handle::HasWindowHandle;
use std::sync::{Arc, Mutex};

/// Which end of the pen is down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum End {
    #[default]
    Tip,
    Eraser,
}

/// The pen at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// In physical pixels from the top left of the window's content, with fractions.
    pub at: [f64; 2],
    /// 0 to 1. 1 from a pen that cannot tell.
    pub pressure: f32,
    /// 0 for an upright pen, 1 for a flat one.
    pub tilt: f32,
    /// Where the pen leans, in turns from 0 to 1: 0 to the right, a quarter down.
    pub tilt_direction: f32,
    /// The pen turned clockwise around its own axis, in turns from 0 to 1.
    pub rotation: f32,
    /// In milliseconds, from any start.
    pub time: f64,
    pub end: End,
}

/// What a pen did that touched down in the region. One pen at a time: `Down`, any number of `Move`, then
/// `Up` or `Lost`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Down(Sample),
    Move(Sample),
    Up(Sample),
    /// The system took the pen away. Its `Up` never comes.
    Lost,
}

/// Where a pen is read. Share it with the reader and change it at any time: it counts when a pen touches
/// down. A pen that is down already stays with the reader, also outside.
#[derive(Debug, Default)]
pub struct Region(Mutex<Option<[f64; 4]>>);

impl Region {
    /// Left, top, right and bottom in physical pixels of the window's content. `None` leaves every pen to
    /// the toolkit.
    pub fn set(&self, edges: Option<[f64; 4]>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = edges;
    }

    pub fn contains(&self, [x, y]: [f64; 2]) -> bool {
        let edges = *self.0.lock().unwrap_or_else(|e| e.into_inner());
        edges.is_some_and(|[left, top, right, bottom]| x >= left && x < right && y >= top && y < bottom)
    }
}

/// Why there is no pen input.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unavailable {
    #[error("pen input is not available on this system yet")]
    System,
    #[error("the system refused pen input: {0}")]
    Refused(String),
}

/// Reads pens on `window` for as long as it is open. Call it on the thread that runs the window's events.
///
/// `sink` is called on that thread, in the middle of its events, with everything the system has gathered
/// since the last call, oldest first. It should pass the events on and return.
pub fn listen(
    window: &(impl HasWindowHandle + ?Sized),
    region: Arc<Region>,
    sink: impl Fn(Vec<Event>) + 'static,
) -> Result<(), Unavailable> {
    #[cfg(windows)]
    return windows::listen(window, region, Box::new(sink));
    #[cfg(not(windows))]
    {
        let _ = (window, region, sink);
        Err(Unavailable::System)
    }
}

/// How far a pen leans and where to, from its angles to the right and down in degrees.
#[cfg_attr(not(windows), allow(dead_code))]
fn lean(right: f64, down: f64) -> (f32, f32) {
    let (x, y) = (right.to_radians().tan(), down.to_radians().tan());
    let tilt = x.hypot(y).atan() / std::f64::consts::FRAC_PI_2;
    // `as f32` can round up to a whole turn, which is none.
    let direction = (y.atan2(x) / std::f64::consts::TAU).rem_euclid(1.0) as f32;
    (tilt.clamp(0.0, 1.0) as f32, if direction < 1.0 { direction } else { 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_holds_its_top_left_edge_and_nothing_until_it_is_set() {
        let r = Region::default();
        assert!(!r.contains([0.0, 0.0]));
        r.set(Some([10.0, 20.0, 30.0, 40.0]));
        assert!(r.contains([10.0, 20.0]) && r.contains([29.9, 39.9]));
        assert!(!r.contains([30.0, 25.0]) && !r.contains([15.0, 40.0]) && !r.contains([9.9, 25.0]));
        r.set(None);
        assert!(!r.contains([15.0, 25.0]));
    }

    #[test]
    fn two_angles_make_a_lean_and_a_direction() {
        let near = |(tilt, direction): (f32, f32), t: f32, d: f32| {
            assert!((tilt - t).abs() < 1e-3 && (direction - d).abs() < 1e-3, "{tilt} {direction}, not {t} {d}");
        };
        near(lean(0.0, 0.0), 0.0, 0.0);
        near(lean(45.0, 0.0), 0.5, 0.0);
        near(lean(0.0, 45.0), 0.5, 0.25);
        near(lean(-45.0, 0.0), 0.5, 0.5);
        near(lean(0.0, -45.0), 0.5, 0.75);
        near(lean(45.0, 45.0), 0.608, 0.125);
        near(lean(90.0, 0.0), 1.0, 0.0);
        near(lean(90.0, -90.0), 1.0, 0.875);
        for right in -90..=90 {
            for down in -90..=90 {
                let (t, d) = lean(right.into(), down.into());
                assert!((0.0..=1.0).contains(&t) && (0.0..1.0).contains(&d), "{right} {down}: {t} {d}");
            }
        }
    }
}
