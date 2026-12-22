// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! One guide: Markdown with parts of a step file (ADR-037) in its code blocks.
//!
//! - A `hadal-guide` block holds the step file's `hadal` and `project` blocks. It is not shown.
//! - A `hadal-step` block holds the inside of a `step`, named after the heading above it. The site
//!   shows its screenshot and its commands there.
//! - In the text, `{{command ID}}`, `{{shortcut ID}}` and `{{menu ID}}` become a command's title,
//!   shortcut and menu path.

use abyss_hadal_core::schema::{CommandSchema, Schema};
use abyss_hadal_core::steps::{self, StepFile};
use abyss_hadal_core::{Invocation, recipe};
use std::path::PathBuf;

const HEADER: &str = "hadal-guide";
const STEP: &str = "hadal-step";

#[derive(Debug)]
pub struct Guide {
    /// The file's name, without `.md`.
    pub name: String,
    parts: Vec<Part>,
    /// The inside of each step, as written.
    bodies: Vec<String>,
    /// `None` for a page with no steps.
    steps: Option<StepFile>,
}

#[derive(Debug)]
enum Part {
    /// A line, placeholders filled in.
    Text(String),
    /// A step, by index.
    Step(usize),
}

/// A code block being read.
struct Fence {
    mark: char,
    len: usize,
    kind: Kind,
    line: usize,
}

enum Kind {
    Header,
    Step,
    /// Any other language: left as it is.
    Plain,
}

impl Guide {
    /// On failure, every problem found.
    pub fn parse(name: &str, md: &str, schema: &Schema) -> Result<Guide, Vec<String>> {
        let (mut parts, mut bodies, mut errs) = (vec![], Vec::<String>::new(), vec![]);
        // The step file, with every other line of the page left blank, so that the parser's line
        // numbers are the page's.
        let mut source = String::new();
        let mut names: Vec<String> = vec![];
        let mut heading = String::new();
        let mut open: Option<Fence> = None;
        for (i, line) in md.lines().enumerate() {
            let at = i + 1;
            if let Some(f) = &open {
                let closes = fence(line).is_some_and(|(m, n, info)| m == f.mark && n >= f.len && info.is_empty());
                match (&f.kind, closes) {
                    (Kind::Plain, _) => parts.push(Part::Text(line.into())),
                    (Kind::Header, false) => source.push_str(line),
                    (Kind::Header, true) => {}
                    (Kind::Step, false) => {
                        source.push_str(line);
                        let body = bodies.last_mut().expect("the step is open");
                        body.push_str(line);
                        body.push('\n');
                    }
                    (Kind::Step, true) => source.push('}'),
                }
                if closes {
                    open = None;
                }
            } else if let Some((mark, len, info)) = fence(line) {
                let kind = match info {
                    HEADER => Kind::Header,
                    STEP => {
                        if heading.is_empty() {
                            errs.push(format!("line {at}: a step needs a heading above it, for its name"));
                        }
                        let (mut step, mut n) = (heading.clone(), 1);
                        while names.contains(&step) {
                            n += 1;
                            step = format!("{heading} ({n})");
                        }
                        source.push_str(&open_step(&step));
                        names.push(step);
                        parts.push(Part::Step(bodies.len()));
                        bodies.push(String::new());
                        Kind::Step
                    }
                    _ => {
                        parts.push(Part::Text(line.into()));
                        Kind::Plain
                    }
                };
                open = Some(Fence { mark, len, kind, line: at });
            } else {
                if let Some(h) = line.strip_prefix('#').map(|l| l.trim_start_matches('#')).filter(|l| l.starts_with(' ')) {
                    heading = h.trim().into();
                    if h.contains("{{") {
                        errs.push(format!("line {at}: a heading takes no `{{{{...}}}}`: it names the step"));
                    }
                }
                match fill(line, schema) {
                    Ok(l) => parts.push(Part::Text(l)),
                    Err(e) => errs.push(format!("line {at}: {e}")),
                }
            }
            source.push('\n');
        }
        if let Some(f) = open {
            errs.push(format!("line {}: the code block has no end", f.line));
        }
        if !errs.is_empty() {
            return Err(errs);
        }
        let steps = if source.trim().is_empty() { None } else { Some(steps::parse(&source).map_err(|e| vec![e])?) };
        Ok(Guide { name: name.into(), parts, bodies, steps })
    }

    /// The files its project starts with, relative to the guide.
    pub fn files(&self) -> &[PathBuf] {
        self.steps.as_ref().map_or(&[], |s| &s.files)
    }

