// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `remora`: the asset browser on the command line.
//!
//! ```text
//! remora find DIR [-r] [-name PATTERN] [-type EXT]... [-min-rating N] [-tag TAG]... [-paths]
//! remora show FILE
//! remora rate N FILE...
//! remora tag TAG FILE...
//! remora untag TAG FILE...
//! remora --version
//! ```
//!
//! `find` lists a folder's files with their ratings and tags; `-r` goes into subfolders and
//! `-paths` prints paths only. A sidecar that cannot be read is reported on stderr and its file
//! counts as unrated and untagged; the exit code is then 1. Exit codes: 0 done, 1 error, 2 usage.

use abyss_hadal_remora::{Asset, Query, rate, scan, tag, untag};
use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage:
  remora find DIR [-r] [-name PATTERN] [-type EXT]... [-min-rating N] [-tag TAG]... [-paths]
  remora show FILE
  remora rate N FILE...
  remora tag TAG FILE...
  remora untag TAG FILE...
  remora --version";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(e: &str) -> ExitCode {
    eprintln!("error: {e}");
    ExitCode::FAILURE
}

/// Prints to stdout. A reader that went away (`remora find | head`) is not an error.
fn say(text: &str, code: ExitCode) -> ExitCode {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => fail(&format!("cannot write to stdout: {e}")),
        _ => code,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if abyss_hadal_log::wants_version(&args) {
        return say(&format!("{}\n", abyss_hadal_log::build_line("remora")), ExitCode::SUCCESS);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["find", dir, flags @ ..] => find(Path::new(dir), flags),
        ["show", file] => match Asset::read(Path::new(file)) {
            Ok(a) => say(&show(&a), if a.problem.is_some() { ExitCode::FAILURE } else { ExitCode::SUCCESS }),
            Err(e) => fail(&e),
        },
        ["rate", n, files @ ..] if !files.is_empty() => match n.parse() {
            Ok(n) => each(files, |p| rate(p, n)),
            Err(_) => usage(),
        },
        ["tag", t, files @ ..] if !files.is_empty() => each(files, |p| tag(p, t)),
        ["untag", t, files @ ..] if !files.is_empty() => each(files, |p| untag(p, t)),
        ["-h" | "--help"] => say(&format!("{USAGE}\n"), ExitCode::SUCCESS),
        _ => usage(),
    }
}

/// Changes every file, going on past a failure so one bad file does not hide the rest.
fn each(files: &[&str], f: impl Fn(&Path) -> Result<Asset, String>) -> ExitCode {
    let (mut out, mut code) = (String::new(), ExitCode::SUCCESS);
    for p in files {
        match f(Path::new(p)) {
            Ok(a) => out += &line(&a),
            Err(e) => code = fail(&e),
        }
    }
    say(&out, code)
}

fn find(dir: &Path, flags: &[&str]) -> ExitCode {
    let (mut q, mut recursive, mut paths) = (Query::default(), false, false);
    let mut rest = flags.iter();
    while let Some(f) = rest.next() {
        match *f {
            "-r" => recursive = true,
            "-paths" => paths = true,
            _ => {
                let Some(v) = rest.next() else { return usage() };
                match *f {
                    "-name" => match q.name(v) {
                        Ok(n) => q = n,
                        Err(e) => return fail(&e),
                    },
                    "-type" => q.types.push(v.to_string()),
                    "-tag" => q.tags.push(v.to_string()),
                    "-min-rating" => match v.parse() {
                        Ok(n) => q.min_rating = Some(n),
                        Err(_) => return usage(),
                    },
                    _ => return usage(),
                }
            }
        }
    }
    let listing = match scan(dir, recursive) {
        Ok(l) => l,
        Err(e) => return fail(&e),
    };
    let mut code = ExitCode::SUCCESS;
    for e in listing.assets.iter().filter(|a| q.matches_file(&a.path)).filter_map(|a| a.problem.as_ref()) {
        code = fail(e);
    }
    let mut out = String::new();
    for a in listing.assets.iter().filter(|a| q.matches(a)) {
        if paths {
            let _ = writeln!(out, "{}", a.path.display());
        } else {
            out += &line(a);
        }
    }
    say(&out, code)
}

/// `4  final, sea  shots/a.jpg`; `-` for no rating and no tags.
fn line(a: &Asset) -> String {
    let rating = if a.meta.rating == 0 { "-".into() } else { a.meta.rating.to_string() };
    let tags = if a.meta.tags.is_empty() { "-".into() } else { a.meta.tags.join(", ") };
    format!("{rating:<2}  {tags:<24}  {}\n", a.path.display())
}

fn show(a: &Asset) -> String {
    let mut s = format!("path    {}\nsize    {} bytes\nrating  {}\n", a.path.display(), a.size, a.meta.rating);
    let _ = writeln!(s, "tags    {}", a.meta.tags.join(", "));
    if let Some(p) = &a.problem {
        let _ = writeln!(s, "problem {p}");
    }
    s
}
