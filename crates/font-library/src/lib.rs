// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! One view of the fonts a program can use, from three places in fixed precedence: the
//! project's font folder, the user's library, then the OS.
//!
//! - [`Index::scan`] lists the faces. It keeps no cache: scan again after a change.
//! - [`Index::find`] is exact. A face that is not there is [`Missing`], never swapped for a
//!   similar one, so the same request cannot quietly give two machines different fonts.
//! - [`Face::details`] reads what a lookup does not need: axes, embedding permission, licence
//!   text and content hash.
//! - [`Library`] is the user's folder: import copies a file in, remove deletes that copy.
//! - [`Required`] is a plain-text list of the fonts a project needs, checked in one call.
//!
//! Only font metadata is read here. Shaping and drawing belong to whoever uses the font file.

mod details;
mod library;
mod required;

pub use details::{Axis, Details, Embedding, Permission};
pub use library::{Imported, Library, LibraryError};
pub use required::{Problem, Required};

use std::cmp::Reverse;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Where a face came from, in lookup order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Project,
    Library,
    System,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Origin::Project => "project",
            Origin::Library => "library",
            Origin::System => "system",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Style {
    #[default]
    Normal,
    Italic,
    Oblique,
}

impl fmt::Display for Style {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Style::Normal => "normal",
            Style::Italic => "italic",
            Style::Oblique => "oblique",
        })
    }
}

impl FromStr for Style {
    type Err = String;
    fn from_str(s: &str) -> Result<Style, String> {
        [Style::Normal, Style::Italic, Style::Oblique]
            .into_iter()
            .find(|v| v.to_string() == s)
            .ok_or_else(|| format!("unknown style `{s}`: use normal, italic or oblique"))
    }
}

/// A width class, 1 (ultra-condensed) to 9 (ultra-expanded), as in the font file's OS/2 table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Width(u8);

/// Name and percentage of normal width per class (the CSS `font-stretch` keywords).
const WIDTHS: [(&str, f32); 9] = [
    ("ultra-condensed", 50.0),
    ("extra-condensed", 62.5),
    ("condensed", 75.0),
    ("semi-condensed", 87.5),
    ("normal", 100.0),
    ("semi-expanded", 112.5),
    ("expanded", 125.0),
    ("extra-expanded", 150.0),
    ("ultra-expanded", 200.0),
];

impl Width {
    pub const NORMAL: Width = Width(5);

    /// The value a variable font's `wdth` axis uses for this class.
    pub fn percent(self) -> f32 {
        WIDTHS[self.0 as usize - 1].1
    }
}

impl Default for Width {
    fn default() -> Width {
        Width::NORMAL
    }
}

impl fmt::Display for Width {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(WIDTHS[self.0 as usize - 1].0)
    }
}

impl FromStr for Width {
    type Err = String;
    fn from_str(s: &str) -> Result<Width, String> {
        match WIDTHS.iter().position(|(n, _)| *n == s) {
            Some(i) => Ok(Width(i as u8 + 1)),
            None => Err(format!("unknown width `{s}`: use {}", WIDTHS.map(|(n, _)| n).join(", "))),
        }
    }
}

/// One face of one font file. A variable font is one face at its default position; its range is
/// in [`Details::axes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Face {
    /// The family name, in English where the font has one.
    pub family: String,
    /// The family name in the font's other languages; lookup accepts these too.
    pub other_names: Vec<String>,
    pub weight: u16,
    pub style: Style,
    pub width: Width,
    pub path: PathBuf,
    /// Position in a collection file (`.ttc`, `.otc`), else 0.
    pub index: u32,
    pub origin: Origin,
}

impl Face {
    fn is_family(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.family.to_lowercase() == name || self.other_names.iter().any(|n| n.to_lowercase() == name)
    }

    /// Reads the rest of what the font file says about this face.
    pub fn details(&self) -> Result<Details, String> {
        Details::read(&self.path, self.index)
    }
}

impl fmt::Display for Face {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", Request { family: self.family.clone(), weight: self.weight, style: self.style, width: self.width })
    }
}

/// What to look up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub family: String,
    pub weight: u16,
    pub style: Style,
    pub width: Width,
}

impl Request {
    /// The regular face of `family`.
    pub fn new(family: impl Into<String>) -> Request {
        Request { family: family.into(), weight: 400, style: Style::Normal, width: Width::NORMAL }
    }
}

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.family, self.weight)?;
        if self.style != Style::Normal {
            write!(f, " {}", self.style)?;
        }
        if self.width != Width::NORMAL {
            write!(f, " {}", self.width)?;
        }
        Ok(())
    }
}

/// The face for a request.
#[derive(Debug, Clone, PartialEq)]
pub struct Found<'a> {
    pub face: &'a Face,
    /// Axis positions that give the requested face, for a variable font; empty for a static one.
    pub coords: Vec<(String, f32)>,
}

