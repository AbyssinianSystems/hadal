// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The iced front end. It owns no behaviour: every user action becomes a command
//! [`Invocation`] passed to [`Shell::run`], the same call headless command files make. What
//! stays here is purely presentational state (the palette's query, a text field's draft).

mod brush;
mod colour;
mod crop;
mod dock;
mod doctabs;
mod drops;
pub mod frames;
mod gallery;
mod loads;
mod paint_bench;
mod painting;
mod palette;
mod panels;
mod pen;
mod queue;
mod remora;
mod select;
mod settings;
mod sheet;
pub mod steps;
mod style;
mod tabdrag;
mod tabstrip;
mod unsaved;
mod viewport;

use abyss_hadal_app::ExportType;
use abyss_hadal_core::frames::Frames;
use abyss_hadal_core::{Config, Done, Invocation, Job, ParamKind, Shell, Value, View, panel_title};
use abyss_hadal_log::TIMING_TARGET;
use command_registry::{Key, Shortcut};
use design_tokens::{Rgba, Tokens};
use dock::Panes;
use dock_layout::Layout;
use gpu_canvas::render::Checker;
use iced::widget::{Space, button, column, container, mouse_area, pane_grid, row, scrollable, shader, stack, text, tooltip};
use iced::{Alignment, Element, Length, Subscription, Task, keyboard, mouse, window};
use palette::Palette;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use style::Look;

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// File to open at start.
    pub open: Option<PathBuf>,
    /// Command file to run at start, through the same path as headless `hadal run`.
    pub run: Option<PathBuf>,
    /// Open the palette with this query at start.
    pub palette: Option<String>,
    /// Open this top-level menu at start (for screenshots).
    pub menu: Option<String>,
    /// Save an in-app screenshot to this PNG after the first frames, then exit.
    pub shot: Option<PathBuf>,
    /// Open the 100 MP test image, replay the fixed pan and zoom path, print timings, exit.
    pub bench: bool,
    /// Paint on a 4K document of five layers, print how long each move takes to show, exit.
    pub bench_paint: bool,
    /// Show the component sheet (every shared component in every state) instead of the shell,
    /// for token review.
    pub components: bool,
    /// Save an image of each section of the component sheet to this folder, then exit.
    pub gallery: Option<PathBuf>,
    /// Run these steps with a screenshot after each, then exit (`--steps`).
    pub steps: Option<steps::Plan>,
    /// Crash reports written since the GUI last started, to mention once in the status bar.
    pub crash_reports: Vec<PathBuf>,
}

pub fn run(config: Config, tokens: Tokens, opts: Options) -> Result<(), String> {
    let look = Look::new(tokens);
    let theme = look.theme();
    let gallery = opts.gallery.is_some();
    let outcome = gallery::Outcome::default();
    let reported = outcome.clone();
    let boot = move || {
        let (mut app, task) = App::boot(config.clone(), look.clone(), opts.clone());
        app.gallery = opts.gallery.clone().map(|dir| gallery::Gallery::new(dir, outcome.clone()));
        (app, task)
    };
    let app = iced::application(boot, App::timed_update, App::timed_view);
    style::FONTS
        .iter()
        .fold(app, |app, f| app.font(*f))
        .default_font(style::UI_FONT)
        .title(|app: &App| app.shell.title().to_string())
        .subscription(App::subscription)
        .theme(move |_: &App| theme.clone())
        .scale_factor(|app: &App| app.steps.as_ref().map_or(1.0, |s| s.scale))
        .window_size(WINDOW)
        // Closing the window quits, which may ask first.
        .exit_on_close_request(false)
        .run()
        .map_err(|e| e.to_string())?;
    if gallery { reported.take() } else { Ok(()) }
}

/// The window's size at start, in logical pixels.
const WINDOW: (f32, f32) = (1600.0, 1000.0);

/// Commands whose path parameter names a file to write, so the GUI shows a save dialog.
const SAVE_DIALOG: &[&str] = &["history.export_recipe", EXPORT, "file.save_as", "app.save_frame_times"];

const EXPORT: &str = "file.export";

const MENUS: &[&str] = &["File", "Edit", "Image", "View", "Window"];

