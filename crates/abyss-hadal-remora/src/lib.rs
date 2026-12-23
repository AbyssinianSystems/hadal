// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Remora, the Hadal asset browser (ADR-025): list a folder's files, filter them, and rate and
//! tag them.
//!
//! There is no index or database. A folder is read each time, and ratings and tags live in an
//! XMP sidecar beside each file, so they move with it and other tools can read them. The shell's
//! `remora.*` commands, the `remora` command line and Tide's `source "remora"` all call this.

pub mod xmp;

use globset::{GlobBuilder, GlobMatcher};
use std::path::{Path, PathBuf};
pub use xmp::Meta;

/// Highest star rating.
pub const MAX_RATING: i8 = 5;

/// A sidecar bigger than this is refused rather than read into memory.
const MAX_SIDECAR: u64 = 16 << 20;

/// One file in a listing.
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub path: PathBuf,
    pub size: u64,
    pub meta: Meta,
    /// Why the sidecar could not be read. `meta` is empty then.
    pub problem: Option<String>,
}

impl Asset {
    /// Reads one file's details.
    pub fn read(path: &Path) -> Result<Asset, String> {
        let m = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !m.is_file() {
            return Err(format!("not a file: {}", path.display()));
        }
        let (meta, problem) = match read_meta(path) {
            Ok((m, _)) => (m, None),
            Err(e) => (Meta::default(), Some(e)),
        };
        Ok(Asset { path: path.to_path_buf(), size: m.len(), meta, problem })
    }

    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

/// A folder's visible files and subfolders, each sorted by path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub folders: Vec<PathBuf>,
    pub assets: Vec<Asset>,
}

