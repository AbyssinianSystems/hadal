// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal-guide`: checks the user guides and builds the docs site's source from them (ADR-038).
//!
//! ```text
//! hadal-guide check GUIDES       run every guide's commands headless
//! hadal-guide build GUIDES OUT   write an mdBook book to OUT, with screenshots; needs a display
//! ```
//!
//! `scripts/build-guides` does the whole build, `mdbook` included. `hadal` is found from
//! `HADAL_BIN`, then next to `hadal-guide`.

mod guide;
mod reference;
mod site;
mod theme;

use abyss_hadal_core::schema::Schema;
use guide::Guide;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const SUMMARY: &str = "SUMMARY.md";
/// The component gallery's page, without `.md`.
const GALLERY: &str = "component-gallery";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["check", guides] => check(guides.as_ref()),
        ["build", guides, out] => build(guides.as_ref(), out.as_ref()),
        _ => {
            eprintln!("usage:\n  hadal-guide check GUIDES\n  hadal-guide build GUIDES OUT");
            return ExitCode::from(2);
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Runs each guide's commands in a folder of its own, as one command file. What only a window can
/// check (crops, outlines) is left to `build`.
fn check(dir: &Path) -> Result<(), String> {
    let hadal = Hadal::find()?;
    let mut errs = vec![];
    for g in read(dir, &hadal.schema()?)? {
        let Some(text) = g.command_file() else { continue };
        let project = tempfile::tempdir().map_err(|e| format!("cannot create a folder: {e}"))?;
        copy_files(&g, dir, project.path())?;
        let file = project.path().join("guide.hcl");
        write(&file, &text)?;
        match hadal.run(&["run".as_ref(), &file]) {
            Ok(_) => println!("ok   {}", g.name),
            Err(e) => errs.push(format!("{}.md: {e}", g.name)),
        }
    }
    if errs.is_empty() { Ok(()) } else { Err(errs.join("\n")) }
}

fn build(dir: &Path, out: &Path) -> Result<(), String> {
    if out.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!("{} is not empty", out.display()));
    }
    let hadal = Hadal::find()?;
    let schema = hadal.schema()?;
    let src = out.join("src");
    let page = |path: PathBuf, text: &str| write(&src.join(path), &site::framed(text, &schema.build));
    for g in &read(dir, &schema)? {
        page(format!("{}.md", g.name).into(), &g.page())?;
        let Some(steps) = g.step_file() else { continue };
        copy_files(g, dir, &src.join("files").join(&g.name))?;
        // Beside its project files, which it names without a folder.
        let work = out.join("steps").join(&g.name);
        copy_files(g, dir, &work)?;
        let file = work.join("guide.steps.hcl");
        write(&file, &steps)?;
        let images = src.join("images").join(&g.name);
        let said = hadal.run(&["--steps".as_ref(), &file, "--out".as_ref(), &images]);
        print!("{}", said.map_err(|e| format!("{}.md: {e}", g.name))?);
    }
    let images = src.join("images/gallery");
    print!("{}", hadal.run(&["--gallery".as_ref(), &images])?);
    page(format!("{GALLERY}.md").into(), &site::gallery(&image_names(&images)?))?;
    let mut summary = read_text(&dir.join(SUMMARY))?;
    summary.push_str(&format!("\n# Reference\n\n- [Component gallery]({GALLERY}.md)\n"));
    for set in &schema.sets {
        summary.push_str(&format!("- [`{0}` commands](reference/{0}.md)\n", set.name));
        page(Path::new("reference").join(format!("{}.md", set.name)), &reference::page(&schema, set))?;
    }
    write(&src.join(SUMMARY), &summary)?;
    write(&out.join("book.toml"), &read_text(&dir.join("book.toml"))?)?;
    write(&out.join("hadal.css"), &theme::css()?)
}

