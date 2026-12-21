// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal fonts`: reads the font index (ADR-024). Changing the library is a command
//! (`font.import`, `font.remove`), so the palette, command files and IPC do it the same way.
//!
//! ```text
//! hadal fonts list [--project DIR]
//! hadal fonts show FAMILY [--project DIR]
//! hadal fonts find FAMILY [--weight N] [--style STYLE] [--width WIDTH] [--project DIR]
//! hadal fonts check FILE        FILE's own folder is the project
//! ```
//!
//! A project's fonts are in `fonts/` in its folder. Exits 1 when a font is missing or may not
//! be embedded.

use font_library::{Index, Request, Required, Sources};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// `None`: the arguments are wrong, print usage.
pub fn run(library: Option<PathBuf>, args: &[String]) -> Option<ExitCode> {
    let (verb, rest) = args.split_first()?;
    let scan = |project: Option<&Path>| {
        let index = Index::scan(&Sources { project: project.map(|p| p.join("fonts")), library: library.clone(), system: true });
        for p in index.unreadable() {
            eprintln!("skipped {}: not a readable font", p.display());
        }
        index
    };
    let result = match verb.as_str() {
        "list" => {
            let o = Options::parse(rest, false)?;
            list(&scan(o.project.as_deref()));
            Ok(())
        }
        "show" => {
            let o = Options::parse(rest, true)?;
            if o.face_given {
                return None;
            }
            show(&scan(o.project.as_deref()), &o.request.family)
        }
        "find" => {
            let o = Options::parse(rest, true)?;
            find(&scan(o.project.as_deref()), &o.request)
        }
        "check" => {
            let [file] = rest else { return None };
            check(Path::new(file), scan)
        }
        _ => return None,
    };
    Some(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    })
}

struct Options {
    request: Request,
    /// Weight, style or width was given.
    face_given: bool,
    project: Option<PathBuf>,
}

impl Options {
    fn parse(args: &[String], takes_family: bool) -> Option<Options> {
        let mut args = args.iter();
        let family = if takes_family { args.next().filter(|f| !f.starts_with("--"))?.as_str() } else { "" };
        let mut o = Options { request: Request::new(family), face_given: false, project: None };
        while let Some(flag) = args.next() {
            let value = args.next()?;
            match flag.as_str() {
                "--project" => {
                    o.project = Some(value.into());
                    continue;
                }
                "--weight" if takes_family => o.request.weight = value.parse().ok()?,
                "--style" if takes_family => o.request.style = value.parse().ok()?,
                "--width" if takes_family => o.request.width = value.parse().ok()?,
                _ => return None,
            }
            o.face_given = true;
        }
        Some(o)
    }
}

fn list(index: &Index) {
    use std::io::Write;
    let row = |source: &str, weight: &str, style: &str, width: &str, family: &str, file: &str| {
        format!("{source:<8} {weight:<6} {style:<8} {width:<16} {family:<32} {file}\n")
    };
    let mut text = row("SOURCE", "WEIGHT", "STYLE", "WIDTH", "FAMILY", "FILE");
    for f in index.faces() {
        let (source, weight, file) = (f.origin.to_string(), f.weight.to_string(), f.path.display().to_string());
        text += &row(&source, &weight, &f.style.to_string(), &f.width.to_string(), &f.family, &file);
    }
    // Not `println!`, which panics when the reader stops early (`hadal fonts list | head`).
    let _ = std::io::stdout().write_all(text.as_bytes());
}

fn show(index: &Index, family: &str) -> Result<(), String> {
    let mut found = false;
    for f in index.family(family) {
        found = true;
        println!("{f}\n  source: {}\n  file: {}\n  index: {}", f.origin, f.path.display(), f.index);
        match f.details() {
            Ok(d) => {
                for a in &d.axes {
                    println!("  axis: {} {} to {}, default {}", a.tag, a.min, a.max, a.default);
                }
                println!("  embedding: {}", d.embedding);
                println!("  licence: {}", d.license.as_deref().unwrap_or("(none in the file)"));
                if let Some(url) = &d.license_url {
                    println!("  licence url: {url}");
                }
                println!("  sha256: {}", d.sha256);
            }
            Err(e) => println!("  unreadable: {e}"),
        }
    }
    if found { Ok(()) } else { Err(format!("{family}: no such font family")) }
}

fn find(index: &Index, request: &Request) -> Result<(), String> {
    let m = index.find(request).map_err(|e| e.to_string())?;
    println!("source: {}\nfile: {}\nindex: {}", m.face.origin, m.face.path.display(), m.face.index);
    for (tag, value) in &m.coords {
        println!("axis: {tag}={value}");
    }
    Ok(())
}

fn check(file: &Path, scan: impl Fn(Option<&Path>) -> Index) -> Result<(), String> {
    let at = |e: String| format!("{}: {e}", file.display());
    let text = std::fs::read_to_string(file).map_err(|e| at(e.to_string()))?;
    let required = Required::parse(&text).map_err(at)?;
    let problems = required.check(&scan(Some(file.parent().unwrap_or(Path::new("")))));
    if !problems.is_empty() {
        return Err(problems.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"));
    }
    println!("{} fonts found and embeddable", required.0.len());
    Ok(())
}
