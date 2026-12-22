// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a font file says about itself beyond its name and weight.

use crate::printable;
use read_fonts::types::NameId;
use read_fonts::{FontRef, TableProvider};
use sha2::{Digest, Sha256};
use std::fmt;
use std::path::Path;

/// One axis of a variable font.
#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    /// Four letters, for example `wght`.
    pub tag: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

/// The embedding permission a font declares (OS/2 `fsType`). It is the maker's flag, not a
/// licence: a font can declare more or less than its licence allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// No restriction.
    Installable,
    /// May be embedded in documents that can be edited.
    Editable,
    /// May be embedded in documents that are only viewed or printed.
    PreviewAndPrint,
    /// May not be embedded without the maker's permission.
    Restricted,
    /// The font declares nothing.
    Undeclared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Embedding {
    pub permission: Permission,
    /// The whole font must be embedded, not a subset.
    pub no_subsetting: bool,
    /// Only bitmaps may be embedded, no outlines.
    pub bitmap_only: bool,
}

impl Embedding {
    fn from_fs_type(version: u16, fs_type: u16) -> Embedding {
        let (restricted, preview, editable) = (fs_type & 2 != 0, fs_type & 4 != 0, fs_type & 8 != 0);
        let permission = match (restricted, preview, editable) {
            (false, false, false) => Permission::Installable,
            // Up to version 2 several bits may be set and the least restrictive counts. Later
            // versions allow one bit, so a font that sets more gets the strictest reading.
            _ if version <= 2 && editable => Permission::Editable,
            _ if version <= 2 && preview => Permission::PreviewAndPrint,
            (true, _, _) => Permission::Restricted,
            (_, true, _) => Permission::PreviewAndPrint,
            _ => Permission::Editable,
        };
        Embedding { permission, no_subsetting: fs_type & 0x100 != 0, bitmap_only: fs_type & 0x200 != 0 }
    }

    /// Whether the font declares that its outlines may go into an exported document.
    pub fn allows_export(self) -> bool {
        !self.bitmap_only && !matches!(self.permission, Permission::Restricted | Permission::Undeclared)
    }
}

impl fmt::Display for Embedding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.permission {
            Permission::Installable => "installable",
            Permission::Editable => "editable",
            Permission::PreviewAndPrint => "preview and print",
            Permission::Restricted => "restricted",
            Permission::Undeclared => "undeclared",
        })?;
        if self.no_subsetting {
            f.write_str(", no subsetting")?;
        }
        if self.bitmap_only {
            f.write_str(", bitmaps only")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    /// Empty for a static font.
    pub axes: Vec<Axis>,
    pub embedding: Embedding,
    /// The licence text in the font file, if any.
    pub license: Option<String>,
    pub license_url: Option<String>,
    /// SHA-256 of the whole file, in hex. Two machines with equal hashes have the same font.
    pub sha256: String,
}

impl Details {
    pub(crate) fn read(path: &Path, index: u32) -> Result<Details, String> {
        let data = read(path)?;
        let font = open(&data, path, index)?;
        Ok(Details {
            axes: font_axes(&font),
            embedding: match font.os2() {
                Ok(t) => Embedding::from_fs_type(t.version(), t.fs_type()),
                Err(_) => Embedding { permission: Permission::Undeclared, no_subsetting: false, bitmap_only: false },
            },
            license: name(&font, NameId::LICENSE_DESCRIPTION),
            license_url: name(&font, NameId::LICENSE_URL),
            sha256: Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect(),
        })
    }
}

pub(crate) fn axes(path: &Path, index: u32) -> Result<Vec<Axis>, String> {
    let data = read(path)?;
    Ok(font_axes(&open(&data, path, index)?))
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn open<'a>(data: &'a [u8], path: &Path, index: u32) -> Result<FontRef<'a>, String> {
    FontRef::from_index(data, index).map_err(|e| format!("{}: {e}", path.display()))
}

fn font_axes(font: &FontRef) -> Vec<Axis> {
    let Ok(axes) = font.fvar().and_then(|t| t.axis_instance_arrays()) else { return vec![] };
    let axis = |a: &read_fonts::tables::fvar::VariationAxisRecord| Axis {
        tag: printable(&a.axis_tag().to_string()),
        min: a.min_value().to_f64() as f32,
        default: a.default_value().to_f64() as f32,
        max: a.max_value().to_f64() as f32,
    };
    axes.axes().iter().map(axis).collect()
}

/// A name table string, in US English if the font has it.
fn name(font: &FontRef, id: NameId) -> Option<String> {
    const WINDOWS_US_ENGLISH: u16 = 0x409;
    let table = font.name().ok()?;
    let records = || table.name_record().iter().filter(|r| r.name_id() == id);
    let record = records().find(|r| r.is_unicode() && r.language_id() == WINDOWS_US_ENGLISH).or_else(|| records().next())?;
    let text = printable(&record.string(table.string_data()).ok()?.to_string());
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fs_type_reads_as_the_spec_says() {
        let p = |v, bits| Embedding::from_fs_type(v, bits).permission;
        assert_eq!(p(4, 0), Permission::Installable);
        assert_eq!(p(4, 2), Permission::Restricted);
        assert_eq!(p(4, 4), Permission::PreviewAndPrint);
        assert_eq!(p(4, 8), Permission::Editable);
        // Several bits: least restrictive up to version 2, strictest after.
        assert_eq!(p(2, 2 | 4 | 8), Permission::Editable);
        assert_eq!(p(1, 2 | 4), Permission::PreviewAndPrint);
        assert_eq!(p(3, 2 | 8), Permission::Restricted);
        assert_eq!(p(4, 4 | 8), Permission::PreviewAndPrint);
    }

    #[test]
    fn export_needs_a_declared_permission_for_outlines() {
        let ok = |bits| Embedding::from_fs_type(4, bits).allows_export();
        assert!(ok(0) && ok(4) && ok(8) && ok(0x100));
        assert!(!ok(2) && !ok(0x200));
        assert_eq!(Embedding::from_fs_type(4, 0x304).to_string(), "preview and print, no subsetting, bitmaps only");
    }
}