#[derive(Clone, Debug)]
pub enum Message {
    /// Run a fully formed command.
    Run(Invocation),
    /// Run a command by id: at once if every parameter has a default, else ask for parameters.
    Command(&'static str),
    /// A file dialog for `id`'s path parameter closed.
    PathChosen(&'static str, Option<PathBuf>),
    /// A file was dropped on the window.
    FileDropped(PathBuf),
    /// Open or close a top-level menu (presentational, not a command).
    MenuToggle(usize),
    MenuClose,
    /// Swallows a click so it does not reach what is underneath.
    Noop,
    /// A menu item: run its command.
    MenuPick(&'static str),
    /// A right click on a document tab: open its menu there.
    TabMenu(doctabs::Menu),
    /// An item of that menu.
    TabMenuPick(Invocation),
    Dragged(pane_grid::DragEvent),
    /// The cursor entered (true) or left a panel tab.
    TabHover(String, bool),
    /// The cursor entered (true) or left a group's tab bar, by depth-first group index.
    BarHover(usize, bool),
    /// During a tab drag, the cursor entered (true) or left a drop zone of a group's body: an
    /// edge, or the middle (`None`).
    ZoneHover(usize, Option<dock_layout::Side>, bool),
    /// Which of Ctrl, Shift, Alt and Cmd are down.
    Modifiers(keyboard::Modifiers),
    /// The left mouse button went down (true) or up anywhere in the window, captured or not.
    LeftButton(bool),
    Resized(pane_grid::ResizeEvent),
    Key(keyboard::Event),
    /// Escape, an arrow key, Tab or Shift+Tab, seen even when a focused text field captured it.
    NavKey(&'static str),
    Palette(palette::Msg),
    Remora(remora::Msg),
    /// A control of a panel that an app describes.
    Panels(panels::Msg),
    Brush(brush::Msg),
    /// The pointer on the canvas with a painting tool.
    Paint(painting::Msg),
    /// The pointer on the canvas with the crop tool.
    Crop(crop::Msg),
    /// The same with a selection tool.
    Select(select::Msg),
    /// A pen, which the toolkit does not read.
    Pen(pen::Msg),
    /// The settings page's thread count, as typed.
    ThreadsDraft(String),
    Frame(std::time::Instant),
    /// One of the window's first frames ([`App::frames_to_warm_up`]).
    EarlyFrame,
    /// The window gained (true) or lost focus; the frame watchdog and `--bench` record it.
    Focus(bool),
    Shot(window::Screenshot),
    Gallery(gallery::Msg),
    Steps(steps::Msg),
    /// An answer about unsaved edits.
    Unsaved(unsaved::Msg),
    /// The window's close button, or the system asking.
    CloseRequested,
    /// The canvas widget's size in logical pixels (window state, not a command).
    CanvasSize([f32; 2]),
    /// A job a command started (a load or an engine call) has finished (`Shell::submit`).
    Done(u64, Done),
    /// A job's thread could not start or died; the message says which.
    JobLost(u64, String),
    /// The export queue's store, as last read off this thread.
    Queue(queue::Snapshot),
    /// Show this queue entry's inputs (presentational; `tide queue show` is the command line's).
    QueuePick(u64),
}

struct App {
    shell: Shell,
    look: Look,
    panes: Panes,
    /// The layout `panes` was built from or last reported.
    synced: Layout,
    palette: Palette,
    remora: remora::Remora,
    panels: panels::Panels,
    brush: brush::Panel,
    pen: pen::Pen,
    status: String,
    status_error: bool,
    /// When the last stroke began; its points count from here.
    stroke_start: Instant,
    /// What the crop tool has marked.
    crop: Option<crop::Marked>,
    /// The shape under way with a selection tool.
    select: Option<select::Shape>,
    /// The thread count typed on the settings page, until a device command runs.
    threads_draft: Option<String>,
    menu_open: Option<usize>,
    /// The right-click menu of a document tab.
    tab_menu: Option<doctabs::Menu>,
    shot: Option<PathBuf>,
    frames: u32,
    steps: Option<steps::Run>,
    bench: Option<Bench>,
    paint_bench: Option<paint_bench::Bench>,
    /// Jobs still running, oldest first: id and status label.
    jobs: Vec<(u64, String)>,
    next_job: u64,
    asks: unsaved::Asks,
    loads: loads::Loads,
    /// `--components`: draw the component sheet instead of the shell.
    components: bool,
    /// `--gallery`: draw one section of the sheet at a time and save each.
    gallery: Option<gallery::Gallery>,
    /// Shared with the canvas: renderer work still owed after the last frame.
    canvas_pending: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Dragging a panel tab to reorder, join or split (presentational until the drop runs a command).
    tab_drag: tabdrag::TabDrag,
    queue: queue::View,
    /// The frame watchdog (ADR-030), shared with the canvas and the present timing.
    frame_times: Arc<Frames>,
    /// The engines warm up when this gets to 0, so that they do not hold up the window.
    frames_to_warm_up: u8,
}

/// What a tab in a tab bar stands for.
enum TabOf {
    /// A panel, by id.
    Panel(String),
    Document(abyss_hadal_core::DocId),
    /// Nothing: on the component sheet.
    Sample,
}

/// `--bench` state: frame intervals, the cost of each `view.set` through the shell, and the
/// renderer's per-frame numbers.
struct Bench {
    frame: u32,
    last: Option<std::time::Instant>,
    /// Per interval, the instant it ended.
    ends: Vec<std::time::Instant>,
    intervals: Vec<f64>,
    /// Focus changes during the run: frame number and gained (true) or lost. Taking focus as the
    /// window opens is not recorded.
    focus: Vec<(u32, bool)>,
    command_ms: Vec<f64>,
    log: viewport::FrameLog,
    started: std::time::Instant,
}

impl App {
    fn boot(config: Config, look: Look, opts: Options) -> (App, Task<Message>) {
        let frame_times = config.frames.clone().unwrap_or_default();
        let (shell, warning) = crate::shell(config);
        let synced = shell.layout().clone();
        let mut app = App {
            panes: dock::to_panes(&synced),
            synced,
            shell,
            look,
            palette: Palette::default(),
            remora: Default::default(),
            panels: Default::default(),
            brush: Default::default(),
            pen: Default::default(),
            status: "Ready".into(),
            status_error: false,
            stroke_start: Instant::now(),
            crop: None,
            select: None,
            threads_draft: None,
            menu_open: None,
            tab_menu: None,
            shot: opts.shot,
            frames: 0,
            steps: opts.steps.map(steps::Run::new),
            bench: None,
            paint_bench: None,
            jobs: vec![],
            next_job: 0,
            asks: Default::default(),
            loads: loads::Loads::default(),
            components: opts.components,
            gallery: None,
            canvas_pending: Default::default(),
            tab_drag: Default::default(),
            queue: Default::default(),
            frame_times,
            // The message comes before its frame is drawn: at the second, the first is on screen.
            frames_to_warm_up: if opts.components { 0 } else { 2 },
        };
        // Once at start, so the first frame (and `--shot`) shows the queue; the subscription
        // keeps it current from there.
        app.queue.snap = queue::load(app.shell.queue().as_ref(), None);
        if let Some(w) = warning {
            app.set_status(w, true);
        }
        let mut tasks = vec![];
        if opts.bench {
            let t = std::time::Instant::now();
            // Synchronous on purpose: the bench times level 0 and needs the image from frame 0.
            if let Err(e) = app.shell.run(&Invocation::new("doc.new_test").arg("pattern", Value::Text("large".into()))) {
                app.set_status(e.to_string(), true);
            }
            eprintln!("bench: 100 MP level 0 built in {:.0} ms (mips continue in the background)", t.elapsed().as_secs_f64() * 1000.0);
            app.frame_times.set_continuous();
            app.bench = Some(Bench {
                frame: 0,
                last: None,
                ends: vec![],
                intervals: vec![],
                focus: vec![],
                command_ms: vec![],
                log: Default::default(),
                started: std::time::Instant::now(),
            });
        }
        if opts.bench_paint {
            match paint_bench::prepare(&mut app) {
                Ok(()) => app.paint_bench = Some(Default::default()),
                Err(e) => {
                    eprintln!("bench-paint: {e}");
                    tasks.push(iced::exit());
                }
            }
        }
        if let Some(p) = opts.open {
            tasks.push(app.run(Invocation::new("file.open").arg("path", Value::Text(p.display().to_string()))));
        }
        if let Some(f) = opts.run {
            match app.shell.run_file(&f) {
                Ok(log) => app.set_status(format!("Ran {} commands from {}", log.len(), f.display()), false),
                Err(e) => {
                    tracing::error!("--run {} failed:\n{e}", f.display());
                    app.set_status(run_failure_line(&e), true)
                }
            }
            app.sync_layout();
            panels::follow(&mut app);
            brush::follow(&mut app);
        }
        app.asks.offer = !app.capturing() && !app.shell.recoveries().is_empty();
        app.menu_open = opts.menu.and_then(|m| MENUS.iter().position(|n| n.eq_ignore_ascii_case(&m)));
        if let Some(q) = opts.palette {
            tasks.push(app.run(Invocation::new("palette.open")));
            app.palette.query = q;
        }
        if let Some(line) = crash_report_line(&opts.crash_reports) {
            tracing::warn!("{line}");
            if !app.status_error {
                app.set_status(line, false);
            }
        }
        (app, Task::batch(tasks))
    }

    /// Errors also go to the log: the status bar shows only the latest message.
    fn set_status(&mut self, s: String, error: bool) {
        if error {
            // Debug format keeps a multi-line error on one log line.
            tracing::warn!(status = ?s, "error shown in the status bar");
        }
        self.status = s;
        self.status_error = error;
    }

    /// Runs a command, after asking about any edits it would lose.
    fn run(&mut self, inv: Invocation) -> Task<Message> {
        // A stroke is an edit from before the command, so undo and save, say, have to find it.
        if self.shell.is_painting() && !inv.id.starts_with("view.") {
            return Task::batch([painting::end(self), self.run(inv)]);
        }
        if !inv.id.starts_with("view.") {
            (self.crop, self.select) = (None, None);
        }
        // A capture run is scripted: nobody is there to answer.
        let goal = match (inv.id.as_str(), self.shell.docs().active_id()) {
            _ if self.capturing() => None,
            ("file.close", Some(id)) => Some(unsaved::Goal::Close(id)),
            ("doc.close", _) => self.tab_arg(&inv).map(unsaved::Goal::Close),
            ("doc.close_others", _) => self.tab_arg(&inv).map(|id| unsaved::Goal::CloseOthers(id, vec![])),
            ("app.quit", _) => Some(unsaved::Goal::Quit(vec![])),
            _ => None,
        };
        match goal {
            Some(goal) => unsaved::leave(self, goal),
            None => self.run_now(inv),
        }
    }

    /// A menu, a page or a question lies over the window.
    fn covered(&self) -> bool {
        self.asks.open() || self.shell.palette_open() || self.shell.settings_open() || self.menu_open.is_some() || self.tab_menu.is_some()
    }

    /// The document whose tab `inv` names by `index`; `None` leaves the error to the command.
    fn tab_arg(&self, inv: &Invocation) -> Option<abyss_hadal_core::DocId> {
        let Some(Value::Int(i)) = inv.args.get("index") else { return None };
        self.shell.docs().iter().nth(usize::try_from(*i).ok()?).map(|d| d.id())
    }

    /// The one path to the shell. Everything the GUI does that changes state passes here.
    /// Nothing here waits on an engine: the work a command starts runs off this thread.
    fn run_now(&mut self, inv: Invocation) -> Task<Message> {
        self.frame_times.command(&inv.id);
        self.panels.sliding = None;
        let was_open = self.shell.palette_open();
        let (r, jobs) = self.shell.submit(&inv);
        match r {
            Ok(msg) => {
                if !inv.id.starts_with("palette.") {
                    self.set_status(msg, false);
                }
            }
            Err(e) => self.set_status(e.to_string(), true),
        }
        self.sync_layout();
        panels::follow(self);
        brush::follow(self);
        if inv.id == "device.use" {
            self.threads_draft = None;
        }
        if inv.id.starts_with("queue.") {
            self.queue.nudge += 1;
        }
        if self.shell.quit_requested() {
            return iced::exit();
        }
        let mut tasks = vec![self.spawn_jobs(jobs)];
        if inv.id.starts_with("file.save") {
            // A save that did not start: what waited for it is off.
            self.asks.waiting = None;
        }
        if self.shell.palette_open() && !was_open {
            self.palette = Palette::default();
            tasks.push(iced::widget::operation::focus(palette::INPUT_ID));
        }
        Task::batch(tasks)
    }

    /// Runs each job off this thread and reports back as [`Message::Done`]. Plain threads, not the
    /// async executor or the CPU pool: a job blocks (reading a file, or waiting on an engine).
    /// Loads share a few threads ([`loads::Loads`]); a job that only waits for an engine gets its
    /// own, and there is at most one of those per engine.
    fn spawn_jobs(&mut self, jobs: Vec<Job>) -> Task<Message> {
        if !jobs.is_empty() {
            paint_bench::started(self);
        }
        Task::batch(jobs.into_iter().map(|job| {
            let id = self.next_job;
            self.next_job += 1;
            self.jobs.push((id, job.label.clone()));
            if job.is_save() {
                self.asks.job = self.asks.waiting.take().map(|goal| (id, goal));
            }
            let (tx, rx) = iced::futures::channel::oneshot::channel();
            let label = job.label.clone();
            let load = job.is_load();
            let run = move || {
                // A panicking job reports what it said instead of vanishing with its thread
                // (issue #51). The panic hook has already logged it and written a crash report.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run()));
                let _ = tx.send(result.map_err(|payload| panic_text(payload.as_ref())));
            };
            let spawned = if load {
                self.loads.start(Box::new(run))
            } else {
                std::thread::Builder::new().name("hadal-job".into()).spawn(run).map(drop)
            };
            match spawned {
                Ok(()) => Task::perform(rx, move |r| match r {
                    Ok(Ok(done)) => Message::Done(id, done),
                    Ok(Err(why)) => Message::JobLost(id, format!("{label}: failed (panicked: {why}); see the crash report")),
                    // The thread died without unwinding through the catch above.
                    Err(_) => Message::JobLost(id, format!("{label}: failed (thread lost)")),
                }),
                Err(e) => Task::done(Message::JobLost(id, format!("{label}: cannot start a thread: {e}"))),
            }
        }))
    }

    /// Rebuilds the pane grid when a command changed the layout model.
    fn sync_layout(&mut self) {
        if *self.shell.layout() != self.synced {
            self.synced = self.shell.layout().clone();
            self.panes = dock::to_panes(&self.synced);
        }
    }

    /// Runs `id` with defaults, or collects its parameters first.
    fn command(&mut self, id: &'static str) -> Task<Message> {
        let id = match self.shell.active_doc() {
            Some(d) if id == "file.save" && d.file().is_none() => "file.save_as",
            _ => id,
        };
        let Some(spec) = self.shell.registry().spec(id) else { return Task::none() };
        // Refuse before any dialog or form. Menus and the palette show these disabled; this
        // catches shortcuts and anything else that asks by id.
        if let Err(e) = self.shell.ready(id) {
            self.set_status(e.to_string(), false);
            return Task::none();
        }
        let required: Vec<_> = spec.params.iter().filter(|p| p.default.is_none()).collect();
        match required.as_slice() {
            [] => match self.shell.registry().invocation(id) {
                Ok(inv) => self.run(inv),
                Err(e) => {
                    self.set_status(e.to_string(), true);
                    Task::none()
                }
            },
            // An export's options depend on the kind of file: they come after the dialog. What is placed can be
            // moved and renamed after.
            [p] if p.kind == ParamKind::Path
                && (spec.params.len() == 1 || id == EXPORT || self.shell.place().is_some_and(|(place, _)| place == id)) =>
            {
                self.file_dialog(id)
            }
            _ => {
                let form = palette::Form::new(spec, &self.shell);
                self.open_form(form, 0)
            }
        }
    }

    /// Shows a form in the palette, with the cursor in one of its fields.
    fn open_form(&mut self, form: palette::Form, field: usize) -> Task<Message> {
        let t = self.run(Invocation::new("palette.open"));
        self.palette.form = Some(form);
        t.chain(iced::widget::operation::focus(palette::field_id(field)))
    }

    /// The user named the file for an export: asks for what that kind of file takes, or exports.
    fn export_to(&mut self, path: String) -> Task<Message> {
        let types = self.shell.active_doc().map_or(&[][..], |d| self.shell.exports(d.id()));
        let of = ExportType::of(types, std::path::Path::new(&path)).filter(|t| t.quality.is_some() || t.background);
        let (Some(of), Some(spec)) = (of, self.shell.registry().spec(EXPORT)) else {
            return self.run(Invocation::new(EXPORT).arg("path", Value::Text(path)));
        };
        let mut form = palette::Form::new(spec, &self.shell);
        form.set("path", path);
        form.set("quality", of.quality.unwrap_or_default().to_string());
        form.leave_out(|name| (name == "quality" && of.quality.is_none()) || (name == "background" && !of.background));
        self.open_form(form, 1)
    }

    /// Asks for the file `id` reads or writes.
    fn file_dialog(&self, id: &'static str) -> Task<Message> {
        // macOS has no dialogs outside a running app: rfd panics as soon as it is asked for one.
        if cfg!(test) {
            return Task::none();
        }
        let ext = self.shell.active_doc().and_then(|d| Some((d, self.shell.document_type(d.id())?)));
        match ext {
            // Beside the file it came from, under the same name.
            Some((d, ext)) if id == "file.save_as" => {
                let to = d.path().with_extension(ext);
                let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let dialog = rfd::AsyncFileDialog::new()
                    .add_filter("Hadal document", &[ext])
                    .set_directory(to.parent().unwrap_or(&to))
                    .set_file_name(name);
                Task::perform(dialog.save_file(), move |h| Message::PathChosen(id, h.map(|h| h.path().to_path_buf())))
            }
            _ => {
                let doc = self.shell.active_doc().filter(|_| id == EXPORT);
                let placed = self.shell.place().filter(|(place, _)| *place == id).map(|(_, types)| types);
                file_dialog(id, SAVE_DIALOG.contains(&id), doc.map_or(&[], |d| self.shell.exports(d.id())), placed)
            }
        }
    }

    /// [`App::update`] as the toolkit calls it: timed, for the frame watchdog.
    fn timed_update(&mut self, m: Message) -> Task<Message> {
        let _span = tracing::info_span!(target: TIMING_TARGET, "update").entered();
        let start = Instant::now();
        let task = self.update(m);
        self.frame_times.update(start, Instant::now());
        task
    }

    /// [`App::view`] as the toolkit calls it: timed, for the frame watchdog.
    fn timed_view(&self) -> Element<'_, Message> {
        let _span = tracing::info_span!(target: TIMING_TARGET, "view").entered();
        let start = Instant::now();
        let view = self.view();
        self.frame_times.view(start, Instant::now());
        view
    }

    fn update(&mut self, m: Message) -> Task<Message> {
        let task = self.handle(m);
        pen::follow(self);
        task
    }

    fn handle(&mut self, m: Message) -> Task<Message> {
        match m {
            Message::Run(inv) => self.run(inv),
            Message::Command(id) => self.command(id),
            Message::MenuToggle(i) => {
                self.menu_open = if self.menu_open == Some(i) { None } else { Some(i) };
                Task::none()
            }
            Message::Noop => Task::none(),
            Message::MenuClose => {
                self.menu_open = None;
                self.tab_menu = None;
                Task::none()
            }
            Message::MenuPick(id) => {
                self.menu_open = None;
                self.command(id)
            }
            Message::TabMenu(menu) => {
                self.tab_menu = Some(menu);
                Task::none()
            }
            Message::TabMenuPick(inv) => {
                self.tab_menu = None;
                self.run(inv)
            }
            Message::PathChosen(_, None) => {
                self.asks.waiting = None;
                Task::none()
            }
            Message::FileDropped(p) => drops::update(self, p),
            Message::Unsaved(m) => unsaved::update(self, m),
            Message::CloseRequested => self.run(Invocation::new("app.quit")),
            Message::PathChosen(EXPORT, Some(p)) => self.export_to(p.display().to_string()),
            Message::PathChosen(id, Some(p)) => self.run(Invocation::new(id).arg("path", Value::Text(p.display().to_string()))),
            Message::Dragged(pane_grid::DragEvent::Dropped { pane, target }) => {
                self.panes.drop(pane, target);
                self.report_layout()
            }
            Message::Dragged(_) => Task::none(),
            Message::TabHover(panel, inside) => {
                self.tab_drag.tab(&panel, inside);
                Task::none()
            }
            Message::BarHover(g, inside) => {
                self.tab_drag.bar(g, inside);
                Task::none()
            }
            Message::ZoneHover(g, side, inside) => {
                self.tab_drag.zone(g, side, inside);
                Task::none()
            }
            Message::Modifiers(m) => {
                self.panels.modifiers = m;
                Task::none()
            }
            Message::LeftButton(true) => {
                self.tab_drag.press(self.shell.layout());
                Task::none()
            }
            Message::LeftButton(false) => match self.tab_drag.release(self.shell.layout()) {
                Some((panel, drop)) => self.run(tab_drop(panel, drop)),
                None if self.shell.is_painting() && !self.pen.paints() => painting::end(self),
                None if select::drags(self) => select::finish(self),
                None => panels::release(self),
            },
            Message::Resized(pane_grid::ResizeEvent { split, ratio }) => {
                self.panes.resize(split, ratio);
                self.report_layout()
            }
            Message::Key(keyboard::Event::KeyPressed { key, modifiers, repeat, .. }) => {
                let Some(sc) = shortcut(&key, modifiers) else { return Task::none() };
                // A focused text field runs the form itself. A picker takes no keys. Not on a repeat: that
                // is the Enter that opened the form, still held down.
                if self.shell.palette_open()
                    && self.palette.form.is_some()
                    && !self.asks.open()
                    && key == keyboard::Key::Named(keyboard::key::Named::Enter)
                    && modifiers.is_empty()
                {
                    return if repeat { Task::none() } else { palette::update(self, palette::Msg::Submit) };
                }
                let enter = key == keyboard::Key::Named(keyboard::key::Named::Enter) && modifiers.is_empty();
                if enter && !repeat && !self.covered() && crop::rect(self).is_some() {
                    return crop::apply(self);
                }
                if enter && !repeat && !self.covered() && self.select.is_some() {
                    return select::finish(self);
                }
                // Navigation keys arrive through `NavKey` instead, captured or not.
                if self.covered() || NAV_KEYS.contains(&sc.key.as_str()) {
                    return Task::none();
                }
                match self.shell.registry().by_shortcut(&sc) {
                    Some(spec) => {
                        let id = spec.id;
                        self.command(id)
                    }
                    None => Task::none(),
                }
            }
            Message::NavKey("escape") if self.shell.is_painting() => painting::cancel(self),
            Message::NavKey(k) => {
                if self.asks.open() {
                    return if k == "escape" { unsaved::update(self, unsaved::dismiss(self)) } else { Task::none() };
                }
                if self.menu_open.is_some() || self.tab_menu.is_some() {
                    if k == "escape" {
                        return self.update(Message::MenuClose);
                    }
                    return Task::none();
                }
                if !self.shell.palette_open() {
                    if k == "escape" && !self.shell.settings_open() && (crop::drop_mark(self) || select::drop_shape(self)) {
                        return Task::none();
                    }
                    if k == "escape" && self.panels.escape() {
                        return Task::none();
                    }
                    let close = k == "escape" && self.shell.settings_open();
                    return if close { self.run(Invocation::new("settings.close")) } else { Task::none() };
                }
                match k {
                    "arrowdown" => self.update(Message::Palette(palette::Msg::Move(1))),
                    "arrowup" => self.update(Message::Palette(palette::Msg::Move(-1))),
                    "tab" => palette::tab(self, false),
                    "shift+tab" => palette::tab(self, true),
                    _ => self.run(Invocation::new("palette.close")),
                }
            }
            Message::Key(_) => Task::none(),
            Message::Palette(pm) => palette::update(self, pm),
            Message::Remora(m) => remora::update(self, m),
            Message::Panels(m) => panels::update(self, m),
            Message::Brush(m) => brush::update(self, m),
            Message::Paint(m) => painting::update(self, m),
            Message::Crop(m) => crop::update(self, m),
            Message::Select(m) => select::update(self, m),
            Message::Pen(m) => pen::update(self, m),
            Message::ThreadsDraft(s) => {
                self.threads_draft = Some(s);
                Task::none()
            }
            Message::CanvasSize([w, h]) => {
                self.shell.set_viewport([w as f64, h as f64]);
                Task::none()
            }
            Message::Done(id, done) => {
                self.jobs.retain(|(j, _)| *j != id);
                paint_bench::done(self);
                let (r, more) = self.shell.finish(done);
                let goal = self.asks.job.take_if(|(j, _)| *j == id).filter(|_| r.is_ok());
                match r {
                    Ok(Some(msg)) => self.set_status(msg, false),
                    Ok(None) => {}
                    Err(e) => self.set_status(e.to_string(), true),
                }
                panels::follow(self);
                let more = self.spawn_jobs(more);
                match goal {
                    // Asks again if there were edits during the save.
                    Some((_, goal)) => more.chain(unsaved::leave(self, goal)),
                    None => more,
                }
            }
            Message::JobLost(id, msg) => {
                self.jobs.retain(|(j, _)| *j != id);
                self.asks.job.take_if(|(j, _)| *j == id);
                self.set_status(msg, true);
                Task::none()
            }
            Message::Queue(snap) => {
                self.queue.snap = snap;
                Task::none()
            }
            Message::QueuePick(id) => {
                self.queue.pick = Some(id);
                Task::none()
            }
            Message::Focus(gained) => {
                self.frame_times.focus(gained);
                // The window taking focus as it opens (before the first frame) is startup, not
                // interference.
                if let Some(b) = &mut self.bench
                    && !(gained && b.frame == 0 && b.focus.is_empty())
                {
                    b.focus.push((b.frame, gained));
                }
                // The window that has the focus now hears of the button's release.
                if gained { Task::none() } else { painting::end(self) }
            }
            Message::EarlyFrame => {
                if let Some(left) = self.frames_to_warm_up.checked_sub(1) {
                    self.frames_to_warm_up = left;
                    if left == 0 {
                        self.shell.warm_up();
                        return pen::listen(self);
                    }
                }
                Task::none()
            }
            Message::Frame(at) => {
                if self.bench.is_some() {
                    return self.bench_frame(at);
                }
                if self.paint_bench.is_some() {
                    return paint_bench::frame(self);
                }
                if self.steps.is_some() {
                    return steps::frame(self);
                }
                // `--shot` waits for `--open` to finish loading and rendering.
                if !self.jobs.is_empty() {
                    return Task::none();
                }
                if let Some(g) = &mut self.gallery {
                    return g.frame();
                }
                self.frames += 1;
                if self.frames == 20 && self.shot.is_some() {
                    return window::latest().and_then(window::screenshot).map(Message::Shot);
                }
                Task::none()
            }
            Message::Gallery(m) => match &mut self.gallery {
                Some(g) => g.update(m),
                None => Task::none(),
            },
            Message::Steps(m) => steps::update(self, m),
            Message::Shot(img) => {
                if let Some(path) = self.shot.take() {
                    match save_png(&path, &img) {
                        Ok(()) => eprintln!("screenshot saved to {}", path.display()),
                        Err(e) => eprintln!("screenshot failed: {e}"),
                    }
                }
                iced::exit()
            }
        }
    }

    fn bench_frame(&mut self, at: std::time::Instant) -> Task<Message> {
        use gpu_canvas::bench;
        let vp = self.shell.viewport();
        let b = self.bench.as_mut().unwrap();
        if let Some(last) = b.last {
            b.intervals.push((at - last).as_secs_f64() * 1000.0);
            b.ends.push(at);
        }
        b.last = Some(at);
        if b.frame == bench::FRAMES {
            let log = std::mem::take(&mut *b.log.lock().unwrap());
            let p = |name: &str, v: Vec<f64>| match bench::stats(v) {
                Some(s) => println!("{name}: {s}"),
                None => println!("{name}: no samples"),
            };
            println!("bench: {} frames in {:.1} s, canvas {}x{} logical px", b.frame, b.started.elapsed().as_secs_f64(), vp[0], vp[1]);
            // Attribute each slow interval: the render-thread `prepare` calls that started inside
            // it, by timestamp. A slow interval whose prepares were quick spent its time outside
            // `prepare`: GPU work, the toolkit, present, the compositor or the OS. The first interval also covers
            // creating the renderer's pipelines and atlas, which happens outside `prepare`.
            let budget = 1000.0 / 60.0;
            let (mut in_renderer, mut outside) = (0, 0);
            let slow: Vec<String> = b
                .intervals
                .iter()
                .zip(&b.ends)
                .enumerate()
                .filter(|(_, (ms, _))| **ms > 25.0)
                .map(|(i, (ms, end))| {
                    let start = *end - std::time::Duration::from_secs_f64(ms / 1000.0);
                    let inside: Vec<&viewport::Prepared> = log.iter().filter(|f| f.at >= start && f.at < *end).collect();
                    let prep = inside.iter().map(|f| f.ms).fold(0.0, f64::max);
                    let up: usize = inside.iter().map(|f| f.info.uploads).sum();
                    let renderer = prep > budget / 2.0;
                    let place = match (i, renderer) {
                        (0, _) => "startup",
                        (_, true) => "renderer",
                        (_, false) => "outside",
                    };
                    match place {
                        "renderer" => in_renderer += 1,
                        "outside" => outside += 1,
                        _ => {}
                    }
                    format!("{}:{:.0}ms/prep {:.1}ms/{}up/{place}", i + 1, ms, prep, up)
                })
                .collect();
            println!(
                "frames over 25 ms (frame:interval/longest prepare inside it/uploads/where): {}",
                if slow.is_empty() { "none".into() } else { slow.join(" ") }
            );
            println!(
                "slow frames after the first: {in_renderer} with a prepare over {:.1} ms (renderer), {outside} without (outside prepare: GPU, toolkit, present, compositor, OS)",
                budget / 2.0
            );
            let focus: Vec<String> = b.focus.iter().map(|(f, gained)| format!("{f}:{}", if *gained { "gained" } else { "lost" })).collect();
            println!(
                "focus changes during the run: {} {}",
                focus.len(),
                if focus.is_empty() {
                    "(quiet run)".into()
                } else {
                    format!("(frame:change {}; numbers are not from a quiet run)", focus.join(" "))
                }
            );
            p("prepare on the render thread", log.iter().map(|f| f.ms).collect());
            let first = log.iter().position(|f| f.info.quads > 0);
            println!(
                "first prepare with pixels: {}; prepares with tiles waiting on mips: {}",
                first.map(|i| i.to_string()).unwrap_or_else(|| "none".into()),
                log.iter().filter(|f| f.info.unbuilt > 0).count()
            );
            p("frame interval", std::mem::take(&mut b.intervals));
            p("view.set through Shell::run", std::mem::take(&mut b.command_ms));
            let with_uploads: Vec<f64> = log.iter().filter(|f| f.info.uploads > 0).map(|f| f.info.upload_cpu_ms).collect();
            println!(
                "tile uploads: {} tiles over {} of {} frames, at most {} in one frame, at most {} deferred",
                log.iter().map(|f| f.info.uploads).sum::<usize>(),
                with_uploads.len(),
                log.len(),
                log.iter().map(|f| f.info.uploads).max().unwrap_or(0),
                log.iter().map(|f| f.info.deferred).max().unwrap_or(0)
            );
            p("upload CPU ms (gutter + staging) per uploading frame", with_uploads);
            println!(
                "upload budget: lowest {} tiles a frame (below {} means upload frames ran over the time target)",
                log.iter().map(|f| f.info.upload_budget).min().unwrap_or(0),
                log.iter().map(|f| f.info.upload_budget).max().unwrap_or(0)
            );
            frames::print_bench(&self.frame_times.recent());
            return iced::exit();
        }
        let Some(img) = self.shell.active_doc().and_then(|d| d.image().cloned()) else { return Task::none() };
        let (c, z) = bench::path(b.frame, img.size(), View::fit_zoom(img.size(), vp));
        b.frame += 1;
        let inv = Invocation::new("view.set").arg("x", Value::Float(c[0])).arg("y", Value::Float(c[1])).arg("zoom", Value::Float(z));
        let t = std::time::Instant::now();
        let task = self.run(inv);
        self.bench.as_mut().unwrap().command_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        task
    }

    /// After a drag or resize, the pane grid holds the truth for a moment; hand it to the shell.
    fn report_layout(&mut self) -> Task<Message> {
        let l = dock::from_panes(&self.panes);
        self.synced = l.clone();
        self.run(Invocation::new("layout.set").arg("layout", Value::Text(l.to_text())))
    }

    /// `--shot`, `--gallery`, `--steps` and `--bench` runs take focus when the window opens; they ignore the keyboard so
    /// stray typing cannot change what they capture or measure.
    fn capturing(&self) -> bool {
        self.shot.is_some() || self.gallery.is_some() || self.steps.is_some() || self.bench.is_some() || self.paint_bench.is_some()
    }

    fn subscription(&self) -> Subscription<Message> {
        let close = window::close_requests().map(|_| Message::CloseRequested);
        if self.capturing() {
            let frames = window::frames().map(Message::Frame);
            if self.bench.is_some() {
                return Subscription::batch([close, frames, iced::event::listen_with(focus_change)]);
            }
            return Subscription::batch([close, frames]);
        }
        let early = if self.frames_to_warm_up > 0 { window::frames().map(|_| Message::EarlyFrame) } else { Subscription::none() };
        Subscription::batch([
            close,
            early,
            keyboard::listen().map(Message::Key),
            iced::event::listen_with(nav_key),
            iced::event::listen_with(left_button),
            iced::event::listen_with(focus_change),
            iced::event::listen_with(modifiers),
            iced::event::listen_with(drops::dropped),
            self.queue.subscription(&self.shell),
        ])
    }

    // ---------- view ----------

    fn view(&self) -> Element<'_, Message> {
        if let Some(g) = &self.gallery {
            return g.view(self);
        }
        if self.components {
            return sheet::view(self);
        }
        let l = &self.look;
        let r = &l.t.region;
        let body = row![painting::rail(self), self.dock()].height(Length::Fill);
        let base = column![self.title_bar(), body, self.status_bar()];
        let base = container(base).width(Length::Fill).height(Length::Fill).style(l.fill(l.bg_app));
        if let Some(i) = self.menu_open {
            let dropdown =
                column![Space::new().height(r.title_bar_height), row![Space::new().width(menu_x(l, i)), self.menu_dropdown(MENUS[i])],];
            let catcher = mouse_area(container(dropdown).width(Length::Fill).height(Length::Fill)).on_press(Message::MenuClose);
            return stack![base, catcher].into();
        }
        if let Some(menu) = doctabs::menu(self) {
            return stack![base, menu].into();
        }
        let run = |id: &str| Message::Run(Invocation::new(id));
        let page = if self.asks.open() {
            Some((unsaved::view(self), Message::Unsaved(unsaved::dismiss(self))))
        } else if self.shell.palette_open() {
            Some((palette::view(self), run("palette.close")))
        } else {
            self.shell.settings_open().then(|| (settings::view(self), run("settings.close")))
        };
        if let Some((page, close)) = page {
            let scrim = mouse_area(
                container(page)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_x(Length::Fill)
                    .padding(l.t.space.s8 * 2.0)
                    .style(l.fill(l.scrim)),
            )
            .on_press(close);
            stack![base, scrim].into()
        } else {
            base.into()
        }
    }

    fn shortcut_label(&self, id: &str) -> String {
        self.shell.registry().spec(id).and_then(|s| s.shortcut.as_ref()).map(Shortcut::label).unwrap_or_else(|| id.to_string())
    }

    fn label<'a>(&self, s: impl text::IntoFragment<'a>, spec: &design_tokens::TypeSpec) -> text::Text<'a> {
        text(s).size(spec.size).font(self.look.font(spec))
    }

