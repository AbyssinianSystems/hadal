// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal --steps`: runs a step file ([`abyss_hadal_core::steps`]) in the window and saves a
//! screenshot after each step that asks for one (ADR-037).
//!
//! Driven by the window's frames: size the window, run a step's commands, wait for the picture to
//! settle, find what to crop and outline, take the screenshot, go on. The first problem ends the
//! run, with the step named.

use super::{App, MENUS, Message, Palette, queue, save_png};
use abyss_hadal_core::steps::{Capture, Step};
use abyss_hadal_core::{Invocation, default_layout};
use iced::widget::selector::{self, Candidate, Target};
use iced::{Rectangle, Size, Task, window};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Every capture is this size, in logical pixels, at [`SCALE`].
const WINDOW: Size = Size::new(super::WINDOW.0, super::WINDOW.1);
const SCALE: f32 = 2.0;
/// Frames in a row with nothing owed before a capture. A step can change the canvas's size, which
/// changes the view, which asks for new tiles: one frame each.
const SETTLED: u32 = 10;
/// How long the window may take to reach its size, or a step to settle.
const PATIENCE: Duration = Duration::from_secs(60);

/// The widget id of a region a capture can crop to: `menu`, `palette` or a panel id.
pub fn region(name: &str) -> String {
    format!("region-{name}")
}

/// What to run, and where the outcome goes once the window has closed.
#[derive(Clone, Debug)]
pub struct Plan {
    steps: Vec<Step>,
    project: PathBuf,
    out: PathBuf,
    outcome: Arc<Mutex<Option<Result<(), String>>>>,
}

impl Plan {
    /// Refuses menus and regions that do not exist. `out` must exist.
    pub fn new(steps: Vec<Step>, project: PathBuf, out: PathBuf) -> Result<Plan, String> {
        let layout = default_layout();
        let mut regions = vec!["window", "menu", "palette"];
        regions.extend(layout.panels());
        let mut errs = vec![];
        for s in &steps {
            let Some(c) = &s.capture else { continue };
            if let Some(m) = c.menu.as_deref().filter(|m| menu(m).is_none()) {
                errs.push(format!("step \"{}\": no menu `{m}` (there are {})", s.name, MENUS.join(", ")));
            }
            if let Some(r) = c.crop.as_deref().filter(|r| !regions.contains(r)) {
                errs.push(format!("step \"{}\": cannot crop to `{r}` (use one of {})", s.name, regions.join(", ")));
            }
        }
        if errs.is_empty() { Ok(Plan { steps, project, out, outcome: Arc::default() }) } else { Err(errs.join("\n")) }
    }

    /// How the run went. An error if the window closed before the last step.
    pub fn outcome(&self) -> Result<(), String> {
        self.outcome.lock().unwrap().take().unwrap_or_else(|| Err("the window closed before the last step".into()))
    }
}

fn menu(name: &str) -> Option<usize> {
    MENUS.iter().position(|m| m.eq_ignore_ascii_case(name))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// Waiting for the first frame, to ask the display's scale.
    Opening,
    /// Waiting for the window to reach its size.
    Sizing,
    /// Counting quiet frames after a step.
    Settling,
    /// An answer (scale, size, widgets or pixels) is on its way: frames do nothing.
    Asked,
}

pub struct Run {
    plan: Plan,
    /// The step now showing.
    at: usize,
    phase: Phase,
    quiet: u32,
    since: Instant,
    /// Where to crop and outline, between finding the widgets and getting the pixels.
    marks: Marks,
    /// The capture opened the palette, so it closes it too.
    opened_palette: bool,
    /// iced's scale on top of the display's, so that the two make [`SCALE`].
    pub scale: f32,
}

#[derive(Clone, Debug)]
pub enum Msg {
    /// The display's own scale.
    Display(f32),
    /// The window's size in logical pixels.
    Sized(Size),
    Found(Vec<Target>),
    Shot(window::Screenshot),
}

impl Run {
    pub fn new(plan: Plan) -> Run {
        Run {
            plan,
            at: 0,
            phase: Phase::Opening,
            quiet: 0,
            since: Instant::now(),
            marks: Marks::default(),
            opened_palette: false,
            scale: 1.0,
        }
    }