/// No face matches the request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub struct Missing {
    pub request: Request,
    /// The faces the family does have.
    pub family_has: Vec<String>,
}

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: missing", self.request)?;
        if !self.family_has.is_empty() {
            write!(f, "; the family has {}", self.family_has.join(", "))?;
        }
        Ok(())
    }
}

/// Where to look. A folder that does not exist holds no fonts.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    pub project: Option<PathBuf>,
    pub library: Option<PathBuf>,
    pub system: bool,
}

/// The faces found by one scan.
#[derive(Debug, Clone, Default)]
pub struct Index {
    faces: Vec<Face>,
    unreadable: Vec<PathBuf>,
}

impl Index {
    pub fn scan(sources: &Sources) -> Index {
        let mut index = Index::default();
        for (dir, origin) in [(&sources.project, Origin::Project), (&sources.library, Origin::Library)] {
            let Some(dir) = dir else { continue };
            let mut db = fontdb::Database::new();
            for file in font_files(dir) {
                let before = db.len();
                if db.load_font_file(&file).is_err() || db.len() == before {
                    index.unreadable.push(file);
                }
            }
            index.add(&db, origin);
        }
        if sources.system {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            index.add(&db, Origin::System);
        }
        index.faces.sort_by(|a, b| {
            let key = |f: &Face| (f.family.to_lowercase(), f.origin, f.width, f.weight, f.style);
            key(a).cmp(&key(b)).then_with(|| (&a.path, a.index).cmp(&(&b.path, b.index)))
        });
        index
    }

    fn add(&mut self, db: &fontdb::Database, origin: Origin) {
        for f in db.faces() {
            if let fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) = &f.source {
                self.faces.extend(face(f, path, origin));
            }
        }
    }

    /// Every face, by family, then by origin in lookup order.
    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    /// Font files in the project and library folders that hold no usable face.
    pub fn unreadable(&self) -> &[PathBuf] {
        &self.unreadable
    }

    /// The faces of `family`, ignoring case, in any language the font names it in.
    pub fn family<'a>(&'a self, family: &'a str) -> impl Iterator<Item = &'a Face> {
        self.faces.iter().filter(move |f| f.is_family(family))
    }

    /// The face for `request`: project first, then library, then OS. Within one of those a
    /// static face wins over a variable one, then the first file by path.
    pub fn find(&self, request: &Request) -> Result<Found<'_>, Missing> {
        self.faces
            .iter()
            .filter(|f| f.is_family(&request.family))
            .filter_map(|face| Some(Found { face, coords: matches(face, request)? }))
            .min_by_key(|m| (m.face.origin, Reverse(m.coords.is_empty()), &m.face.path, m.face.index))
            .ok_or_else(|| {
                let mut family_has: Vec<String> = self.family(&request.family).map(Face::to_string).collect();
                family_has.dedup();
                Missing { request: request.clone(), family_has }
            })
    }
}

/// The axis positions at which `face` is what `r` asks for (none for a static face), or `None`
/// if it cannot be. The `slnt` axis is not used: an oblique request names no angle.
fn matches(face: &Face, r: &Request) -> Option<Vec<(String, f32)>> {
    let axes = details::axes(&face.path, face.index).ok()?;
    let mut coords = vec![];
    let mut axis = |tag: &str, want: f32, fixed: bool| match axes.iter().find(|a| a.tag == tag) {
        Some(a) if a.min <= want && want <= a.max => {
            coords.push((tag.to_string(), want));
            true
        }
        Some(_) => false,
        None => fixed,
    };
    let fits = axis("wght", r.weight.into(), face.weight == r.weight)
        && axis("wdth", r.width.percent(), face.width == r.width)
        && match r.style {
            Style::Oblique => face.style == Style::Oblique,
            style => axis("ital", if style == Style::Italic { 1.0 } else { 0.0 }, face.style == style),
        };
    fits.then_some(coords)
}

fn face(f: &fontdb::FaceInfo, path: &Path, origin: Origin) -> Option<Face> {
    let mut names = f.families.iter().map(|(n, _)| printable(n));
    Some(Face {
        family: names.next()?,
        other_names: names.collect(),
        weight: f.weight.0,
        style: match f.style {
            fontdb::Style::Normal => Style::Normal,
            fontdb::Style::Italic => Style::Italic,
            fontdb::Style::Oblique => Style::Oblique,
        },
        width: Width(f.stretch.to_number() as u8),
        path: path.to_path_buf(),
        index: f.index,
        origin,
    })
}

/// Text from a font file, safe to print: a font can carry terminal escape codes in its names.
fn printable(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

fn is_font_file(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    ["ttf", "otf", "ttc", "otc"].contains(&ext.as_str())
}

/// Font files in `dir` and its subfolders, sorted. Linked files count; linked folders are not
/// followed, so a link loop cannot hang a scan.
fn font_files(dir: &Path) -> Vec<PathBuf> {
    let (mut files, mut dirs) = (vec![], vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(path);
            } else if is_font_file(&path) && path.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}