    /// A row of tabs: each label over its underline (accent when active), on a divider rule. A panel
    /// tab reports hover, so it can be dragged to another group; a document tab has a close button
    /// and takes middle and right clicks. `insert` draws the
    /// insertion line with that many tabs before it.
    fn tab_bar<'a>(
        &'a self,
        tabs: impl ExactSizeIterator<Item = (String, bool, Message, TabOf)>,
        insert: Option<usize>,
    ) -> Element<'a, Message> {
        let l = &self.look;
        let divider = container(Space::new()).width(Length::Fill).height(tabstrip::DIVIDER).style(l.fill(l.border_subtle));
        column![self.tabs(tabs, insert), divider].into()
    }

    /// [`App::tab_bar`] without its divider, and so only as wide as its tabs.
    fn tabs<'a>(
        &'a self,
        tabs: impl ExactSizeIterator<Item = (String, bool, Message, TabOf)>,
        insert: Option<usize>,
    ) -> Element<'a, Message> {
        let l = &self.look;
        // Inactive tabs keep a transparent underline of the same thickness, so labels line up.
        let thick = l.tab_indicator(true).map(|(_, w)| w).unwrap_or(1.0);
        let count = tabs.len();
        let items = tabs.enumerate().map(|(i, (name, active, msg, of))| {
            let (line, width) = l.tab_indicator(active).unwrap_or((iced::Color::TRANSPARENT, thick));
            let mut pad = iced::Padding::from([l.t.space.s2, l.t.space.s4]);
            if let TabOf::Document(_) = of {
                pad.right = l.t.space.s2; // The close button belongs to this label, not the next.
            }
            let label = button(self.label(name, &l.t.type_.ui)).padding(pad).style(l.tab(active)).on_press(msg);
            let label: Element<'_, Message> = match of {
                TabOf::Panel(_) | TabOf::Sample => label.into(),
                TabOf::Document(_) => {
                    let close = button(self.label("×", &l.t.type_.ui))
                        .padding([0.0, l.t.space.s2])
                        .style(l.ghost())
                        .on_press(Message::Run(doctabs::on_tab("doc.close", i)));
                    // Tooltips draw over everything, an open menu included.
                    let close = if self.covered() { close.into() } else { self.tip(close, "doc.close") };
                    row![label, close, Space::new().width(l.t.space.s2)].align_y(Alignment::Center).into()
                }
            };
            let tab = column![label, container(Space::new()).width(Length::Fill).height(width).style(l.fill(line)),].width(Length::Shrink);
            // Drawn over the tab, not beside it, so the tabs keep still under the cursor. The end
            // of the bar is the last tab's right edge.
            let (colour, width) = l.drop_line();
            let edge = match insert {
                Some(at) if at == i => Some(Alignment::Start),
                Some(at) if at == count && i + 1 == count => Some(Alignment::End),
                _ => None,
            };
            let line: Element<'_, Message> = match edge {
                Some(edge) => container(container(Space::new()).width(width).height(Length::Fill).style(l.fill(colour)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(edge)
                    .into(),
                None => Space::new().into(),
            };
            // Always a stack, so the line does not rebuild the tab's widget state mid-drag.
            let tab = stack![tab, line];
            match of {
                TabOf::Panel(p) => mouse_area(tab)
                    .on_enter(Message::TabHover(p.clone(), true))
                    .on_exit(Message::TabHover(p, false))
                    .interaction(if self.tab_drag.dragging() { mouse::Interaction::Grabbing } else { mouse::Interaction::Pointer })
                    .into(),
                // What lies over the window lets these clicks through.
                TabOf::Document(_) if self.covered() => stack![tab].into(),
                TabOf::Document(doc) => stack![tab, doctabs::Presses { index: i, doc }].into(),
                TabOf::Sample => tab.into(),
            }
        });
        row(items).into()
    }

    /// Wraps a control that runs `id` in a tooltip: the command's title, then its shortcut and
    /// command id (`design-system.md`: tooltips always show both).
    fn tip<'a>(&self, content: impl Into<Element<'a, Message>>, id: &str) -> Element<'a, Message> {
        self.tip_at(content, id, tooltip::Position::Bottom)
    }

    fn tip_at<'a>(&self, content: impl Into<Element<'a, Message>>, id: &str, position: tooltip::Position) -> Element<'a, Message> {
        let l = &self.look;
        let ty = &l.t.type_;
        let spec = self.shell.registry().spec(id);
        let title = spec.map_or(id, |s| s.title).to_string();
        let meta = match spec.and_then(|s| s.shortcut.as_ref()) {
            Some(sc) => format!("{} · {id}", sc.label()),
            None => id.to_string(),
        };
        let chip = container(
            row![self.label(title, &ty.ui), self.label(meta, &ty.mono).color(l.tooltip_meta())]
                .spacing(l.t.space.s3)
                .align_y(Alignment::Center),
        )
        .padding([l.t.space.s2, l.t.space.s3])
        .style(l.tooltip());
        tooltip(content, chip, position).gap(l.t.space.s2).into()
    }

    fn title_bar(&self) -> Element<'_, Message> {
        let l = &self.look;
        let ty = &l.t.type_;
        let menus = MENUS.iter().enumerate().map(|(i, name)| {
            let open = self.menu_open == Some(i);
            button(self.label(*name, &ty.ui))
                .width(menu_width(l))
                .padding([l.t.space.s2, l.t.space.s4])
                .style(l.menu_button(open))
                .on_press(Message::MenuToggle(i))
                .into()
        });
        let trigger_label =
            self.shell.registry().spec("palette.open").and_then(|s| s.shortcut.as_ref()).map(Shortcut::label).unwrap_or_default();
        let trigger = button(
            row![
                self.label("Search commands", &ty.ui).color(l.text_secondary),
                Space::new().width(l.t.space.s6),
                self.label(trigger_label, &ty.mono).color(l.text_muted)
            ]
            .align_y(Alignment::Center),
        )
        .padding([l.t.space.s2, l.t.space.s4])
        .style(l.secondary())
        .on_press(Message::Command("palette.open"));
        let bar = row![
            container(self.label(self.shell.title(), &ty.heading).color(l.text)).width(app_name_width(l)).padding([0.0, l.t.space.s4]),
            row(menus).spacing(l.t.space.s1),
            Space::new().width(Length::Fill),
            trigger,
        ]
        .align_y(Alignment::Center)
        .padding([0.0, l.t.space.s3]);
        container(bar).height(l.t.region.title_bar_height).width(Length::Fill).center_y(l.t.region.title_bar_height).style(l.bar()).into()
    }

    fn menu_dropdown(&self, name: &str) -> Element<'_, Message> {
        let items = self.shell.registry().menu(name).into_iter().map(|s| {
            let dots = if s.params.iter().any(|p| p.default.is_none()) { "..." } else { "" };
            let sc = s.shortcut.as_ref().map(Shortcut::label).unwrap_or_default();
            let enabled = self.shell.ready(s.id).is_ok();
            self.menu_item(format!("{}{dots}", s.title), sc, enabled.then_some(Message::MenuPick(s.id)))
        });
        self.menu_panel(items.collect())
    }

    /// One line of a dropdown or right-click menu; greyed out without a message.
    fn menu_item(&self, label: impl Into<String>, shortcut: String, msg: Option<Message>) -> Element<'_, Message> {
        let l = &self.look;
        let ty = &l.t.type_;
        button(
            row![
                self.label(label.into(), &ty.body).color(if msg.is_some() { l.text } else { l.text_disabled }),
                Space::new().width(Length::Fill),
                self.label(shortcut, &ty.mono).color(l.text_muted),
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([l.t.space.s2, l.t.space.s4])
        .style(l.menu_item())
        .on_press_maybe(msg)
        .into()
    }

    fn menu_panel_width(&self) -> f32 {
        self.look.t.space.s8 * 6.0
    }

    /// The raised panel around a menu's items. It swallows clicks, so only clicks outside it close
    /// the menu.
    fn menu_panel<'a>(&'a self, items: Vec<Element<'a, Message>>) -> Element<'a, Message> {
        let l = &self.look;
        mouse_area(
            container(scrollable(column(items)))
                .id(steps::region("menu"))
                .width(self.menu_panel_width())
                .padding(l.t.space.s2)
                .style(l.raised()),
        )
        .on_press(Message::Noop)
        .into()
    }

    fn status_bar(&self) -> Element<'_, Message> {
        let l = &self.look;
        let ty = &l.t.type_;
        let doc = self.shell.active_doc();
        let zoom = doc.map(|d| d.zoom_label(self.shell.viewport())).unwrap_or_else(|| "-".into());
        let cell = |s: String| self.label(s, &ty.mono).color(l.text_secondary);
        let mut bar = row![cell(zoom), cell("sRGB".into()), queue::status_cell(self)];
        // Stays up while jobs run, even after another command replaces the status text, so a
        // slow or restarting engine reads as busy, not hung.
        // Not during a stroke, which keeps an engine busy all along.
        if let Some((_, first)) = self.jobs.first()
            && !self.shell.is_painting()
        {
            let more = match self.jobs.len() {
                1 => String::new(),
                n => format!(" (+{} more)", n - 1),
            };
            bar = bar.push(self.label(format!("{first}{more}"), &ty.ui).color(l.text_secondary));
        }
        for cell in settings::status_cells(self) {
            bar = bar.push(cell);
        }
        // Engine health (issue #52), as each engine last reported it: down, or how often it has
        // restarted. `app.engine_status` gives the reason. Stand-in cells, not on the component board.
        for e in self.shell.engines() {
            let restarts = e.health.restarts;
            if e.health.state == abyss_hadal_core::EngineState::Down {
                bar = bar.push(self.label(format!("{} engine down", e.port), &ty.ui).color(l.error));
            } else if restarts > 0 {
                let s = if restarts == 1 { "" } else { "s" };
                bar = bar.push(self.label(format!("{} engine: {restarts} restart{s}", e.port), &ty.ui).color(l.text_muted));
            }
        }
        // Stays up until the engine accepts the document again, whatever the status text says.
        if doc.is_some_and(|d| self.shell.out_of_sync(d.id())) {
            bar = bar.push(self.label(OUT_OF_SYNC, &ty.ui).color(l.warn));
        }
        let bar = bar
            .push(Space::new().width(Length::Fill))
            .push(self.label(self.status.clone(), &ty.ui).color(if self.status_error { l.error } else { l.text_secondary }))
            .spacing(l.t.space.s5)
            .align_y(Alignment::Center)
            .padding([0.0, l.t.space.s4]);
        container(bar).height(l.t.region.status_bar_height).width(Length::Fill).center_y(l.t.region.status_bar_height).style(l.bar()).into()
    }

    fn dock(&self) -> Element<'_, Message> {
        let l = &self.look;
        let insert = self.tab_drag.insertion(self.shell.layout());
        let cover = self.tab_drag.cover(self.shell.layout());
        pane_grid::PaneGrid::new(&self.panes, move |_pane, group, _max| {
            let active = group.active_tab();
            // Panels are unique, so the active one names the group.
            let gi = self.synced.group_of(active);
            let body = container(self.panel(active))
                .id(steps::region(active))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(l.fill(if active == "canvas" { l.canvas_surround } else { l.surface_1 }));
            // Always a stack, so starting a drag does not rebuild the panel's widget state.
            let zones = match gi {
                Some(gi) if self.tab_drag.dragging() => self.drop_zones(gi),
                _ => Space::new().into(),
            };
            let covered = match cover {
                Some((g, side)) if Some(g) == gi => self.drop_cover(side),
                _ => Space::new().into(),
            };
            let content = pane_grid::Content::new(stack![body, covered, zones]);
            // The canvas alone in its group shows document tabs, not a panel tab.
            if group.tabs.len() == 1 && active == "canvas" {
                return content;
            }
            let tabs = self.tabs(
                group.tabs.iter().map(|p| {
                    let msg = Message::Run(Invocation::new("layout.select_tab").arg("panel", Value::Text(p.clone())));
                    (panel_title(p).to_string(), p == active, msg, TabOf::Panel(p.clone()))
                }),
                insert.filter(|(g, _)| Some(*g) == gi).map(|(_, at)| at),
            );
            let Some(gi) = gi else { return content };
            let tabs = tabstrip::TabStrip {
                tabs: container(tabs).id(steps::region(active)).into(),
                divider: l.border_subtle,
                on_enter: Message::BarHover(gi, true),
                on_exit: Message::BarHover(gi, false),
            };
            content.title_bar(pane_grid::TitleBar::new(tabs).style(l.fill(l.bg_app)))
        })
        .spacing(l.t.space.s1)
        .on_drag(Message::Dragged)
        .style(l.dock())
        .on_resize(l.t.space.s3, Message::Resized)
        .into()
    }

    /// The drop zones over group `gi`'s body during a tab drag: a strip along each edge (a
    /// quarter of the body) splits, the middle joins. They draw nothing: [`App::drop_cover`]
    /// shows what a release would do.
    fn drop_zones(&self, gi: usize) -> Element<'_, Message> {
        use dock_layout::Side;
        let strip = |side: Option<Side>, w: Length, h: Length| -> Element<'_, Message> {
            let zone = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_enter(Message::ZoneHover(gi, side, true))
                .on_exit(Message::ZoneHover(gi, side, false));
            container(zone).width(w).height(h).into()
        };
        column![
            strip(Some(Side::Top), Length::Fill, Length::FillPortion(1)),
            row![
                strip(Some(Side::Left), Length::FillPortion(1), Length::Fill),
                strip(None, Length::FillPortion(2), Length::Fill),
                strip(Some(Side::Right), Length::FillPortion(1), Length::Fill),
            ]
            .height(Length::FillPortion(2)),
            strip(Some(Side::Bottom), Length::Fill, Length::FillPortion(1)),
        ]
        .into()
    }

    /// The see-through cover over the part of a body a dropped tab would take: the half on `side`
    /// for a split, or all of it.
    fn drop_cover(&self, side: Option<dock_layout::Side>) -> Element<'_, Message> {
        use dock_layout::Side;
        let l = &self.look;
        let cover = container(Space::new()).width(Length::Fill).height(Length::Fill).style(l.fill(l.drop_overlay()));
        let rest = Space::new().width(Length::Fill).height(Length::Fill);
        match side {
            None => cover.into(),
            Some(Side::Left) => row![cover, rest].into(),
            Some(Side::Right) => row![rest, cover].into(),
            Some(Side::Top) => column![cover, rest].into(),
            Some(Side::Bottom) => column![rest, cover].into(),
        }
    }

    fn panel(&self, id: &str) -> Element<'_, Message> {
        match id {
            "canvas" => self.canvas_panel(),
            "properties" => panels::properties(self),
            "history" => self.history_panel(),
            "remora" => remora::view(self),
            "layers" => panels::layers(self),
            "brush" => brush::view(self),
            "queue" => queue::panel(self),
            other => self.note(format!("Unknown panel `{other}`")),
        }
    }

    /// A workflow state's dot (`step` in `design-components`).
    fn step_dot<'a>(&self, s: design_components::Step) -> Element<'a, Message> {
        let g = design_components::step(&self.look.t, s);
        container(Space::new())
            .width(g.dot_size)
            .height(g.dot_size)
            .style(self.look.boxed(design_components::Look {
                fill: Some(g.dot),
                text: g.name,
                border: None,
                radius: g.dot_size / 2.0,
                ring: None,
            }))
            .into()
    }

    fn note<'a>(&self, s: impl text::IntoFragment<'a>) -> Element<'a, Message> {
        let l = &self.look;
        container(text(s).size(l.t.type_.body.size).color(l.text_muted)).padding(l.t.space.s5).into()
    }

    fn canvas_panel(&self) -> Element<'_, Message> {
        let l = &self.look;
        let ty = &l.t.type_;
        let docs = self.shell.docs();
        let tabs = self.tab_bar(
            docs.iter().enumerate().map(|(i, d)| {
                (
                    // Stand-in marks, not on the component board: unsaved edits, and an engine that
                    // refused this document's last change (ADR-016).
                    format!(
                        "{}{}{}",
                        d.name(),
                        if self.shell.unsaved(d.id()) { " •" } else { "" },
                        if self.shell.out_of_sync(d.id()) { " (out of sync)" } else { "" }
                    ),
                    Some(d.id()) == docs.active_id(),
                    Message::Run(Invocation::new("doc.select").arg("index", Value::Int(i as i64))),
                    TabOf::Document(d.id()),
                )
            }),
            None,
        );
        let tabs = container(tabs)
            .height(l.t.region.document_tabs_height)
            .width(Length::Fill)
            .align_bottom(l.t.region.document_tabs_height)
            .style(l.fill(l.bg_app));
        let centre: Element<'_, Message> = match docs.active() {
            None => column![
                self.label("No document open", &ty.title).color(l.text_secondary),
                self.label(
                    format!(
                        "Open a file with {}, or run any command with {}.",
                        self.shortcut_label("file.open"),
                        self.shortcut_label("palette.open")
                    ),
                    &ty.body
                )
                .color(l.text_muted),
            ]
            .spacing(l.t.space.s3)
            .align_x(Alignment::Center)
            .into(),
            Some(d) if d.image().is_some() => {
                let image = d.image().cloned().unwrap();
                let view = d.view(self.shell.viewport()).unwrap();
                let [r, g, b, a] = l.t.color.canvas_surround.linear_f32();
                let surround = [r as f64, g as f64, b as f64, a as f64];
                let rgb = |c: Rgba| {
                    let [r, g, b, _] = c.linear_f32();
                    [r, g, b]
                };
                let checker = Checker {
                    light: rgb(l.t.color.canvas_checker_light),
                    dark: rgb(l.t.color.canvas_checker_dark),
                    size: l.t.canvas.checker_size,
                };
                let log = self.bench.as_ref().map(|b| &b.log).or(self.paint_bench.as_ref().map(|b| &b.log)).cloned();
                let pending = self.canvas_pending.clone();
                let (paints, covered) = (painting::paints(self), self.covered());
                let canvas = shader(viewport::Canvas {
                    image,
                    paints,
                    crops: crop::crops(self),
                    selects: select::selects(self),
                    outline: d.outline().clone(),
                    shape: select::lines(self, view).into(),
                    lines: l.outline(),
                    covered,
                    pens: (self.pen.place.clone(), pen::takes(self)),
                    view,
                    surround,
                    checker,
                    log,
                    pending,
                    frames: self.frame_times.clone(),
                })
                .width(Length::Fill)
                .height(Length::Fill);
                // Always a stack: with another widget in its place the canvas would lose its state, and with
                // it the drag that marks.
                let marked = crop::overlay(self, view).unwrap_or_else(|| Space::new().into());
                return column![tabs, stack![canvas, marked]].into();
            }
            Some(d) => {
                let name = self.label(d.name().to_string(), &ty.title).color(l.text);
                // Without word from its app: its engine has not sent the first pixels yet.
                let loading = || vec![self.label("Loading", &ty.body).color(l.text_muted).into()];
                column![name]
                    .extend(panels::canvas(self, d).unwrap_or_else(loading))
                    .spacing(l.t.space.s3)
                    .align_x(Alignment::Center)
                    .into()
            }
        };
        column![tabs, container(centre).center(Length::Fill)].into()
    }

    fn history_panel(&self) -> Element<'_, Message> {
        let l = &self.look;
        let ty = &l.t.type_;
        let (done, undone) = self.shell.history();
        let btn = |s: &'static str, id: &'static str, enabled: bool| {
            self.tip(
                button(self.label(s, &ty.ui))
                    .padding([l.t.space.s2, l.t.space.s3])
                    .style(l.secondary())
                    .on_press_maybe(enabled.then_some(Message::Command(id))),
                id,
            )
        };
        let has_doc = self.shell.docs().active_id().is_some();
        let ready = |id| self.shell.ready(id).is_ok();
        let actions = row![
            btn("Undo", "history.undo", ready("history.undo")),
            btn("Redo", "history.redo", ready("history.redo")),
            Space::new().width(Length::Fill),
            btn("Export recipe", "history.export_recipe", ready("history.export_recipe")),
            btn("Apply recipe", "recipe.apply", ready("recipe.apply")),
        ]
        .spacing(l.t.space.s2);
        let entry = |e: &command_registry::HistoryEntry, applied: bool| {
            row![
                self.label(e.title.clone(), &ty.body).color(if applied { l.text } else { l.text_muted }),
                Space::new().width(Length::Fill),
                self.label(e.invocation.id.clone(), &ty.mono).color(l.text_muted),
            ]
            .padding([l.t.space.s1, 0.0])
            .into()
        };
        let list: Vec<Element<'_, Message>> = done.iter().map(|e| entry(e, true)).chain(undone.iter().map(|e| entry(e, false))).collect();
        let list: Element<'_, Message> =
            if list.is_empty() { self.note(if has_doc { "No edits yet." } else { "No document." }) } else { column(list).into() };
        column![actions, scrollable(list).height(Length::Fill)].spacing(l.t.space.s3).padding(l.t.space.s5).into()
    }
}