    fn step(&self) -> &Step {
        &self.plan.steps[self.at]
    }

    fn end(&mut self, r: Result<(), String>) -> Task<Message> {
        self.phase = Phase::Asked;
        *self.plan.outcome.lock().unwrap() = Some(r);
        iced::exit()
    }

    /// Ends the run with an error that names the step.
    fn fail(&mut self, why: impl std::fmt::Display) -> Task<Message> {
        let e = format!("step {} \"{}\": {why}", self.at + 1, self.step().name);
        self.end(Err(e))
    }
}

fn ask(m: fn(Msg) -> Message) -> impl Fn(Msg) -> Message {
    m
}

pub(super) fn frame(app: &mut App) -> Task<Message> {
    let owed = app.canvas_pending.load(Ordering::Relaxed);
    let Some(run) = &mut app.steps else { return Task::none() };
    let to = ask(Message::Steps);
    match run.phase {
        Phase::Asked => Task::none(),
        Phase::Opening => {
            run.phase = Phase::Asked;
            window::latest().and_then(window::scale_factor).map(move |s| to(Msg::Display(s)))
        }
        // The new scale holds from this frame on. Asked again until it is so: a window manager
        // may take a while, or size the window itself first.
        Phase::Sizing => {
            run.phase = Phase::Asked;
            let resize = window::latest().and_then(|id| window::resize::<Message>(id, WINDOW));
            resize.chain(window::latest().and_then(window::size).map(move |s| to(Msg::Sized(s))))
        }
        Phase::Settling => {
            run.quiet = if owed == 0 { run.quiet + 1 } else { 0 };
            if run.quiet < SETTLED {
                return if run.since.elapsed() > PATIENCE { run.fail("the canvas did not finish drawing") } else { Task::none() };
            }
            if run.step().capture.is_none() {
                return next(app);
            }
            run.phase = Phase::Asked;
            selector::find_all(|c: Candidate<'_>| Some(Target::from(c))).map(move |t| to(Msg::Found(t)))
        }
    }
}

pub(super) fn update(app: &mut App, m: Msg) -> Task<Message> {
    let palette_open = app.shell.palette_open();
    let Some(run) = &mut app.steps else { return Task::none() };
    match m {
        Msg::Display(scale) => {
            run.scale = SCALE / scale;
            run.phase = Phase::Sizing;
            Task::none()
        }
        Msg::Sized(size) => {
            if (size.width - WINDOW.width).abs() < 0.5 && (size.height - WINDOW.height).abs() < 0.5 {
                return start(app);
            }
            if run.since.elapsed() > PATIENCE {
                let (w, h) = (WINDOW.width * SCALE, WINDOW.height * SCALE);
                return run.end(Err(format!("the window did not reach {w}x{h} pixels; is the screen large enough?")));
            }
            run.phase = Phase::Sizing;
            Task::none()
        }
        Msg::Found(targets) => {
            let overlay = if app.menu_open.is_some() { Some("menu") } else { palette_open.then_some("palette") };
            let Some(capture) = &run.step().capture else { return Task::none() };
            match find(&targets, capture, overlay) {
                Ok(marks) => run.marks = marks,
                Err(e) => return run.fail(e),
            }
            let to = ask(Message::Steps);
            window::latest().and_then(window::screenshot).map(move |s| to(Msg::Shot(s)))
        }
        Msg::Shot(shot) => {
            let want = [(WINDOW.width * SCALE) as u32, (WINDOW.height * SCALE) as u32];
            if [shot.size.width, shot.size.height] != want {
                return run.fail(format!("the window changed size to {}x{} pixels", shot.size.width, shot.size.height));
            }
            let Some(capture) = &run.step().capture else { return Task::none() };
            let path = run.plan.out.join(format!("{}.png", capture.name));
            let t = &app.look.t;
            let line = Line { color: t.color.accent, width: t.focus.ring_width, gap: t.focus.ring_offset, radius: t.radius.md };
            let saved = Pixels { width: want[0], height: want[1], rgba: shot.rgba.to_vec() }.marked(&run.marks, &line);
            if let Err(e) = save_png(&path, &window::Screenshot::new(saved.rgba, Size::new(saved.width, saved.height), SCALE)) {
                return run.fail(format!("cannot save {}: {e}", path.display()));
            }
            println!("ok   {}: {}", run.step().name, path.display());
            next(app)
        }
    }
}

/// Puts back what the capture opened, then goes to the next step or ends the run.
fn next(app: &mut App) -> Task<Message> {
    app.menu_open = None;
    let Some(run) = &mut app.steps else { return Task::none() };
    if std::mem::take(&mut run.opened_palette)
        && let Err(e) = app.shell.run(&Invocation::new("palette.close"))
    {
        return run.fail(e);
    }
    if run.at + 1 == run.plan.steps.len() {
        return run.end(Ok(()));
    }
    run.at += 1;
    start(app)
}

/// Runs the current step's commands and opens what its capture shows. Each command waits for the
/// work it starts, as in a headless run, so a job that fails is a command that fails.
fn start(app: &mut App) -> Task<Message> {
    let palette_was_open = app.shell.palette_open();
    let Some(run) = &mut app.steps else { return Task::none() };
    let step = run.step().clone();
    // The renderer sets it again if the canvas is still showing.
    app.canvas_pending.store(0, Ordering::Relaxed);
    let reply = app.shell.run_all(&step.commands, Some(&run.plan.project));
    if !reply.ok {
        return run.fail(reply.lines().join("\n"));
    }
    if app.shell.quit_requested() {
        return run.fail("a step cannot quit the app");
    }
    if let Some(c) = &step.capture {
        app.menu_open = c.menu.as_deref().and_then(menu);
        if c.palette.is_some() && !app.shell.palette_open() {
            if let Err(e) = app.shell.run(&Invocation::new("palette.open")) {
                return run.fail(e);
            }
            run.opened_palette = true;
        }
    }
    run.phase = Phase::Settling;
    run.quiet = 0;
    run.since = Instant::now();
    if app.shell.palette_open() && !palette_was_open {
        app.palette = Palette::default();
    }
    if let Some(text) = step.capture.and_then(|c| c.palette) {
        app.palette.query = text;
        app.palette.selected = 0;
    }
    // As the GUI's own path to the shell leaves the status bar, the panes and the queue.
    if let Some(last) = reply.results.iter().rfind(|r| !r.command.starts_with("palette.")) {
        app.set_status(last.message.clone(), false);
    }
    app.sync_layout();
    app.queue.snap = queue::load(app.shell.queue().as_ref(), app.queue.pick);
    Task::none()
}

/// Parts of the window, in logical pixels. No `crop` is all of it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Marks {
    crop: Option<Rectangle>,
    outline: Option<Rectangle>,
}