    /// The step file to take the screenshots with. It expects the project files beside it.
    pub fn step_file(&self) -> Option<String> {
        let s = self.steps.as_ref()?;
        let files: Vec<String> = file_names(s).iter().map(|f| format!("{f:?}")).collect();
        let mut out = format!("{}\nproject {{\n  files = [{}]\n}}\n", recipe::encode_pins(&s.pins), files.join(", "));
        for (step, body) in s.steps.iter().zip(&self.bodies) {
            out.push_str(&format!("\n{}\n{body}}}\n", open_step(&step.name)));
        }
        Some(out)
    }

    /// Every step's commands as one command file; `None` if there are none.
    pub fn command_file(&self) -> Option<String> {
        let s = self.steps.as_ref()?;
        let all: Vec<Invocation> = s.steps.iter().flat_map(|s| s.commands.iter().cloned()).collect();
        (!all.is_empty()).then(|| recipe::encode_commands(&s.pins, &all))
    }

    /// The page for the site.
    pub fn page(&self) -> String {
        let mut out = String::new();
        for p in &self.parts {
            match (p, &self.steps) {
                (Part::Step(i), Some(s)) => {
                    let step = &s.steps[*i];
                    if let Some(c) = &step.capture {
                        // `2x`: a screenshot has two pixels per logical one (ADR-037), so a crop
                        // shows at the size it has in the window. The link opens it whole.
                        let image = format!("images/{}/{}.png", self.name, c.name);
                        out.push_str(&format!(
                            "<a href=\"{image}\"><img src=\"{image}\" srcset=\"{image} 2x\" alt=\"{}\"></a>\n\n",
                            attribute(&step.name)
                        ));
                    }
                    if !step.commands.is_empty() {
                        out.push_str(&folded("This step as a command file", "", &recipe::encode_commands(&s.pins, &step.commands)));
                    }
                }
                (Part::Text(l), _) => {
                    out.push_str(l);
                    out.push('\n');
                }
                (Part::Step(_), None) => unreachable!("a page with a step has a step file"),
            }
        }
        if let (Some(s), Some(text)) = (&self.steps, self.command_file()) {
            let links: Vec<String> = file_names(s).iter().map(|f| format!("[{f}](files/{}/{f})", self.name)).collect();
            let beside = if links.is_empty() { String::new() } else { format!(" next to {}", links.join(", ")) };
            let how = format!("Save this as `guide.hcl`{beside}, then run `hadal run guide.hcl`.\n\n");
            out.push_str("\n## All of it at once\n\n");
            out.push_str(&folded("This guide as a command file", &how, &text));
        }
        out
    }
}

fn file_names(s: &StepFile) -> Vec<String> {
    s.files.iter().filter_map(|f| f.file_name()).map(|f| f.to_string_lossy().into_owned()).collect()
}

fn attribute(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
}

fn open_step(name: &str) -> String {
    format!("step {name:?} {{")
}

fn folded(title: &str, intro: &str, hcl: &str) -> String {
    format!("<details>\n<summary>{title}</summary>\n\n{intro}```hcl\n{}\n```\n\n</details>\n", hcl.trim_end())
}

/// A line that opens or closes a code block: its character, how many, and what follows.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let l = line.trim();
    let mark = l.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let info = l.trim_start_matches(mark);
    let len = l.len() - info.len();
    // Three backticks around text on one line are inline code.
    (len >= 3 && !info.contains(mark)).then(|| (mark, len, info.trim()))
}

/// Fills in a line's placeholders from the registry.
fn fill(line: &str, schema: &Schema) -> Result<String, String> {
    let mut parts = line.split("{{");
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        let (inside, after) = p.split_once("}}").ok_or("`{{` without `}}`")?;
        let (what, id) = inside.trim().split_once(' ').ok_or_else(|| format!("`{{{{{inside}}}}}` names no command"))?;
        let id = id.trim();
        let c = schema.commands.iter().find(|c| c.id == id).ok_or_else(|| format!("unknown command `{id}`"))?;
        out.push_str(&match what {
            "command" => format!("[**{}**](reference/{}.md#{id})", c.title, c.set),
            "shortcut" => shortcut(c).ok_or_else(|| format!("`{id}` has no shortcut"))?,
            "menu" => format!("**{} > {}**", c.menu.as_deref().ok_or_else(|| format!("`{id}` is in no menu"))?, c.title),
            other => return Err(format!("unknown placeholder `{other}` (use command, shortcut or menu)")),
        });
        out.push_str(after);
    }
    Ok(out)
}