// Title bar geometry. Fixed widths, built from spacing tokens, so a dropdown can sit under its
// menu without measuring text.
fn app_name_width(l: &Look) -> f32 {
    l.t.space.s8 + l.t.space.s6
}
fn menu_width(l: &Look) -> f32 {
    l.t.space.s8 + l.t.space.s5
}
fn menu_x(l: &Look, i: usize) -> f32 {
    l.t.space.s3 + app_name_width(l) + i as f32 * (menu_width(l) + l.t.space.s1)
}

const NAV_KEYS: &[&str] = &["escape", "arrowup", "arrowdown"];

/// Status-bar note while the active document holds a change its engine refused (ADR-016).
const OUT_OF_SYNC: &str = "Engine out of sync: undo the last change, or run a command to retry";

/// One status-bar line for a failed command file: the `FAIL` line, or for a file that did not
/// parse, its name and the first error line. The full text goes to the log.
fn run_failure_line(e: &str) -> String {
    if let Some(l) = e.lines().find(|l| l.starts_with("FAIL ")) {
        return l.to_string();
    }
    let mut lines = e.lines().map(str::trim).filter(|l| !l.is_empty());
    match (lines.next(), lines.next()) {
        (Some(file), Some(first)) if file.ends_with(':') => format!("{file} {first}"),
        (Some(line), _) => line.to_string(),
        _ => e.to_string(),
    }
}