/// Finds what `c` crops to and outlines among the window's widgets, which come in drawing order,
/// parents first. `overlay` is the region open on top of the rest, if any: a label is looked for
/// only there, as a click could only land there.
fn find(widgets: &[Target], c: &Capture, overlay: Option<&str>) -> Result<Marks, String> {
    let bounds = |name: &str| {
        let id = Some(iced::widget::Id::from(region(name)));
        // A panel is two widgets with one id: its tab bar and its body.
        widgets
            .iter()
            .filter(|t| matches!(t, Target::Container { id: i, .. } if *i == id))
            .filter_map(Target::visible_bounds)
            .reduce(|a, b| a.union(&b))
            .ok_or_else(|| format!("`{name}` is not showing"))
    };
    let crop = c.crop.as_deref().map(bounds).transpose()?;
    let Some(label) = &c.outline else { return Ok(Marks { crop, outline: None }) };
    let within = match overlay {
        Some(o) => Some(bounds(o)?),
        None => crop,
    };
    let mut hits = vec![];
    for (i, t) in widgets.iter().enumerate() {
        let (Target::Text { content, .. } | Target::TextInput { content, .. }) = t else { continue };
        let Some(b) = t.visible_bounds().filter(|b| content == label && within.is_none_or(|w| w.contains(b.center()))) else { continue };
        hits.push(match t {
            Target::TextInput { .. } => b,
            // The button (or other box) the label sits in: the smallest one drawn around it.
            _ => widgets[..i]
                .iter()
                .filter(|p| matches!(p, Target::Container { .. }))
                .filter_map(Target::visible_bounds)
                .filter(|p| p.contains(b.center()) && p.width >= b.width && p.height >= b.height)
                .min_by(|p, q| p.area().total_cmp(&q.area()))
                .unwrap_or(b),
        });
    }
    match hits.as_slice() {
        [one] => Ok(Marks { crop, outline: Some(*one) }),
        [] => Err(format!("nothing labelled \"{label}\" is showing{}", if within.is_some() { " there" } else { "" })),
        many => Err(format!("{} things are labelled \"{label}\"; crop to the region that holds the one meant", many.len())),
    }
}