/// Every page in `dir`, in file name order. The summary must list exactly those pages: mdBook leaves
/// a page it does not list out of the site without a word.
fn read(dir: &Path, schema: &Schema) -> Result<Vec<Guide>, String> {
    let entries = dir.read_dir().map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut pages = BTreeSet::new();
    for e in entries {
        let name = e.map_err(|e| format!("{}: {e}", dir.display()))?.file_name().to_string_lossy().into_owned();
        if name != SUMMARY
            && let Some(page) = name.strip_suffix(".md")
        {
            pages.insert(page.to_string());
        }
    }
    let summary = read_text(&dir.join(SUMMARY))?;
    let listed: BTreeSet<String> =
        summary.split("](").skip(1).filter_map(|l| l.split_once(".md)")).map(|(page, _)| page.to_string()).collect();
    let mut errs: Vec<String> = pages.difference(&listed).map(|p| format!("{SUMMARY}: does not list {p}.md")).collect();
    errs.extend(listed.difference(&pages).map(|p| format!("{SUMMARY}: lists {p}.md, which does not exist")));
    let mut guides = vec![];
    for p in pages {
        match Guide::parse(&p, &read_text(&dir.join(format!("{p}.md")))?, schema) {
            Ok(g) => guides.push(g),
            Err(e) => errs.extend(e.into_iter().map(|e| format!("{p}.md: {e}"))),
        }
    }
    if errs.is_empty() { Ok(guides) } else { Err(errs.join("\n")) }
}

/// The PNG files in `dir`, without `.png`, in name order.
fn image_names(dir: &Path) -> Result<Vec<String>, String> {
    let entries = dir.read_dir().map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut names: Vec<String> = entries.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".png").map(String::from)).collect();
    names.sort();
    if names.is_empty() { Err(format!("{}: the gallery is empty", dir.display())) } else { Ok(names) }
}

fn copy_files(g: &Guide, dir: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for f in g.files() {
        let from = dir.join(f);
        std::fs::copy(&from, to.join(f.file_name().unwrap_or_default()))
            .map_err(|e| format!("{}.md: cannot copy {}: {e}", g.name, from.display()))?;
    }
    Ok(())
}

fn read_text(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn write(p: &Path, text: &str) -> Result<(), String> {
    let parent = p.parent().unwrap_or(Path::new(""));
    std::fs::create_dir_all(parent).and_then(|()| std::fs::write(p, text)).map_err(|e| format!("{}: {e}", p.display()))
}

/// The `hadal` the guides run in, with folders of its own, so the user's settings stay out of it.
struct Hadal {
    exe: PathBuf,
    home: tempfile::TempDir,
}

impl Hadal {
    fn find() -> Result<Hadal, String> {
        let beside = || std::env::current_exe().ok().map(|e| e.with_file_name(format!("hadal{}", std::env::consts::EXE_SUFFIX)));
        let exe = std::env::var_os("HADAL_BIN").map(PathBuf::from).or_else(beside).unwrap_or_else(|| "hadal".into());
        let home = tempfile::tempdir().map_err(|e| format!("cannot create a folder: {e}"))?;
        Ok(Hadal { exe, home })
    }

    fn schema(&self) -> Result<Schema, String> {
        Schema::parse(&self.run(&["commands".as_ref(), "--json".as_ref()])?)
    }

    /// Its output, or everything it printed if it failed.
    fn run(&self, args: &[&Path]) -> Result<String, String> {
        let mut c = Command::new(&self.exe);
        // Screenshots have two pixels per logical one. `--steps` sees to that itself (ADR-037);
        // `--gallery` draws at the display's scale, which only X11 lets a program set.
        c.env("WINIT_X11_SCALE_FACTOR", "2");
        for (var, folder) in [("HADAL_CONFIG_DIR", "config"), ("HADAL_STATE_DIR", "state"), ("HADAL_CACHE_DIR", "cache")] {
            c.env(var, self.home.path().join(folder));
        }
        let o = c.args(args).output().map_err(|e| format!("cannot run {}: {e} (HADAL_BIN names it)", self.exe.display()))?;
        let said = String::from_utf8_lossy(&o.stdout).into_owned();
        if o.status.success() { Ok(said) } else { Err(said + &String::from_utf8_lossy(&o.stderr)) }
    }
}
