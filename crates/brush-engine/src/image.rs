// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Images for tips and grain, with smaller copies so that small dabs do not flicker.

use brush_model::MAX_IMAGE_EDGE;

/// 8-bit grey: 0 leaves no paint, 255 all of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    /// Row by row.
    px: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32, px: Vec<u8>) -> Result<Image, String> {
        if width == 0 || height == 0 || width > MAX_IMAGE_EDGE || height > MAX_IMAGE_EDGE {
            return Err(format!("a brush image has 1 to {MAX_IMAGE_EDGE} pixels each way, not {width} x {height}"));
        }
        if px.len() as u64 != u64::from(width) * u64::from(height) {
            return Err(format!("{} pixels for an image of {width} x {height}", px.len()));
        }
        Ok(Image { width, height, px })
    }

    /// Width and height.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Half as large, rounded up. The last column or row of an odd size counts twice.
    fn halved(&self) -> Image {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let at = |x: u32, y: u32| u32::from(self.px[(y.min(self.height - 1) * self.width + x.min(self.width - 1)) as usize]);
        let mean = |x, y| ((at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1) + 2) / 4) as u8;
        let px = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).map(|(x, y)| mean(x, y)).collect();
        Image { width, height, px }
    }
}

/// One size of an image, in [`Images::px`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Level {
    pub start: u32,
    pub width: u32,
    pub height: u32,
}

/// A brush's three images in one list of pixels, for kernels.
#[derive(Default)]
pub struct Images {
    /// The kernels take them.
    pub px: Vec<u8>,
    levels: [Vec<Level>; 3],
}

impl Images {
    pub fn new(images: [Option<Image>; 3]) -> Images {
        let mut all = Images::default();
        for (image, levels) in images.into_iter().zip(&mut all.levels) {
            let mut next = image;
            while let Some(image) = next {
                levels.push(Level { start: all.px.len() as u32, width: image.width, height: image.height });
                next = (image.width > 1 || image.height > 1).then(|| image.halved());
                all.px.extend(image.px);
            }
        }
        all
    }

    /// The size of image `n` with about one of its pixels to each of the canvas, where the full size
    /// has `per_pixel`; and the full size's width and height. Zeros if there is no such image.
    pub fn level(&self, n: usize, per_pixel: f64) -> (Level, [f64; 2]) {
        let levels = &self.levels[n];
        let Some(first) = levels.first() else { return Default::default() };
        let i = per_pixel.max(1.0).log2().round() as usize;
        (levels[i.min(levels.len() - 1)], [first.width.into(), first.height.into()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smaller_copies_average_and_end_at_one_pixel() {
        let image = Image::new(3, 2, vec![0, 100, 200, 0, 100, 200]).unwrap();
        let all = Images::new([None, Some(image), None]);
        assert_eq!(all.px, [0, 100, 200, 0, 100, 200, 50, 200, 125]);
        assert_eq!(all.level(1, 0.1), (Level { start: 0, width: 3, height: 2 }, [3.0, 2.0]));
        assert_eq!(all.level(1, 2.0).0, Level { start: 6, width: 2, height: 1 });
        assert_eq!(all.level(1, 1e9).0, Level { start: 8, width: 1, height: 1 });
        assert_eq!(all.level(0, 1.0), Default::default());
        assert!(Image::new(2, 2, vec![0; 3]).is_err() && Image::new(0, 1, vec![]).is_err() && Image::new(1025, 1, vec![0; 1025]).is_err());
    }
}