/// How an outline looks, in logical pixels: the focus ring's tokens.
struct Line {
    color: design_tokens::Rgba,
    width: f32,
    gap: f32,
    radius: f32,
}

struct Pixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Pixels {
    /// Draws the outline, then crops. The crop grows to keep the whole outline in.
    fn marked(mut self, m: &Marks, line: &Line) -> Pixels {
        let ring = m.outline.map(|o| o.expand(line.gap + line.width));
        if let Some(r) = ring {
            self.stroke(r * SCALE, line.width * SCALE, (line.radius + line.gap) * SCALE, [line.color.r, line.color.g, line.color.b]);
        }
        let Some(crop) = m.crop else { return self };
        let crop = ring.map_or(crop, |r| crop.union(&r)) * SCALE;
        let [x0, y0, x1, y1] = self.inside(crop);
        let row = |y: u32| {
            let at = |x: u32| (y as usize * self.width as usize + x as usize) * 4;
            &self.rgba[at(x0)..at(x1)]
        };
        Pixels { width: x1 - x0, height: y1 - y0, rgba: (y0..y1).flat_map(row).copied().collect() }
    }

    /// `r` as whole pixels, clipped to the image: left, top, right, bottom.
    fn inside(&self, r: Rectangle) -> [u32; 4] {
        let clip = |v: f32, max: u32| (v.round().max(0.0) as u32).min(max);
        [clip(r.x, self.width), clip(r.y, self.height), clip(r.x + r.width, self.width), clip(r.y + r.height, self.height)]
    }