/// The left button, whatever captured it: a tab's button captures the press, and a drop can land
/// on any widget.
/// What a caught panic said: panics carry a `&str` or a `String` unless raised with another type.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".into())
}

/// The status line for crash reports from earlier runs, or `None` when there are none.
fn crash_report_line(reports: &[PathBuf]) -> Option<String> {
    let dir = reports.first()?.parent()?;
    let n = reports.len();
    Some(format!("{n} crash report{} from earlier runs in {}", if n == 1 { "" } else { "s" }, dir.display()))
}

/// The command a tab drop runs: the same one a command file or the palette would.
fn tab_drop(panel: String, drop: tabdrag::Drop) -> Invocation {
    let inv = |id| Invocation::new(id).arg("panel", Value::Text(panel.clone()));
    match drop {
        tabdrag::Drop::Reorder(i) => inv("layout.reorder_tab").arg("index", Value::Int(i as i64)),
        tabdrag::Drop::Join(g) => inv("layout.move_tab").arg("group", Value::Int(g as i64)),
        tabdrag::Drop::Split(g, side) => {
            inv("layout.split_tab").arg("group", Value::Int(g as i64)).arg("side", Value::Text(side.name().into()))
        }
    }
}

fn left_button(event: iced::Event, _status: iced::event::Status, _window: window::Id) -> Option<Message> {
    use iced::mouse::{Button, Event};
    match event {
        iced::Event::Mouse(Event::ButtonPressed(Button::Left)) => Some(Message::LeftButton(true)),
        iced::Event::Mouse(Event::ButtonReleased(Button::Left)) => Some(Message::LeftButton(false)),
        _ => None,
    }
}

