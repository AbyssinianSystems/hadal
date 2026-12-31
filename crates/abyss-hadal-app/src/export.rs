// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What `file.export` writes: the kinds of file an app has ([`crate::App::exports`]) and what the user
//! chose for one.

use std::path::{Path, PathBuf};

/// A kind of file an app exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportType {
    /// What people call it: "JPEG".
    pub name: &'static str,
    /// Lowercase, without the dot. The first is the usual one.
    pub extensions: &'static [&'static str],
    /// It takes a quality from 1 to 100. This is the one it has if the user gives none, or 0 if it then
    /// keeps every pixel as it is. `None`: it takes no quality.
    pub quality: Option<u8>,
    /// It has no transparency, so it takes the colour that goes behind transparent parts.
    pub background: bool,
}

impl ExportType {
    pub const PNG: ExportType = ExportType::new("PNG", &["png"]);
    pub const JPEG: ExportType = ExportType { quality: Some(90), background: true, ..ExportType::new("JPEG", &["jpg", "jpeg"]) };
    pub const TIFF: ExportType = ExportType::new("TIFF", &["tif", "tiff"]);
    pub const WEBP: ExportType = ExportType { quality: Some(0), ..ExportType::new("WebP", &["webp"]) };

    /// One without options.
    pub const fn new(name: &'static str, extensions: &'static [&'static str]) -> ExportType {
        ExportType { name, extensions, quality: None, background: false }
    }

    /// The one of `types` that a file called `path` is.
    pub fn of(types: &[ExportType], path: &Path) -> Option<ExportType> {
        let ext = path.extension()?;
        types.iter().find(|t| t.extensions.iter().any(|e| ext.eq_ignore_ascii_case(e))).copied()
    }
}

/// What the user chose for an export. Hadal has checked that the file's [`ExportType`] takes it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExportOptions {
    /// 1 to 100. `None`: what [`ExportType::quality`] says.
    pub quality: Option<u8>,
    /// Goes behind transparent parts: sRGB, each from 0 to 1. `None` is white.
    pub background: Option<[f32; 3]>,
}

/// An export an engine is asked for ([`crate::PortEngine::export`]).
#[derive(Debug)]
pub struct ExportTo {
    path: PathBuf,
    options: ExportOptions,
    pub(crate) notices: Vec<String>,
}

impl ExportTo {
    pub(crate) fn new(path: PathBuf, options: ExportOptions) -> ExportTo {
        ExportTo { path, options, notices: vec![] }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn options(&self) -> ExportOptions {
        self.options
    }

    /// Tells the user what is not in the file as it is in the document, for example that its colours were
    /// converted: a full sentence. It shows if the export succeeds.
    pub fn say(&mut self, notice: impl Into<String>) {
        self.notices.push(notice.into());
    }
}