    /// Draws a rounded frame `width` thick just inside `r`.
    fn stroke(&mut self, r: Rectangle, width: f32, radius: f32, color: [u8; 3]) {
        let (c, half) = (r.center(), [r.width / 2.0, r.height / 2.0]);
        let radius = radius.min(half[0]).min(half[1]);
        let [x0, y0, x1, y1] = self.inside(r.expand(1.0));
        for y in y0..y1 {
            for x in x0..x1 {
                // Distance from the pixel's middle to the frame's outer edge, negative inside.
                let q = [(x as f32 + 0.5 - c.x).abs() - half[0] + radius, (y as f32 + 0.5 - c.y).abs() - half[1] + radius];
                let d = q[0].max(q[1]).min(0.0) + q[0].max(0.0).hypot(q[1].max(0.0)) - radius;
                let cover = (0.5 - d).clamp(0.0, 1.0) * (0.5 + d + width).clamp(0.0, 1.0);
                let at = (y as usize * self.width as usize + x as usize) * 4;
                for (px, ink) in self.rgba[at..at + 3].iter_mut().zip(color) {
                    *px = (*px as f32 + (ink as f32 - *px as f32) * cover).round() as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle { x, y, width, height }
    }

    fn capture(crop: Option<&str>, outline: Option<&str>) -> Capture {
        Capture { name: "x".into(), crop: crop.map(Into::into), outline: outline.map(Into::into), ..Capture::default() }
    }

    /// Every widget of the shell's window, as the running window reports them.
    fn widgets(app: &App) -> Vec<Target> {
        let found = Arc::new(Mutex::new(vec![]));
        let seen = found.clone();
        // Matches nothing, so it sees every widget.
        let all = move |c: Candidate<'_>| -> Option<Target> {
            seen.lock().unwrap().push(Target::from(c));
            None
        };
        assert!(iced_test::simulator(app.view()).find(all).is_err());
        found.lock().unwrap().clone()
    }

    #[test]
    fn regions_and_labels_are_found_in_the_real_window() {
        let mut app = super::super::tests::app_with(Default::default());
        let all = widgets(&app);
        let m = find(&all, &capture(Some("properties"), None), None).unwrap();
        let panel = m.crop.unwrap();
        let tab = find(&all, &capture(None, Some("Properties")), None).unwrap().outline.unwrap();
        assert!(panel.contains(tab.center()), "the crop holds the panel's tab bar: {panel:?} {tab:?}");
        assert!(panel.height > tab.height * 3.0, "and its body: {panel:?}");

        let e = |c: Capture| find(&all, &c, None).unwrap_err();
        assert_eq!(e(capture(Some("menu"), None)), "`menu` is not showing");
        assert_eq!(e(capture(None, Some("Nope"))), "nothing labelled \"Nope\" is showing");
        assert_eq!(e(capture(Some("properties"), Some("File"))), "nothing labelled \"File\" is showing there");

        // With a menu open, its items are found and the same labels behind it are not.
        app.menu_open = menu("edit");
        let all = widgets(&app);
        let m = find(&all, &capture(Some("menu"), Some("Undo")), Some("menu")).unwrap();
        assert!(m.crop.unwrap().contains(m.outline.unwrap().center()));
        assert!(find(&all, &capture(None, Some("Properties")), Some("menu")).is_err());
    }

    #[test]
    fn a_plan_refuses_menus_and_regions_that_do_not_exist() {
        let step = |c: Capture| Step { name: "s".into(), commands: vec![], capture: Some(c) };
        let plan = |c| Plan::new(vec![step(c)], PathBuf::new(), PathBuf::new());
        assert!(plan(capture(Some("canvas"), None)).is_ok());
        assert!(plan(capture(Some("sidebar"), None)).unwrap_err().contains("cannot crop to `sidebar`"));
        let c = Capture { menu: Some("Fiel".into()), ..capture(None, None) };
        assert!(plan(c).unwrap_err().contains("no menu `Fiel`"));
        let unfinished = plan(capture(None, None)).unwrap();
        assert!(unfinished.outcome().unwrap_err().contains("closed before"));
    }

    #[test]
    fn a_failed_command_ends_the_run_and_names_the_step() {
        let mut app = super::super::tests::app_with(Default::default());
        let step = |name: &str, id: &str| Step { name: name.into(), commands: vec![Invocation::new(id)], capture: None };
        let plan = Plan::new(vec![step("Fine", "layout.reset"), step("Too soon", "history.undo")], PathBuf::new(), PathBuf::new()).unwrap();
        app.steps = Some(Run::new(plan.clone()));
        let _ = update(&mut app, Msg::Sized(WINDOW));
        for _ in 0..SETTLED {
            let _ = frame(&mut app);
        }
        let e = plan.outcome().unwrap_err();
        assert!(e.starts_with("step 2 \"Too soon\": FAIL history.undo"), "{e}");
    }

    #[test]
    fn outlines_and_crops_are_cut_from_the_pixels() {
        let line = Line { color: design_tokens::Rgba::parse("#FF0000").unwrap(), width: 1.0, gap: 1.0, radius: 0.0 };
        let black = || Pixels { width: 40, height: 40, rgba: [0, 0, 0, 255].repeat(1600) };
        let red = |p: &Pixels, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize];
        // Logical 5..10 is pixels 10..20; the gap and the line are 2 pixels each.
        let marks = Marks { crop: None, outline: Some(rect(5.0, 5.0, 5.0, 5.0)) };
        let p = black().marked(&marks, &line);
        assert_eq!([red(&p, 5, 15), red(&p, 6, 15), red(&p, 7, 15), red(&p, 8, 15)], [0, 255, 255, 0]);
        assert_eq!([red(&p, 21, 15), red(&p, 22, 15), red(&p, 23, 15), red(&p, 24, 15)], [0, 255, 255, 0]);

        let p = black().marked(&Marks { crop: Some(rect(5.0, 5.0, 4.0, 2.0)), ..marks }, &line);
        assert_eq!((p.width, p.height, p.rgba.len()), (18, 18, 18 * 18 * 4), "the crop grows to hold the outline");
        let p = black().marked(&Marks { crop: Some(rect(15.0, -5.0, 90.0, 10.0)), outline: None }, &line);
        assert_eq!((p.width, p.height), (10, 10), "clipped to the window");
    }
}