/// Lists `dir`. Skips hidden files (a leading dot) and sidecars. `recursive` also lists the
/// files of every folder below, without following links to folders.
pub fn scan(dir: &Path, recursive: bool) -> Result<Listing, String> {
    let mut out = Listing::default();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))? {
            let e = e.map_err(|e| format!("{}: {e}", d.display()))?;
            let path = e.path();
            if e.file_name().to_string_lossy().starts_with('.') || is_sidecar(&path) {
                continue;
            }
            if path.is_dir() {
                if recursive && e.file_type().is_ok_and(|t| t.is_dir()) {
                    todo.push(path.clone());
                }
                if d == dir {
                    out.folders.push(path);
                }
            } else if path.is_file() {
                match Asset::read(&path) {
                    Ok(a) => out.assets.push(a),
                    // Deleted since the folder was read.
                    Err(_) if !path.exists() => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }
    out.folders.sort();
    out.assets.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// What to keep from a listing. The default keeps everything; every condition set must hold.
#[derive(Clone, Debug, Default)]
pub struct Query {
    /// Set with [`Query::glob`] or [`Query::name`].
    pub name: Option<GlobMatcher>,
    /// Extensions without the dot, any case; one must match. Empty: any.
    pub types: Vec<String>,
    /// Lowest rating to keep.
    pub min_rating: Option<i8>,
    /// Tags that must all be set, any case.
    pub tags: Vec<String>,
}

impl Query {
    /// Keeps names matching a glob exactly as written, as a Tide `folder` source does.
    pub fn glob(mut self, glob: &str) -> Result<Query, String> {
        self.name = Some(GlobBuilder::new(glob).build().map_err(|e| format!("bad glob: {e}"))?.compile_matcher());
        Ok(self)
    }

    /// Keeps names matching what a person typed, any case: a glob if it has `*`, `?`, `[` or
    /// `{`, else any name containing the text. Empty: any name.
    pub fn name(mut self, text: &str) -> Result<Query, String> {
        if text.is_empty() {
            self.name = None;
            return Ok(self);
        }
        let glob = if text.contains(['*', '?', '[', '{']) { text.to_string() } else { format!("*{}*", globset::escape(text)) };
        self.name =
            Some(GlobBuilder::new(&glob).case_insensitive(true).build().map_err(|e| format!("bad name pattern: {e}"))?.compile_matcher());
        Ok(self)
    }

    /// Whether the answer depends on sidecars, so an unreadable one matters.
    pub fn uses_meta(&self) -> bool {
        self.min_rating.is_some() || !self.tags.is_empty()
    }

    /// Whether everything but the rating and tags matches.
    pub fn matches_file(&self, path: &Path) -> bool {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        self.name.as_ref().is_none_or(|g| path.file_name().is_some_and(|n| g.is_match(Path::new(n))))
            && (self.types.is_empty() || self.types.iter().any(|t| t.trim_start_matches('.').to_lowercase() == ext))
    }

    pub fn matches(&self, a: &Asset) -> bool {
        self.matches_file(&a.path)
            && self.min_rating.is_none_or(|r| a.problem.is_none() && a.meta.rating >= r)
            && self.tags.iter().all(|t| a.meta.has_tag(t))
    }
}

/// Sets a file's rating, 0 (unrated) to 5. Returns its new details.
pub fn rate(path: &Path, rating: i8) -> Result<Asset, String> {
    if !(0..=MAX_RATING).contains(&rating) {
        return Err(format!("rating {rating} is not 0 to {MAX_RATING}"));
    }
    change(path, |m| m.rating = rating)
}

/// Adds a tag. A tag already there, in any case, stays as it is.
pub fn tag(path: &Path, tag: &str) -> Result<Asset, String> {
    let tag = clean_tag(tag)?;
    change(path, |m| {
        if !m.has_tag(&tag) {
            m.tags.push(tag)
        }
    })
}

/// Removes a tag, in any case. Not an error if it is not there.
pub fn untag(path: &Path, tag: &str) -> Result<Asset, String> {
    let tag = clean_tag(tag)?.to_lowercase();
    change(path, |m| m.tags.retain(|t| t.to_lowercase() != tag))
}

fn clean_tag(tag: &str) -> Result<String, String> {
    let t = tag.trim();
    if t.is_empty() {
        return Err("empty tag".into());
    }
    if t.chars().any(char::is_control) {
        return Err(format!("tag {t:?} has a control character"));
    }
    Ok(t.to_string())
}

fn is_sidecar(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
}

/// The file's own sidecar name: `photo.jpg.xmp`.
fn own_sidecar(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".xmp");
    s.into()
}

/// The sidecar that holds `path`'s metadata: `photo.jpg.xmp`, or a `photo.xmp` (Adobe's name)
/// that no other file could claim. `None` if there is neither.
fn find_sidecar(path: &Path) -> Result<Option<PathBuf>, String> {
    let own = own_sidecar(path);
    if own.is_file() {
        return Ok(Some(own));
    }
    let shared = path.with_extension("xmp");
    if !shared.is_file() {
        return Ok(None);
    }
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.filter_map(Result::ok) {
        let p = e.path();
        if p.file_stem() == path.file_stem() && p.file_name() != path.file_name() && !is_sidecar(&p) && p.is_file() {
            return Ok(None);
        }
    }
    Ok(Some(shared))
}

/// The metadata and, if there is a sidecar, where it is and what it holds.
type Read = (Meta, Option<(PathBuf, String)>);

fn read_meta(path: &Path) -> Result<Read, String> {
    let Some(side) = find_sidecar(path)? else { return Ok((Meta::default(), None)) };
    let err = |e: String| format!("{}: {e}", side.display());
    let size = std::fs::metadata(&side).map_err(|e| err(e.to_string()))?.len();
    if size > MAX_SIDECAR {
        return Err(err(format!("{size} bytes is too big for a sidecar")));
    }
    let text = std::fs::read_to_string(&side).map_err(|e| err(e.to_string()))?;
    let meta = xmp::read(&text).map_err(err)?;
    Ok((meta, Some((side, text))))
}

fn change(path: &Path, f: impl FnOnce(&mut Meta)) -> Result<Asset, String> {
    if is_sidecar(path) {
        return Err(format!("{} is a sidecar, not an asset", path.display()));
    }
    let file = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !file.is_file() {
        return Err(format!("not a file: {}", path.display()));
    }
    let (old, side) = read_meta(path)?;
    let mut new = old.clone();
    f(&mut new);
    if new != old {
        let (target, text, like) = match side {
            // Through a link to the file it names, so the link itself survives.
            Some((p, text)) => {
                let p = std::fs::canonicalize(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                let like = std::fs::metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                (p, Some(text), like)
            }
            None => (own_sidecar(path), None, file),
        };
        let out = xmp::write(text.as_deref(), &new).map_err(|e| format!("{}: {e}", target.display()))?;
        save(&target, &out, &like).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    Asset::read(path)
}

/// Replaces a sidecar atomically. `atomic-file` makes files private to the user, but whoever can
/// read the asset should be able to read its sidecar, so it takes the mode of `like`.
fn save(path: &Path, text: &str, like: &std::fs::Metadata) -> std::io::Result<()> {
    use std::io::Write as _;
    let p = atomic_file::Pending::new(path)?;
    p.file().write_all(text.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // Read and write bits only, and always writable by the owner.
        p.file().set_permissions(std::fs::Permissions::from_mode(like.permissions().mode() & 0o666 | 0o600))?;
    }
    #[cfg(not(unix))]
    let _ = like;
    p.commit()
}