/// The keys that change what a click does, also while a text field has the focus.
fn modifiers(event: iced::Event, _status: iced::event::Status, _window: window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => Some(Message::Modifiers(m)),
        _ => None,
    }
}

fn focus_change(event: iced::Event, _status: iced::event::Status, _window: window::Id) -> Option<Message> {
    match event {
        iced::Event::Window(window::Event::Focused) => Some(Message::Focus(true)),
        iced::Event::Window(window::Event::Unfocused) => Some(Message::Focus(false)),
        _ => None,
    }
}

/// A focused text field captures Escape, so the palette would need two presses to close. This
/// listener sees navigation keys whatever their capture status. Tab and Shift+Tab step between
/// palette form fields.
fn nav_key(event: iced::Event, _status: iced::event::Status, _window: window::Id) -> Option<Message> {
    use keyboard::key::Named;
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key: keyboard::Key::Named(n), modifiers, .. }) => {
            let shift = modifiers == keyboard::Modifiers::SHIFT;
            match n {
                _ if !modifiers.is_empty() && !(shift && n == Named::Tab) => None,
                Named::Escape => Some(Message::NavKey("escape")),
                Named::ArrowUp => Some(Message::NavKey("arrowup")),
                Named::ArrowDown => Some(Message::NavKey("arrowdown")),
                Named::Tab if shift => Some(Message::NavKey("shift+tab")),
                Named::Tab => Some(Message::NavKey("tab")),
                _ => None,
            }
        }
        _ => None,
    }
}

/// An iced key press as a registry shortcut. `None` for bare modifier presses.
fn shortcut(key: &keyboard::Key, m: keyboard::Modifiers) -> Option<Shortcut> {
    use keyboard::key::Named;
    let name = match key.as_ref() {
        // Shift turns `]` into `}` in the key iced reports; shortcuts name the unshifted key.
        keyboard::Key::Character("}") => "]".into(),
        keyboard::Key::Character("{") => "[".into(),
        keyboard::Key::Character(c) => c.to_lowercase(),
        keyboard::Key::Named(n) => match n {
            Named::Escape => "escape".into(),
            Named::Enter => "enter".into(),
            Named::Tab => "tab".into(),
            Named::Delete => "delete".into(),
            Named::Backspace => "backspace".into(),
            Named::ArrowUp => "arrowup".into(),
            Named::ArrowDown => "arrowdown".into(),
            Named::ArrowLeft => "arrowleft".into(),
            Named::ArrowRight => "arrowright".into(),
            Named::Space => "space".into(),
            _ => return None,
        },
        _ => return None,
    };
    Some(Shortcut { primary: m.command(), ctrl: m.control(), shift: m.shift(), alt: m.alt(), key: Key::new(&name) })
}

/// `exports` is what `file.export` writes, and `placed` what the command that places a file takes.
fn file_dialog(id: &'static str, save: bool, exports: &[ExportType], placed: Option<&[&str]>) -> Task<Message> {
    let mut d = rfd::AsyncFileDialog::new();
    if let Some(types) = placed {
        d = d.add_filter("Files to place", types);
    }
    if id.contains("recipe") {
        d = d.add_filter("Recipe", &["hcl"]);
    }
    for t in exports {
        d = d.add_filter(format!("{} file", t.name), t.extensions);
    }
    let chosen = move |h: Option<rfd::FileHandle>| Message::PathChosen(id, h.map(|h| h.path().to_path_buf()));
    if id == "remora.browse" {
        return Task::perform(d.pick_folder(), chosen);
    }
    // Not the name of the file the document came from, which would be a click away from being replaced.
    let name = exports.first().map_or("history.recipe.hcl".into(), |t| format!("export.{}", t.extensions[0]));
    if save { Task::perform(d.set_file_name(name).save_file(), chosen) } else { Task::perform(d.pick_file(), chosen) }
}

