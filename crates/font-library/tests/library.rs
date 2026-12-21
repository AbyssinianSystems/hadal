// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Index, lookup, library folder and required-font checks, on the bundled OFL fonts and copies
//! of them with one table changed.

use font_library::{Index, Library, LibraryError, Origin, Permission, Problem, Request, Required, Sources, Style, Width};
use std::path::{Path, PathBuf};

fn bundled(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").join(name)
}

/// Tables of a font file, to change and write back.
struct Tables(Vec<([u8; 4], Vec<u8>)>);

impl Tables {
    fn inter() -> Tables {
        let d = std::fs::read(bundled("Inter-Regular.ttf")).unwrap();
        let u32_at = |i: usize| u32::from_be_bytes(d[i..i + 4].try_into().unwrap()) as usize;
        let count = u16::from_be_bytes([d[4], d[5]]) as usize;
        let table = |i: usize| {
            let r = 12 + 16 * i;
            (d[r..r + 4].try_into().unwrap(), d[u32_at(r + 8)..u32_at(r + 8) + u32_at(r + 12)].to_vec())
        };
        Tables((0..count).map(table).collect())
    }

    fn without(mut self, tag: &[u8; 4]) -> Tables {
        self.0.retain(|(t, _)| t != tag);
        self
    }

    /// Sets a 16-bit field of the OS/2 table: 4 weight, 6 width, 8 embedding, 62 style.
    fn os2(mut self, offset: usize, value: u16) -> Tables {
        let t = self.0.iter_mut().find(|(t, _)| t == b"OS/2").unwrap();
        t.1[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
        self
    }

    fn axes(mut self, axes: &[(&[u8; 4], i32, i32, i32)]) -> Tables {
        let mut t = vec![];
        for v in [1, 0, 16, 2, axes.len() as u16, 20, 0, 4 + 4 * axes.len() as u16] {
            t.extend(v.to_be_bytes());
        }
        for (tag, min, default, max) in axes {
            t.extend(*tag);
            for v in [min, default, max] {
                t.extend((v << 16).to_be_bytes());
            }
            t.extend([0, 0, 1, 0]);
        }
        self.0.push((*b"fvar", t));
        self.0.sort();
        self
    }

    fn write(&self, path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut out = vec![0, 1, 0, 0];
        out.extend((self.0.len() as u16).to_be_bytes());
        out.extend([0; 6]);
        let mut at = 12 + 16 * self.0.len();
        for (tag, data) in &self.0 {
            out.extend(tag);
            out.extend([0; 4]);
            out.extend((at as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            at += data.len().next_multiple_of(4);
        }
        for (_, data) in &self.0 {
            out.extend(data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        std::fs::write(path, out).unwrap();
    }
}

fn copy(from: &str, to: PathBuf) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::copy(bundled(from), to).unwrap();
}

/// A project folder and a library folder, no OS fonts.
struct Folders(tempfile::TempDir);

impl Folders {
    fn new() -> Folders {
        Folders(tempfile::tempdir().unwrap())
    }
    fn project(&self) -> PathBuf {
        self.0.path().join("project")
    }
    fn library(&self) -> PathBuf {
        self.0.path().join("library")
    }
    fn scan(&self) -> Index {
        Index::scan(&Sources { project: Some(self.project()), library: Some(self.library()), system: false })
    }
}

fn inter(weight: u16) -> Request {
    Request { weight, ..Request::new("Inter") }
}

#[test]
fn faces_carry_the_font_files_own_description() {
    let dir = bundled("");
    let index = Index::scan(&Sources { project: Some(dir), ..Sources::default() });
    let names: Vec<String> = index.faces().iter().map(ToString::to_string).collect();
    assert_eq!(names, ["Inter 400", "Inter 500", "Inter 600", "JetBrains Mono 400"]);
    let d = index.faces()[0].details().unwrap();
    assert!(d.license.unwrap().contains("Open Font License"));
    assert!(d.sha256.starts_with("40d692fce188e447"), "PROVENANCE.md: {}", d.sha256);
    assert_eq!(d.embedding.permission, Permission::Installable);
    assert!(d.axes.is_empty());
}

#[test]
fn project_wins_over_library_and_library_fills_the_gaps() {
    let f = Folders::new();
    copy("Inter-Regular.ttf", f.project().join("nested/Inter-Regular.ttf"));
    copy("Inter-Regular.ttf", f.library().join("Inter-Regular.ttf"));
    copy("Inter-SemiBold.ttf", f.library().join("Inter-SemiBold.ttf"));
    let index = f.scan();
    assert_eq!(index.find(&inter(400)).unwrap().face.origin, Origin::Project);
    assert_eq!(index.find(&inter(600)).unwrap().face.origin, Origin::Library);
    assert_eq!(index.find(&Request::new("INTER")).unwrap().face.family, "Inter");
}

#[test]
fn a_missing_face_is_an_error_that_names_what_there_is() {
    let f = Folders::new();
    copy("Inter-Regular.ttf", f.project().join("Inter-Regular.ttf"));
    let index = f.scan();
    let why = |r: Request| index.find(&r).unwrap_err().to_string();
    assert_eq!(why(inter(700)), "Inter 700: missing; the family has Inter 400");
    assert_eq!(why(Request { style: Style::Italic, ..inter(400) }), "Inter 400 italic: missing; the family has Inter 400");
    let condensed: Width = "condensed".parse().unwrap();
    assert_eq!(why(Request { width: condensed, ..inter(400) }), "Inter 400 condensed: missing; the family has Inter 400");
    assert_eq!(why(Request::new("Nope")), "Nope 400: missing");
}

#[test]
fn a_variable_font_covers_its_range_and_says_where() {
    let f = Folders::new();
    let axes: &[(&[u8; 4], i32, i32, i32)] = &[(b"ital", 0, 0, 1), (b"wdth", 75, 100, 100), (b"wght", 100, 400, 700)];
    Tables::inter().axes(axes).write(&f.library().join("a-variable.ttf"));
    let index = f.scan();
    assert_eq!(index.faces()[0].details().unwrap().axes.len(), 3);

    let r = Request { style: Style::Italic, width: "condensed".parse().unwrap(), ..inter(650) };
    let coords = index.find(&r).unwrap().coords;
    assert_eq!(coords, [("wght".to_string(), 650.0), ("wdth".to_string(), 75.0), ("ital".to_string(), 1.0)]);
    assert!(index.find(&inter(800)).is_err(), "above the axis range");
    assert!(index.find(&Request { width: "expanded".parse().unwrap(), ..inter(400) }).is_err());

    // A static face of the same source wins, although the variable file sorts first.
    copy("Inter-Regular.ttf", f.library().join("b-static.ttf"));
    let index = f.scan();
    let m = index.find(&inter(400)).unwrap();
    assert!(m.face.path.ends_with("b-static.ttf") && m.coords.is_empty());
    // A variable face in the project still wins over it.
    Tables::inter().axes(axes).write(&f.project().join("v.ttf"));
    assert_eq!(f.scan().find(&inter(400)).unwrap().face.origin, Origin::Project);
}

#[test]
fn static_width_and_style_come_from_the_file() {
    let f = Folders::new();
    Tables::inter().os2(6, 3).os2(62, 1).os2(4, 700).write(&f.project().join("x.ttf"));
    assert_eq!(f.scan().faces()[0].to_string(), "Inter 700 italic condensed");
}

#[test]
fn import_copies_once_and_remove_deletes_only_the_copy() {
    let f = Folders::new();
    let lib = Library::at(f.library());
    let original = f.0.path().join("Inter-Regular.ttf");
    copy("Inter-Regular.ttf", original.clone());

    let first = lib.import(&original).unwrap();
    assert_eq!((first.file.as_str(), first.already_there), ("Inter-Regular.ttf", false));
    assert_eq!(first.faces, ["Inter 400"]);
    assert!(lib.import(&original).unwrap().already_there);
    assert!(f.scan().find(&inter(400)).is_ok());

    // Another font under a taken name is refused and the library keeps what it had.
    copy("Inter-Medium.ttf", original.clone());
    assert!(matches!(lib.import(&original), Err(LibraryError::NameTaken(_))));
    assert!(f.scan().find(&inter(400)).is_ok());

    lib.remove("Inter-Regular.ttf").unwrap();
    assert!(original.is_file());
    assert!(f.scan().faces().is_empty());
    assert!(matches!(lib.remove("Inter-Regular.ttf"), Err(LibraryError::NotThere(_))));
}

#[test]
fn import_refuses_what_is_not_a_font() {
    let f = Folders::new();
    let lib = Library::at(f.library());
    let bad = f.0.path().join("bad.ttf");
    std::fs::write(&bad, "not a font").unwrap();
    assert!(matches!(lib.import(&bad), Err(LibraryError::NotAFont(_))));
    let text = f.0.path().join("font.txt");
    copy("Inter-Regular.ttf", text.clone());
    assert!(matches!(lib.import(&text), Err(LibraryError::NotAFont(_))));
    assert!(!f.library().exists());
}

#[test]
fn remove_never_leaves_the_library_folder() {
    let f = Folders::new();
    let outside = f.0.path().join("outside.ttf");
    copy("Inter-Regular.ttf", outside.clone());
    copy("Inter-Regular.ttf", f.library().join("sub/in.ttf"));
    let lib = Library::at(f.library());
    for name in ["../outside.ttf", outside.to_str().unwrap(), "sub/in.ttf", "./in.ttf", "..", "", "notes.txt"] {
        assert!(matches!(lib.remove(name), Err(LibraryError::BadName(_))), "{name}");
    }
    assert!(outside.is_file());
}

#[test]
fn a_broken_file_is_reported_and_does_not_hide_the_others() {
    let f = Folders::new();
    copy("Inter-Regular.ttf", f.project().join("good.ttf"));
    let whole = std::fs::read(bundled("Inter-Medium.ttf")).unwrap();
    std::fs::write(f.project().join("cut.ttf"), &whole[..200]).unwrap();
    std::fs::write(f.project().join("empty.otf"), "").unwrap();
    let index = f.scan();
    assert_eq!(index.faces().len(), 1);
    let names: Vec<_> = index.unreadable().iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(names, ["cut.ttf", "empty.otf"]);
}

#[test]
fn check_lists_every_missing_and_unembeddable_font() {
    let f = Folders::new();
    Tables::inter().write(&f.project().join("ok.ttf"));
    Tables::inter().os2(4, 500).os2(8, 2).write(&f.project().join("restricted.ttf"));
    let index = f.scan();
    let list = "format = 1\n[[font]]\nfamily = \"Inter\"\n[[font]]\nfamily = \"Inter\"\nweight = 500\n[[font]]\nfamily = \"Nope\"\nstyle = \"italic\"\n";
    let problems = Required::parse(list).unwrap().check(&index);
    assert!(matches!(problems[0], Problem::NotEmbeddable(..)) && matches!(problems[1], Problem::Missing(_)), "{problems:?}");
    let text: Vec<String> = problems.iter().map(ToString::to_string).collect();
    assert_eq!(text, ["Inter 500: not embeddable, the font declares: restricted", "Nope 400 italic: missing"]);
}

#[test]
fn a_font_that_declares_no_permission_is_not_embeddable() {
    let f = Folders::new();
    Tables::inter().without(b"OS/2").write(&f.project().join("x.ttf"));
    let index = f.scan();
    let e = index.faces()[0].details().unwrap().embedding;
    assert_eq!(e.permission, Permission::Undeclared);
    assert!(!e.allows_export());
}

#[test]
fn a_bad_list_is_refused() {
    let why = |s: &str| Required::parse(s).unwrap_err();
    assert!(why("format = 2\n[[font]]\nfamily = \"Inter\"\n").contains("format 2 is not supported"));
    assert!(why("format = 1\n").contains("no [[font]]"));
    assert!(why("format = 1\n[[font]]\nfamily = \"Inter\"\nwieght = 500\n").contains("wieght"));
    assert!(why("format = 1\n[[font]]\nfamily = \"Inter\"\nstyle = \"slanted\"\n").contains("font `Inter`: unknown style"));
}

/// What the OS has differs per machine: only that a scan works and marks its faces.
#[test]
fn a_system_scan_marks_its_faces() {
    let index = Index::scan(&Sources { system: true, ..Sources::default() });
    assert!(index.faces().iter().all(|f| f.origin == Origin::System && f.path.is_file()));
}
