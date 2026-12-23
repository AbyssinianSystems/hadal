// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rectangles of canvas pixels, and the pixels in them.

use crate::TILE;

/// A premultiplied pixel.
pub(crate) type Px = [f32; 4];

/// Canvas pixels from (x0, y0) up to, not including, (x1, y1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Rect {
    pub const fn new(x0: u32, y0: u32, x1: u32, y1: u32) -> Rect {
        Rect { x0, y0, x1, y1 }
    }

    pub const fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub(crate) fn width(&self) -> usize {
        (self.x1 - self.x0) as usize
    }

    pub(crate) fn height(&self) -> usize {
        (self.y1 - self.y0) as usize
    }

    pub(crate) fn area(&self) -> usize {
        self.width() * self.height()
    }

    /// Larger by `by` on every side, but not past `bounds`.
    pub(crate) fn grow(&self, by: u32, bounds: Rect) -> Rect {
        let (x0, y0) = (self.x0.saturating_sub(by), self.y0.saturating_sub(by));
        Rect::new(x0, y0, self.x1.saturating_add(by), self.y1.saturating_add(by)).and(bounds)
    }

    /// What both cover. May be empty.
    pub(crate) fn and(&self, other: Rect) -> Rect {
        Rect::new(self.x0.max(other.x0), self.y0.max(other.y0), self.x1.min(other.x1), self.y1.min(other.y1))
    }

    /// The smallest that covers both.
    pub(crate) fn hull(&self, other: Rect) -> Rect {
        Rect::new(self.x0.min(other.x0), self.y0.min(other.y0), self.x1.max(other.x1), self.y1.max(other.y1))
    }

    /// The canvas tiles it touches, by position.
    pub(crate) fn tiles(self) -> impl Iterator<Item = (u32, u32)> {
        let (cols, rows) = (self.x0 / TILE..self.x1.div_ceil(TILE), self.y0 / TILE..self.y1.div_ceil(TILE));
        rows.flat_map(move |ty| cols.clone().map(move |tx| (tx, ty)))
    }

    /// Canvas tile (tx, ty), not clipped.
    pub(crate) fn of_tile((tx, ty): (u32, u32)) -> Rect {
        Rect::new(tx * TILE, ty * TILE, (tx + 1) * TILE, (ty + 1) * TILE)
    }
}

/// A value for each pixel of a rectangle, row by row.
#[derive(Clone, Debug)]
pub(crate) struct Region<T> {
    pub rect: Rect,
    pub px: Vec<T>,
}

impl<T: Copy> Region<T> {
    pub fn filled(rect: Rect, value: T) -> Region<T> {
        Region { rect, px: vec![value; rect.area()] }
    }

    /// The pixels of canvas row `y` that `rect` covers.
    pub fn row(&self, rect: Rect, y: u32) -> &[T] {
        let start = (y - self.rect.y0) as usize * self.rect.width() + (rect.x0 - self.rect.x0) as usize;
        &self.px[start..start + rect.width()]
    }

    pub fn row_mut(&mut self, rect: Rect, y: u32) -> &mut [T] {
        let start = (y - self.rect.y0) as usize * self.rect.width() + (rect.x0 - self.rect.x0) as usize;
        &mut self.px[start..start + rect.width()]
    }

    /// The part inside `rect`, which it must cover.
    pub fn crop(self, rect: Rect) -> Region<T> {
        if rect == self.rect {
            return self;
        }
        Region { rect, px: (rect.y0..rect.y1).flat_map(|y| self.row(rect, y)).copied().collect() }
    }
}

/// Premultiplied pixels of a rectangle, one list per channel.
#[derive(Clone, Debug)]
pub(crate) struct Picture {
    pub rect: Rect,
    pub channels: [Vec<f32>; 4],
}

impl Picture {
    pub fn filled(rect: Rect, value: Px) -> Picture {
        Picture { rect, channels: value.map(|v| vec![v; rect.area()]) }
    }

    /// Where the pixels of canvas row `y` that `rect` covers are in each channel.
    pub fn span(&self, rect: Rect, y: u32) -> std::ops::Range<usize> {
        let start = (y - self.rect.y0) as usize * self.rect.width() + (rect.x0 - self.rect.x0) as usize;
        start..start + rect.width()
    }

    pub fn row(&self, rect: Rect, y: u32) -> [&[f32]; 4] {
        let span = self.span(rect, y);
        std::array::from_fn(|c| &self.channels[c][span.clone()])
    }

    pub fn row_mut(&mut self, rect: Rect, y: u32) -> [&mut [f32]; 4] {
        let span = self.span(rect, y);
        self.channels.each_mut().map(|c| &mut c[span.clone()])
    }

    /// Copies the pixels both have from `from`.
    pub fn copy(&mut self, from: &Picture) {
        let both = self.rect.and(from.rect);
        for y in both.y0..both.y1 {
            self.row_mut(both, y).into_iter().zip(from.row(both, y)).for_each(|(to, from)| to.copy_from_slice(from));
        }
    }

    pub fn bytes(&self) -> usize {
        self.channels.iter().map(|c| size_of_val(&c[..])).sum()
    }
}
