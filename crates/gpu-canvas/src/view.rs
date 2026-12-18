// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the image sits on screen.

/// A view onto an image. Screen units are whatever the caller uses consistently (logical or
/// physical pixels); the renderer works in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Image pixel at the centre of the viewport.
    pub center: [f64; 2],
    /// Screen pixels per image pixel.
    pub zoom: f64,
    /// Viewport size in screen pixels.
    pub size: [f64; 2],
}

impl View {
    /// Zoom that fits the whole image with a small margin.
    pub fn fit_zoom(image: [f64; 2], size: [f64; 2]) -> f64 {
        ((size[0] / image[0]).min(size[1] / image[1]) * 0.95).max(f64::MIN_POSITIVE)
    }

    pub fn fit(image: [f64; 2], size: [f64; 2]) -> View {
        View { center: [image[0] / 2.0, image[1] / 2.0], zoom: View::fit_zoom(image, size), size }
    }

    pub fn screen_to_image(&self, p: [f64; 2]) -> [f64; 2] {
        [self.center[0] + (p[0] - self.size[0] / 2.0) / self.zoom, self.center[1] + (p[1] - self.size[1] / 2.0) / self.zoom]
    }

    pub fn image_to_screen(&self, p: [f64; 2]) -> [f64; 2] {
        [(p[0] - self.center[0]) * self.zoom + self.size[0] / 2.0, (p[1] - self.center[1]) * self.zoom + self.size[1] / 2.0]
    }

    /// Zooms to `zoom`, keeping the image point under `anchor` (screen) fixed.
    pub fn zoom_to(&mut self, zoom: f64, anchor: [f64; 2]) {
        let before = self.screen_to_image(anchor);
        self.zoom = zoom;
        let after = self.screen_to_image(anchor);
        self.center[0] += before[0] - after[0];
        self.center[1] += before[1] - after[1];
    }

    /// Moves the image by a screen-space delta.
    pub fn pan_screen(&mut self, dx: f64, dy: f64) {
        self.center[0] -= dx / self.zoom;
        self.center[1] -= dy / self.zoom;
    }

    /// The same view in another unit, e.g. logical to physical pixels.
    pub fn scaled(&self, factor: f64) -> View {
        View { center: self.center, zoom: self.zoom * factor, size: [self.size[0] * factor, self.size[1] * factor] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keeps_anchor_fixed_and_round_trips() {
        let mut v = View { center: [5000.0, 5000.0], zoom: 0.5, size: [1000.0, 800.0] };
        let anchor = [100.0, 700.0];
        let before = v.screen_to_image(anchor);
        v.zoom_to(1.0, anchor);
        let after = v.screen_to_image(anchor);
        assert!((before[0] - after[0]).abs() < 1e-9 && (before[1] - after[1]).abs() < 1e-9);
        let p = [123.0, 456.0];
        let q = v.image_to_screen(v.screen_to_image(p));
        assert!((p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9);
    }
}