fn save_png(path: &std::path::Path, img: &window::Screenshot) -> Result<(), String> {
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), img.size.width, img.size.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&img.rgba)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_failure_shows_the_fail_line_or_the_first_parse_error() {
        let failed = "ok   file.open: Opened a\nFAIL stub.invert: engine refused\n  detail\ncommand 2 of 3 failed";
        assert_eq!(run_failure_line(failed), "FAIL stub.invert: engine refused");
        let parse = "/tmp/edit.hcl:\n  line 3: expected `}`\n  line 7: unknown block\n";
        assert_eq!(run_failure_line(parse), "/tmp/edit.hcl: line 3: expected `}`");
        assert_eq!(run_failure_line("cannot read x: no such file"), "cannot read x: no such file");
    }

    /// The GUI's source, for the static check below. Add a file here when the GUI gains one.
    const SOURCES: &[(&str, &str)] = &[
        ("mod.rs", include_str!("mod.rs")),
        ("remora.rs", include_str!("remora.rs")),
        ("paint_bench.rs", include_str!("paint_bench.rs")),
        ("brush.rs", include_str!("brush.rs")),
        ("painting.rs", include_str!("painting.rs")),
        ("palette.rs", include_str!("palette.rs")),
        ("viewport.rs", include_str!("viewport.rs")),
        ("colour.rs", include_str!("colour.rs")),
        ("dock.rs", include_str!("dock.rs")),
        ("doctabs.rs", include_str!("doctabs.rs")),
        ("drops.rs", include_str!("drops.rs")),
        ("frames.rs", include_str!("frames.rs")),
        ("gallery.rs", include_str!("gallery.rs")),
        ("panels.rs", include_str!("panels.rs")),
        ("tabdrag.rs", include_str!("tabdrag.rs")),
        ("queue.rs", include_str!("queue.rs")),
        ("sheet.rs", include_str!("sheet.rs")),
        ("steps.rs", include_str!("steps.rs")),
        ("style.rs", include_str!("style.rs")),
        ("unsaved.rs", include_str!("unsaved.rs")),
    ];

    /// Every `"word.word"` string literal in `src`.
    fn dotted_literals(src: &str) -> Vec<String> {
        let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '_');
        let mut found = vec![];
        let mut rest = src;
        while let Some(open) = rest.find('"') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('"') else { break };
            let lit = &after[..close];
            rest = &after[close + 1..];
            if lit.split_once('.').is_some_and(|(a, b)| word(a) && word(b)) {
                found.push(lit.to_string());
            }
        }
        found
    }

    /// #62: every command id the GUI names in its source is registered. A renamed
    /// command fails here instead of at a click.
    #[test]
    fn every_command_the_gui_names_is_registered() {
        let (shell, _) = crate::shell(Config::default());
        let mut seen = 0;
        for (file, src) in SOURCES {
            // The GUI code only: each file's own tests name files and made-up ids.
            let code = src.split("#[cfg(test)]").next().unwrap();
            for id in dotted_literals(code) {
                assert!(shell.registry().spec(&id).is_some(), "{file} names `{id}`, which is not a registered command");
                seen += 1;
            }
        }
        // The scan itself works: these are in the source today.
        assert!(seen > 20, "only {seen} command ids found; did the scan break?");
        let lits = dotted_literals(r#"x(Invocation::new("view.set").arg("a.b", 1)); "Not.this" "nor this.""#);
        assert_eq!(lits, ["view.set", "a.b"]);
    }

    /// A booted GUI with no window: the shell, the real apps and the built-in tokens.
    fn app() -> App {
        app_with(Config::default())
    }

    pub(super) fn app_with(config: Config) -> App {
        let look = Look::new(crate::tokens().unwrap());
        App::boot(config, look, Options::default()).0
    }

    /// The manifest of the image adapter, next to it as hadal puts it there.
    fn image_adapter() -> std::path::PathBuf {
        use port_harness::conformance::AdapterBinary;
        static IMAGE: AdapterBinary =
            AdapterBinary::new("abyss-hadal-adapter-image", "hadal-adapter-image", "HADAL_ADAPTER_IMAGE_BIN", env!("CARGO_MANIFEST_DIR"));
        let path = IMAGE.path().unwrap().with_file_name(crate::IMAGE_MANIFEST_NAME);
        if std::fs::read(&path).ok().as_deref() != Some(crate::IMAGE_MANIFEST) {
            std::fs::write(&path, crate::IMAGE_MANIFEST).unwrap();
        }
        path
    }

    /// With the image engine too, and documents in `dir`.
    pub(super) fn with_engines(dir: &std::path::Path) -> App {
        let images: std::sync::Arc<dyn abyss_hadal_app::Images> =
            std::sync::Arc::new(abyss_hadal_port_image_host::ImageHost::from_manifest(image_adapter()));
        let (apps, problems) = abyss_hadal_app::program::find(&crate::app_folder().unwrap(), env!("CARGO_PKG_VERSION"), Some(&images));
        assert_eq!(problems, [""; 0]);
        let mut app = app_with(Config::default());
        let config = Config { documents_dir: Some(dir.into()), ..Config::default() };
        app.shell = Shell::with_programs(config, vec![], apps).0;
        app
    }

    /// Runs a task to its end, with all it starts, as the runtime would.
    pub(super) fn finish(app: &mut App, task: Task<Message>) {
        use iced::futures::{StreamExt, executor::block_on};
        use iced_test::runtime::{Action, task::into_stream};
        let mut running: Vec<_> = into_stream(task).into_iter().collect();
        while let Some(mut stream) = running.pop() {
            while let Some(action) = block_on(stream.next()) {
                if let Action::Output(m) = action {
                    running.extend(into_stream(app.update(m)));
                }
            }
        }
    }

    /// From the save dialog's answer to the file.
    #[test]
    fn an_export_asks_for_what_its_format_takes() {
        let d = tempfile::tempdir().unwrap();
        let mut app = with_engines(d.path());
        let new = Invocation::new("tyrian.new").arg("width", Value::Int(64)).arg("height", Value::Int(48));
        app.shell.run(&new).unwrap();
        let choose = |app: &mut App, name: &str| {
            let to = d.path().join(name);
            let task = app.update(Message::PathChosen(EXPORT, Some(to.clone())));
            finish(app, task);
            to
        };
        let first = |path: &std::path::Path| std::fs::read(path).unwrap()[..4].to_vec();

        for (name, starts) in [("a.png", &b"\x89PNG"[..]), ("a.tif", b"II*\0")] {
            let to = choose(&mut app, name);
            assert!(app.palette.form.is_none() && !app.status_error, "{name}: {}", app.status);
            assert_eq!(first(&to), starts, "{name}");
        }

        let webp = choose(&mut app, "a.webp");
        assert!(app.shell.palette_open() && !webp.exists());
        assert!(shows(&app, "Export") && !shows(&app, "background (optional): What goes behind transparent parts in a JPEG: RRGGBB, sRGB"));
        let task = app.update(Message::Palette(palette::Msg::Submit));
        finish(&mut app, task);
        assert_eq!(first(&webp), b"RIFF", "{}", app.status);

        let jpeg = choose(&mut app, "a.jpg");
        assert!(!jpeg.exists());
        assert!(shows(&app, "background (optional): What goes behind transparent parts in a JPEG: RRGGBB, sRGB"));
        let mut write = |i: usize, text: &str| drop(app.update(Message::Palette(palette::Msg::Field(i, text.into()))));
        write(1, "100");
        write(2, "3080C0");
        let task = app.update(Message::Palette(palette::Msg::Submit));
        finish(&mut app, task);
        assert!(!app.shell.palette_open() && app.status.ends_with("Transparent parts show the background colour."), "{}", app.status);
        let images = std::sync::Arc::new(abyss_hadal_port_image_host::ImageHost::from_manifest(image_adapter()));
        let px = images.open(&jpeg).unwrap().1.pyramid.pixel(0, 20, 20);
        assert!(px.iter().zip([0x30, 0x80, 0xC0, 0xFF]).all(|(a, b)| a.abs_diff(b) <= 2), "{px:?}");
    }

    #[test]
    fn the_watchdog_sees_updates_views_and_the_last_command() {
        let mut a = app();
        let _ = a.timed_update(Message::Command("palette.open"));
        drop(a.timed_view());
        let end = Instant::now();
        a.frame_times.present(end, end);
        let f = a.frame_times.recent().pop().unwrap();
        assert_eq!(f.command.as_deref(), Some("palette.open"));
        assert!(f.phase(abyss_hadal_core::frames::Phase::Update) > std::time::Duration::ZERO);
        assert!(f.phase(abyss_hadal_core::frames::Phase::View) > std::time::Duration::ZERO);

        let _ = a.timed_update(Message::Focus(false));
        a.frame_times.present(end, end);
        assert!(!a.frame_times.recent().pop().unwrap().focused);
    }

    #[test]
    fn engines_warm_up_once_the_first_frame_is_on_screen() {
        let mut a = app();
        let _ = a.update(Message::EarlyFrame);
        assert_eq!(a.frames_to_warm_up, 1, "that frame is not drawn yet");
        for _ in 0..2 {
            let _ = a.update(Message::EarlyFrame);
            assert_eq!(a.frames_to_warm_up, 0);
        }
    }

    /// Clicks the widget showing `label` in the current view and feeds the messages it produces
    /// back through `update`, as the runtime would. Returns how many of them did something
    /// (a click that lands on the open menu's panel sends `Noop`). Tasks are dropped: nothing
    /// here needs a job to finish.
    pub(super) fn click(app: &mut App, label: &str) -> usize {
        click_in(app, (1024.0, 768.0), label)
    }

    /// [`click`] in a window of this size.
    pub(super) fn click_in(app: &mut App, (width, height): (f32, f32), label: &str) -> usize {
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(width, height), app.view());
        ui.click(label).unwrap_or_else(|e| panic!("cannot click {label:?}: {e}"));
        let messages: Vec<Message> = ui.into_messages().filter(|m| !matches!(m, Message::Noop)).collect();
        let n = messages.len();
        for m in messages {
            let _ = app.update(m);
        }
        n
    }

    pub(super) fn shows(app: &App, label: &str) -> bool {
        iced_test::simulator(app.view()).find(label).is_ok()
    }

    /// Opens a stub document without waiting for its engine (no adapter runs in this test).
    pub(super) fn open_stub(app: &mut App) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("hadal-gui-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("in.hstb");
        std::fs::write(&file, b"not read here").unwrap();
        let _ = app.update(Message::Run(Invocation::new("file.open").arg("path", Value::Text(file.display().to_string()))));
        assert!(app.shell.active_doc().is_some(), "{}", app.status);
        dir
    }

    #[test]
    fn the_window_is_named_after_the_active_documents_app() {
        let mut app = app();
        // The window title, whether the header says the same, and where the first menu is.
        let named = |app: &App| {
            let file = iced_test::simulator(app.view()).find("File").unwrap().bounds();
            (app.shell.title(), shows(app, app.shell.title()), file)
        };
        let run = |app: &mut App, i: Invocation| {
            let _ = app.update(Message::Run(i));
        };
        let (name, shown, file) = named(&app);
        assert_eq!((name, shown), ("Hadal", true), "no document");

        let dir = open_stub(&mut app);
        assert_eq!(named(&app), ("Hadal", true, file), "a stub document");
        let picture = dir.join("picture.png");
        std::fs::write(&picture, b"not read here").unwrap();
        run(&mut app, Invocation::new("file.open").arg("path", Value::Text(picture.display().to_string())));
        assert_eq!(named(&app), ("Tyrian", true, file), "opened: {}", app.status);
        run(&mut app, Invocation::new("doc.next"));
        assert_eq!(named(&app), ("Hadal", true, file), "switched to the stub's tab");
        run(&mut app, Invocation::new("doc.next"));
        assert_eq!(named(&app), ("Tyrian", true, file), "and back");
        run(&mut app, doctabs::on_tab("doc.close", 1));
        assert_eq!(named(&app), ("Hadal", true, file), "closed");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// #291: a Tyrian document has no pixels until its engine's first sync, which never comes here.
    #[test]
    fn a_document_without_pixels_says_loading_unless_it_is_a_stub() {
        const STUB: &str = "No pixels: stub file. Open a PNG, or run doc.new_test.";
        let mut app = app();
        let dir = open_stub(&mut app);
        assert_eq!((shows(&app, STUB), shows(&app, "invert off   tint none"), shows(&app, "Loading")), (true, true, false));

        let file = dir.join("picture.png");
        std::fs::write(&file, b"not read here").unwrap();
        let _ = app.update(Message::Run(Invocation::new("file.open").arg("path", Value::Text(file.display().to_string()))));
        let doc = app.shell.active_doc().unwrap();
        assert!(doc.name() == "picture.png" && doc.image().is_none(), "{}", app.status);
        assert_eq!((shows(&app, "Loading"), shows(&app, STUB)), (true, false));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// #311: an app that crashes takes neither the window nor its document with it.
    #[test]
    fn an_app_that_stops_working_leaves_its_document_as_it_was() {
        use abyss_hadal_app::program;
        use port_harness::conformance::AdapterBinary;
        static PROBE: AdapterBinary =
            AdapterBinary::new("abyss-hadal-app-conformance", "app-probe", "HADAL_APP_PROBE_BIN", env!("CARGO_MANIFEST_DIR"));
        let probe = program::app(&PROBE.path().unwrap(), "0.0.0", program::Limits::default(), None).unwrap();
        let mut app = app();
        app.shell = Shell::with_programs(Config::default(), vec![], vec![probe.clone()]).0;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.probe");
        std::fs::write(&file, "").unwrap();
        let run = |app: &mut App, i: Invocation| {
            let task = app.update(Message::Run(i));
            finish(app, task);
        };
        let grey = |app: &App| app.shell.active_doc().and_then(|d| Some(d.image()?.pyramid.pixel(0, 0, 0)[0]));
        run(&mut app, Invocation::new("doc.new_test"));
        run(&mut app, Invocation::new("file.open").arg("path", Value::Text(file.display().to_string())));
        run(&mut app, Invocation::new("probe.up"));
        assert_eq!(grey(&app), Some(1), "{}", app.status);

        run(&mut app, Invocation::new("probe.crash"));
        assert!(app.status_error && app.status.contains("Probe stopped working"), "{}", app.status);
        assert_eq!((grey(&app), app.shell.docs().len()), (Some(1), 2), "the picture and the tabs stay");
        run(&mut app, Invocation::new("doc.next"));
        run(&mut app, Invocation::new("view.zoom_in"));
        assert!(!app.status_error, "the other document works: {}", app.status);

        // Killed while nothing happens: the next edit finds everything as it was.
        run(&mut app, Invocation::new("doc.next"));
        run(&mut app, Invocation::new("probe.up"));
        assert_eq!(grey(&app), Some(2), "{}", app.status);
        abyss_hadal_app_conformance::process::kill(probe.pid().unwrap());
        run(&mut app, Invocation::new("probe.up"));
        assert_eq!(grey(&app), Some(3), "{}", app.status);
        assert!(app.status.contains("Your edits are back"), "{}", app.status);
        assert_eq!(history(&app).0, ["probe.up"; 3]);
    }

    pub(super) fn history(app: &App) -> (Vec<String>, Vec<String>) {
        let (done, undone) = app.shell.history();
        (done.iter().map(|e| e.invocation.id.clone()).collect(), undone.iter().map(|e| e.invocation.id.clone()).collect())
    }

    /// #62: menus drive the same commands as everything else, and disabled items do nothing.
    #[test]
    fn menu_clicks_run_commands_and_land_in_history() {
        let mut app = app();
        let dir = open_stub(&mut app);
        // The History panel has its own Undo and Redo buttons; show Layers instead, so those
        // labels name the menu items only.
        let _ = app.update(Message::Run(Invocation::new("layout.select_tab").arg("panel", Value::Text("layers".into()))));

        assert_eq!(click(&mut app, "Edit"), 1);
        assert!(shows(&app, "Undo"), "Edit menu is open");
        // Nothing to undo yet: the item is there but pressing it sends nothing.
        assert_eq!(click(&mut app, "Undo"), 0);
        assert_eq!(app.menu_open, Some(1), "a disabled item leaves the menu open");
        assert_eq!(click(&mut app, "Edit"), 1, "closes the menu");

        click(&mut app, "Image");
        assert_eq!(click_in(&mut app, WINDOW, "Invert"), 1);
        assert_eq!(history(&app), (vec!["stub.invert".to_string()], vec![]));
        assert_eq!(app.menu_open, None, "picking an item closes the menu");

        click(&mut app, "Edit");
        assert_eq!(click(&mut app, "Undo"), 1);
        assert_eq!(history(&app), (vec![], vec!["stub.invert".to_string()]));
        click(&mut app, "Edit");
        assert_eq!(click(&mut app, "Redo"), 1);
        assert_eq!(history(&app).0, ["stub.invert"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The Image menu has every app's edits, which are more than a small window has room for.
    #[test]
    fn a_menu_longer_than_the_window_scrolls() {
        let mut app = app();
        let dir = open_stub(&mut app);
        click(&mut app, "Image");
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(1024.0, 400.0), app.view());
        let mut place = |scroll: f32| {
            let first = ui.find("Image").unwrap().bounds();
            ui.point_at(iced::Point::new(first.center_x(), 200.0));
            let delta = iced::mouse::ScrollDelta::Pixels { x: 0.0, y: scroll };
            ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled { delta })]);
            ui.find("Flip image...").unwrap().visible_bounds().is_some_and(|b| b.height > 1.0)
        };
        assert!(!place(0.0), "below the window's edge");
        assert!(place(-10_000.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// #62: the palette filters, runs the picked command and closes.
    #[test]
    fn palette_filters_and_runs_a_command() {
        let mut app = app();
        let dir = open_stub(&mut app);
        click(&mut app, "View");
        assert_eq!(click(&mut app, "Command palette"), 1);
        assert!(app.shell.palette_open());

        let _ = app.update(Message::Palette(palette::Msg::Query("invert".into())));
        assert!(shows(&app, "stub.invert"), "the filtered row shows its id");
        assert!(!shows(&app, "Fit to window"), "other commands are filtered out");
        assert_eq!(click(&mut app, "stub.invert"), 1);
        assert_eq!(history(&app).0, ["stub.invert"]);
        assert!(!app.shell.palette_open(), "running a command closes the palette");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// #62: the history panel's buttons follow the same readiness as the menus.
    #[test]
    fn history_panel_buttons_follow_readiness() {
        let mut app = app();
        // No document: the Layers and History tabs share a group; show History.
        let _ = app.update(Message::Run(Invocation::new("layout.select_tab").arg("panel", Value::Text("history".into()))));
        assert!(shows(&app, "No document."));
        assert_eq!(click(&mut app, "Export recipe"), 0, "disabled without a document");
        let dir = open_stub(&mut app);
        assert!(shows(&app, "No edits yet."));
        let _ = app.update(Message::Run(Invocation::new("stub.invert")));
        assert!(shows(&app, "stub.invert"), "the edit is listed");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Runs what a command started, as the runtime's threads would.
    fn run_waiting(app: &mut App, inv: Invocation) {
        app.shell.run(&inv).unwrap();
        app.sync_layout();
    }

    /// The Remora panel filters, selects, rates, tags and opens through commands, and shows what
    /// they did.
    #[test]
    fn remora_panel_drives_the_commands() {
        let mut app = app();
        let dir = std::env::temp_dir().join(format!("hadal-gui-remora-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("more")).unwrap();
        for f in ["one.hstb", "two.hstb"] {
            std::fs::write(dir.join(f), b"not read here").unwrap();
        }
        let _ = app.update(Message::Run(Invocation::new("layout.select_tab").arg("panel", Value::Text("remora".into()))));
        assert!(shows(&app, "No folder open."));
        run_waiting(&mut app, Invocation::new("remora.browse").arg("path", Value::Text(dir.display().to_string())));
        assert!(shows(&app, "more/") && shows(&app, "one.hstb"));

        assert_eq!(click(&mut app, "one.hstb"), 1);
        assert_eq!(click(&mut app, "Add"), 0, "nothing typed yet");
        let _ = app.update(Message::Remora(remora::Msg::TagDraft("final".into())));
        assert_eq!(click(&mut app, "Add"), 1);
        assert!(shows(&app, "final ×"), "{}", app.status);
        assert!(app.remora.tag_draft.is_empty());
        let on_disk = std::fs::read_to_string(dir.join("one.hstb.xmp")).unwrap();
        assert!(on_disk.contains("final"));

        let _ = app.update(Message::Remora(remora::Msg::TagFilter("final".into())));
        assert!(!shows(&app, "two.hstb"));
        // A pattern being typed stays in the field; the last good filter stays on.
        let _ = app.update(Message::Remora(remora::Msg::Name("[".into())));
        assert_eq!(app.remora.refused_name.as_deref(), Some("["));
        assert!(shows(&app, "one.hstb"));
        let _ = app.update(Message::Remora(remora::Msg::Name(String::new())));
        assert!(app.remora.refused_name.is_none());

        assert_eq!(click(&mut app, "final ×"), 1);
        assert!(shows(&app, "No file matches the filter."));
        let _ = app.update(Message::Remora(remora::Msg::TagFilter(String::new())));
        assert_eq!(click(&mut app, "Open"), 1);
        assert_eq!(app.shell.active_doc().unwrap().name(), "one.hstb");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// #70: a tab dragged to an edge of another group's body splits it there, through the same
    /// command a file runs, and the pane grid follows the new layout.
    #[test]
    fn tab_drag_to_an_edge_splits_the_group() {
        use dock_layout::Side;
        let mut app = app();
        let _ = app.update(Message::BarHover(2, true));
        let _ = app.update(Message::TabHover("layers".into(), true));
        let _ = app.update(Message::LeftButton(true));
        let _ = app.update(Message::TabHover("layers".into(), false));
        let _ = app.update(Message::BarHover(2, false));
        let _ = app.update(Message::ZoneHover(0, Some(Side::Bottom), true));
        // The drop zones draw while dragging.
        assert!(shows(&app, "Layers"));
        let _ = app.update(Message::LeftButton(false));
        let l = app.shell.layout();
        assert_eq!(l.places()[..2], [vec![Side::Left, Side::Top], vec![Side::Left, Side::Bottom]]);
        assert_eq!(l.groups()[1].tabs, ["layers"]);
        assert_eq!(&dock::from_panes(&app.panes), l, "panes rebuilt from the model");
        assert!(!app.tab_drag.dragging());
    }

    /// Presses at `from`, moves to `to` and releases, then feeds what the view sent to `update`.
    fn drag(app: &mut App, from: iced::Point, to: iced::Point) -> usize {
        use iced::mouse::{Button, Event as Mouse};
        let mut ui = iced_test::simulator(app.view());
        ui.point_at(from);
        ui.simulate([iced::Event::Mouse(Mouse::CursorMoved { position: from }), iced::Event::Mouse(Mouse::ButtonPressed(Button::Left))]);
        ui.point_at(to);
        ui.simulate([iced::Event::Mouse(Mouse::CursorMoved { position: to }), iced::Event::Mouse(Mouse::ButtonReleased(Button::Left))]);
        let messages: Vec<Message> = ui.into_messages().collect();
        let dropped = messages.iter().filter(|m| matches!(m, Message::Dragged(pane_grid::DragEvent::Dropped { .. }))).count();
        for m in messages {
            let _ = app.update(m);
        }
        dropped
    }

    /// #258: the empty part of a group's tab bar drags the whole group. Fails if the tab bar
    /// covers the whole title bar, which leaves `pane_grid` nothing to pick the group up by.
    #[test]
    fn the_empty_tab_bar_drags_the_group() {
        let mut app = app();
        let at = |app: &App, label: &str| iced_test::simulator(app.view()).find(label).unwrap().bounds();
        let (props, history) = (at(&app, "Properties"), at(&app, "History"));
        // Past the Brush tab too.
        let empty = iced::Point::new(props.x + props.width + 90.0, props.center_y());
        let onto = iced::Point::new(history.center_x(), history.y + 80.0);
        let before = app.shell.layout().clone();

        assert_eq!(drag(&mut app, empty, iced::Point::new(-10.0, -10.0)), 0, "released on nothing");
        assert_eq!(app.shell.layout(), &before);

        // A dragged tab can still be dropped on that empty end.
        let mut ui = iced_test::simulator(app.view());
        ui.point_at(empty);
        ui.simulate([iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: empty })]);
        assert!(ui.into_messages().any(|m| matches!(m, Message::BarHover(1, true))));

        assert_eq!(drag(&mut app, empty, onto), 1);
        let after = app.shell.layout();
        assert_ne!(after, &before);
        assert_eq!(after.groups().len(), before.groups().len(), "the group moved whole");
        assert_eq!(&dock::from_panes(&app.panes), after, "saved through `layout.set`");
    }

    /// #171: the insertion line is drawn over the tabs, so they keep still under the cursor.
    #[test]
    fn the_insertion_line_moves_no_tab() {
        let mut app = app();
        let places = |app: &App| ["History", "Layers", "Queue"].map(|t| iced_test::simulator(app.view()).find(t).unwrap().bounds());
        let before = places(&app);
        let _ = app.update(Message::BarHover(2, true));
        let _ = app.update(Message::TabHover("queue".into(), true));
        let _ = app.update(Message::LeftButton(true));
        let _ = app.update(Message::TabHover("queue".into(), false));
        let _ = app.update(Message::TabHover("history".into(), true));
        assert_eq!(app.tab_drag.insertion(app.shell.layout()), Some((2, 0)));
        assert_eq!(places(&app), before);
        let _ = app.update(Message::LeftButton(false));
        assert_eq!(app.shell.layout().groups()[2].tabs[0], "queue");
    }

    /// #66: Ctrl+Tab and Ctrl+Shift+Tab cycle documents through the key listener, wrapping.
    #[test]
    fn ctrl_tab_cycles_documents() {
        let mut app = app();
        let dirs: Vec<_> = (0..3).map(|_| open_stub(&mut app)).collect();
        let active = |a: &App| a.shell.docs().active_id();
        let press = |a: &mut App, shift: bool| {
            let mut m = keyboard::Modifiers::CTRL;
            m.set(keyboard::Modifiers::SHIFT, shift);
            let _ = a.update(Message::Key(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Tab),
                modified_key: keyboard::Key::Named(keyboard::key::Named::Tab),
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Tab),
                location: keyboard::Location::Standard,
                modifiers: m,
                text: None,
                repeat: false,
            }));
        };
        let last = active(&app);
        press(&mut app, false);
        assert_ne!(active(&app), last);
        press(&mut app, true);
        assert_eq!(active(&app), last);
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
