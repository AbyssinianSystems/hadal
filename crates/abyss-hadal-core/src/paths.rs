// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lexical path helpers shared by recipes, command files and Tide. Nothing here touches the
//! file system or resolves symlinks.

use std::path::{Component, Path, PathBuf};

/// Removes `.` and `..` lexically (no symlinks resolved), so one file has one spelling in plans,
/// state keys, recipes and logs however it was written.
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::Normal(_))) || !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// `p` relative to `base` when they share a root (on Windows, the same drive); otherwise `p`.
pub fn relative(base: &Path, p: &Path) -> PathBuf {
    let (b, t): (Vec<_>, Vec<_>) = (base.components().collect(), p.components().collect());
    let common = b.iter().zip(&t).take_while(|(x, y)| x == y).count();
    if common == 0 {
        return p.to_path_buf();
    }
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    out
}

/// How a file written into `dir` names `p` (ADR-008): relative to `dir` with `/` separators, so
/// the file and what it names can move or change machine together. Falls back to `p`'s
/// absolute native spelling when the two share no root, for example two Windows drives.
pub fn portable(dir: &Path, p: &Path) -> String {
    let abs = |q: &Path| std::path::absolute(q).map(|a| normalize(&a)).unwrap_or_else(|_| normalize(q));
    let (dir, p) = (abs(dir), abs(p));
    let rel = relative(&dir, &p);
    if rel.has_root() || rel.is_absolute() {
        return p.display().to_string();
    }
    let parts: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.is_empty() { ".".into() } else { parts.join("/") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_and_relativises() {
        assert_eq!(normalize(Path::new("/a/b/../c/./d")), PathBuf::from("/a/c/d"));
        assert_eq!(normalize(Path::new("../x")), PathBuf::from("../x"));
        assert_eq!(relative(Path::new("/w/flows"), Path::new("/w/in/a.hstb")), PathBuf::from("../in/a.hstb"));
    }

    #[test]
    fn portable_is_relative_with_forward_slashes() {
        let root = std::path::absolute("hadal-paths-test").unwrap();
        let dir = root.join("recipes");
        assert_eq!(portable(&dir, &root.join("in").join("photo.png")), "../in/photo.png");
        assert_eq!(portable(&dir, &dir.join("a b").join("c.png")), "a b/c.png");
        assert_eq!(portable(&dir, &dir), ".");
    }

    #[cfg(windows)]
    #[test]
    fn portable_keeps_absolute_across_drives() {
        // Only meaningful where the drives differ, which holds for any C: working folder.
        let dir = Path::new(r"C:\work\recipes");
        assert_eq!(portable(dir, Path::new(r"Z:\in\photo.png")), r"Z:\in\photo.png");
    }
}
