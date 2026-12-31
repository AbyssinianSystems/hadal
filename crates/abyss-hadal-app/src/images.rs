// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Image files. Hadal reads and writes them for every app, so no app carries the codecs or their host
//! side.

use crate::colour::{Picked, pick};
use abyss_hadal_port_image::{Colour, EncodeSpec, ImageInfo};
use colour_convert::ToSrgb;
use std::path::Path;
use std::sync::Arc;

/// An image file's own pixels ([`Images::read`]).
#[derive(Debug)]
pub struct ImageData {
    pub info: ImageInfo,
    /// Row by row, each [`abyss_hadal_port_image::Depth::tile_bytes`] long: upright RGBA with straight
    /// alpha, at the file's depth and in its colours.
    pub tiles: Vec<Arc<[u8]>>,
    /// The part of [`ImageInfo::colour`] that describes the pixels. Empty if the file has none that
    /// can be used: then they are sRGB, or linear light with sRGB primaries if they are float.
    pub colour: Colour,
    /// Converts such pixels for the viewport.
    pub to_srgb: ToSrgb,
    /// What the user should know about the colours: a full sentence.
    pub notice: Option<String>,
}

impl ImageData {
    /// The image that a file with this `info` holds.
    pub fn new(info: ImageInfo, tiles: Vec<Arc<[u8]>>) -> ImageData {
        let Picked { to_srgb, used, notice } = pick(&info);
        ImageData { info, tiles, colour: used, to_srgb, notice }
    }
}

/// The extensions of the files that Hadal reads.
pub const FILE_TYPES: &[&str] = &["png", "jpg", "jpeg", "tif", "tiff", "webp"];

/// Supplies the tiles of an image that is written ([`Images::write`]).
pub type Fill<'a> = dyn FnMut(u32, u32, &mut [u8]) -> Result<(), String> + 'a;

/// Hadal's image files, for an app. Every call blocks: not for a command's handler, but for an engine
/// or the making of a new file ([`crate::NewFile`]). [`Images::size`] is the exception.
pub trait Images: Send + Sync {
    /// Extensions it reads, lowercase, without the dot.
    fn file_types(&self) -> &'static [&'static str];

    /// Reads an image file for editing: upright and tiled, but at its own depth and in its own colours.
    fn read(&self, path: &Path) -> Result<ImageData, String>;

    /// The width and height that [`Images::read`] gives, from the file's header. It does not wait for other
    /// images, only for the image engine to start, if that is not up. A command's handler may ask
    /// when it cannot do without: when a saved document opens, its edits run before an engine has read the
    /// image.
    fn size(&self, path: &Path) -> Result<(u32, u32), String>;

    /// Writes an image file and returns its size in bytes. `fill(tx, ty, tile)` supplies the tiles row by
    /// row: RGBA at the spec's depth, with straight alpha, zeroed before the call. Nothing is converted,
    /// so a format that cannot hold the spec is refused. A failure leaves the file that was there. `fill`
    /// must not read or write another image.
    fn write(&self, path: &Path, spec: EncodeSpec, fill: &mut Fill<'_>) -> Result<u64, String>;

    /// What reads and writes them, with its version, for an app whose exports depend on it (ADR-028).
    fn version(&self) -> Result<String, String>;
}