/// A command's shortcut for every OS.
pub fn shortcut(c: &CommandSchema) -> Option<String> {
    let s = c.shortcut.as_ref()?;
    Some(match s.strip_prefix("Mod+") {
        Some(key) => format!("<kbd>Ctrl+{key}</kbd> (<kbd>Cmd+{key}</kbd> on macOS)"),
        None => format!("<kbd>{s}</kbd>"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Schema {
        Schema::parse(
            r#"{"ipc": 1, "build": "x", "apps": [], "sets": [{"name": "stub", "version": 1, "oldest": 1}], "commands": [
                {"id": "stub.invert", "set": "stub", "title": "Invert", "menu": "Image", "shortcut": "Mod+I", "needs_document": true, "params": []},
                {"id": "stub.plain", "set": "stub", "title": "Plain", "needs_document": true, "params": []}]}"#,
        )
        .unwrap()
    }

    const GUIDE: &str = r##"# Title

```hadal-guide
hadal {
  required_commands {
    stub = 1
  }
}
project {
  files = ["../in/photo.hstb"]
}
```

## Say "invert"

Press {{shortcut stub.invert}} or choose {{menu stub.invert}}.

```hadal-step
command "stub.invert" {}
capture "inverted" {
  outline = "Invert"
}
```

```hadal-step
command "stub.plain" {}
```

````markdown
```hadal-step
{{shown as written}}
```
````
"##;

    #[test]
    fn a_guide_becomes_a_page_a_step_file_and_a_command_file() {
        let g = Guide::parse("one", GUIDE, &schema()).unwrap();
        let page = g.page();
        assert!(page.contains("Press <kbd>Ctrl+I</kbd> (<kbd>Cmd+I</kbd> on macOS) or choose **Image > Invert**."), "{page}");
        assert!(
            page.contains(r#"<img src="images/one/inverted.png" srcset="images/one/inverted.png 2x" alt="Say &quot;invert&quot;">"#),
            "{page}"
        );
        assert!(page.contains("[photo.hstb](files/one/photo.hstb)"), "{page}");
        assert!(page.contains("```hadal-step\n{{shown as written}}\n```\n````"), "{page}");
        assert!(!page.contains("hadal-guide") && !page.contains("outline"), "{page}");
        // Two steps and the whole guide, each a command file that parses.
        let files: Vec<&str> = page.split("```hcl\n").skip(1).map(|p| p.split("```").next().unwrap()).collect();
        let counts: Vec<usize> = files.iter().map(|f| recipe::parse(f).unwrap().commands.len()).collect();
        assert_eq!(counts, [1, 1, 2]);

        let steps = steps::parse(&g.step_file().unwrap()).unwrap();
        assert_eq!(steps.files, [PathBuf::from("photo.hstb")], "beside the step file");
        let names: Vec<&str> = steps.steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Say \"invert\"", "Say \"invert\" (2)"]);
        assert_eq!(steps.steps, g.steps.unwrap().steps);
    }

    #[test]
    fn a_page_without_steps_is_left_alone() {
        let g = Guide::parse("intro", "# Hi\n\nSee [one](one.md).\n", &schema()).unwrap();
        assert_eq!(g.page(), "# Hi\n\nSee [one](one.md).\n");
        assert!(g.step_file().is_none() && g.command_file().is_none());
    }

    #[test]
    fn problems_name_the_line_in_the_guide() {
        let cases = [
            ("# A\n{{command stub.gone}}", "line 2: unknown command `stub.gone`"),
            ("{{shortcut stub.plain}}", "line 1: `stub.plain` has no shortcut"),
            ("{{menu stub.plain}}", "line 1: `stub.plain` is in no menu"),
            ("{{title stub.plain}}", "line 1: unknown placeholder `title`"),
            ("{{command stub.plain", "line 1: `{{` without `}}`"),
            ("# {{command stub.plain}}", "line 1: a heading takes no"),
            ("```hadal-step\n```", "line 1: a step needs a heading"),
            ("# A\n\n```hadal-step", "line 3: the code block has no end"),
            ("# A\n\n```hadal-step\ncommand = = \n```", "in line 4,"),
            ("# A\n```hadal-step\nzoom {}\n```", "\"A\": unknown block `zoom`"),
        ];
        for (md, want) in cases {
            let e = Guide::parse("x", md, &schema()).unwrap_err().join("\n");
            assert!(e.contains(want), "{md}\n{e}");
        }
    }
}
