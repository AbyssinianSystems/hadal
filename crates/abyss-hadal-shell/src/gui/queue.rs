// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Queue panel and the status bar's workflow cell: a view of the export queue's store
//! (ADR-020, ADR-023). Approve and cancel send `queue.approve` and `queue.cancel`; the only state
//! kept here is which entry is shown.
//!
//! The runner is another process, so there is nothing to wait on: a thread reads the store twice
//! a second and sends a [`Snapshot`] when it changed. It never asks whether a runner is up,
//! because asking takes the runner's lock for a moment and could turn away one just starting.

use super::{App, Message};
use abyss_hadal_core::queue::{Entry, Queue, Run, RunInput, RunPause, State};
use abyss_hadal_core::{Invocation, Shell, Value};
use design_components::Step;
use iced::futures::channel::mpsc;
use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length, Subscription};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often the store is read.
const LOOK: Duration = Duration::from_millis(500);

/// The widget id of the shown entry's whole reason.
const REASON: &str = "queue-reason";

/// Most inputs drawn for one entry: iced lays out every row, seen or not.
const MAX_INPUTS: usize = 200;

/// The store as last read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub entries: Vec<Entry>,
    /// The entry `run` belongs to.
    shown: Option<u64>,
    /// Its inputs and steps; `None` until it has been planned.
    run: Option<Run>,
    error: Option<String>,
}

#[derive(Default)]
pub struct View {
    pub snap: Snapshot,
    /// The entry the user picked; `None` follows the queue ([`default_entry`]).
    pub pick: Option<u64>,
    /// Counts this window's own queue commands. A change restarts the reader, so their effect
    /// shows at once and not on the next look.
    pub nudge: u64,
}

/// What the reader thread watches. iced restarts the subscription when any of it changes.
#[derive(Hash)]
struct Watch {
    dir: PathBuf,
    pick: Option<u64>,
    nudge: u64,
}

impl View {
    pub fn subscription(&self, shell: &Shell) -> Subscription<Message> {
        match shell.queue() {
            Some(q) => Subscription::run_with(Watch { dir: q.dir().to_path_buf(), pick: self.pick, nudge: self.nudge }, watch),
            None => Subscription::none(),
        }
    }

    fn shown(&self) -> Option<&Entry> {
        shown(&self.snap.entries, self.pick)
    }
}

/// Reads the store on its own thread until the subscription is dropped.
fn watch(w: &Watch) -> mpsc::UnboundedReceiver<Message> {
    let (tx, rx) = mpsc::unbounded();
    let (queue, pick) = (Queue::at(&w.dir), w.pick);
    let spawned = std::thread::Builder::new().name("hadal-queue".into()).spawn(move || {
        let mut last = None;
        while !tx.is_closed() {
            let now = load(Some(&queue), pick);
            if last.as_ref() != Some(&now) {
                if tx.unbounded_send(Message::Queue(now.clone())).is_err() {
                    return;
                }
                last = Some(now);
            }
            std::thread::sleep(LOOK);
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("the queue panel will not refresh: cannot start a thread: {e}");
    }
    rx
}

pub fn load(queue: Option<&Queue>, pick: Option<u64>) -> Snapshot {
    let Some(q) = queue else { return Snapshot::default() };
    let entries = match q.list() {
        Ok(e) => e,
        Err(e) => return Snapshot { error: Some(e), ..Snapshot::default() },
    };
    let id = shown(&entries, pick).map(|e| e.id);
    let (run, error) = match id.map(|id| q.run(id)) {
        Some(Ok(run)) => (run, None),
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    };
    Snapshot { entries, shown: id, run, error }
}

/// The picked entry while it exists; else the running one, else the first waiting, else the last.
fn shown(entries: &[Entry], pick: Option<u64>) -> Option<&Entry> {
    let first = |s| entries.iter().find(|e| e.status == s);
    entries
        .iter()
        .find(|e| Some(e.id) == pick)
        .or_else(|| first(State::Running))
        .or_else(|| first(State::Waiting))
        .or_else(|| entries.last())
}

fn step(s: State) -> Step {
    match s {
        State::Pending => Step::Pending,
        State::Planned => Step::Planned,
        State::Running => Step::Running,
        State::Waiting => Step::Waiting,
        State::Complete => Step::Complete,
        State::Cached => Step::Cached,
        State::Failed => Step::Failed,
    }
}

/// The state's word, as `tide queue list` prints it.
fn state_word(e: &Entry) -> String {
    if e.cancel { format!("{} (cancelling)", e.status) } else { e.status.to_string() }
}

fn file_name(workflow: &str) -> String {
    Path::new(workflow).file_name().map_or_else(|| workflow.to_string(), |n| n.to_string_lossy().into_owned())
}

/// Status bar: the running entry, or that nothing runs.
pub fn status_cell(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let Some(e) = app.queue.snap.entries.iter().find(|e| e.status == State::Running) else {
        return app.label("No workflow running", &ty.ui).color(l.text_muted).into();
    };
    row![
        app.step_dot(step(e.status)),
        app.label(format!("{} {}: {}", e.id, file_name(&e.workflow), state_word(e)), &ty.ui).color(l.text_secondary)
    ]
    .spacing(l.t.space.s2)
    .align_y(Alignment::Center)
    .into()
}

pub fn panel(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let snap = &app.queue.snap;
    let error = snap.error.as_ref().map(|e| app.label(e.as_str(), &l.t.type_.body).color(l.error));
    let Some(shown) = app.queue.shown() else {
        return match error {
            Some(e) => container(e).padding(s.s5).into(),
            None => app.note("The export queue is empty. Add a workflow with queue.add or `tide queue add`."),
        };
    };
    let list = column(snap.entries.iter().map(|e| entry_row(app, e, e.id == shown.id))).spacing(s.s1);
    let mut out = column![].spacing(s.s3).padding(s.s5);
    if let Some(e) = error {
        out = out.push(e);
    }
    out = out.push(scrollable(list).spacing(s.s2).width(Length::Fill).height(Length::FillPortion(2)));
    // Whether a runner is up is not asked (see the module docs), so this says what is needed.
    let is = |s| move |e: &Entry| e.status == s;
    if snap.entries.iter().any(is(State::Pending)) && !snap.entries.iter().any(is(State::Running)) {
        out = out.push(app.label("Pending entries start when `tide queue run` runs.", &l.t.type_.ui).color(l.text_muted));
    }
    let divider = container(Space::new()).width(Length::Fill).height(1.0).style(l.fill(l.border_subtle));
    out.push(divider).push(container(detail(app, shown)).height(Length::FillPortion(3))).into()
}

fn entry_row<'a>(app: &'a App, e: &'a Entry, selected: bool) -> Element<'a, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let mut lines = column![
        row![
            app.step_dot(step(e.status)),
            app.label(e.id.to_string(), &ty.mono).color(l.text_secondary),
            app.label(file_name(&e.workflow), &ty.ui),
            Space::new().width(Length::Fill),
            app.label(state_word(e), &ty.ui).color(l.text_secondary),
        ]
        .spacing(l.t.space.s3)
        .align_y(Alignment::Center)
    ];
    if let Some(why) = e.reason.lines().next() {
        // One line, cut at the row's edge: a long path would push the other entries out of the
        // list. The detail below has the whole reason.
        let why = app.label(why, &ty.ui).color(l.text_secondary).wrapping(text::Wrapping::None);
        lines = lines.push(container(why).width(Length::Fill).clip(true));
    }
    button(lines.spacing(l.t.space.s1))
        .width(Length::Fill)
        .padding([l.t.space.s2, l.t.space.s3])
        .style(l.list_row(selected))
        .on_press(Message::QueuePick(e.id))
        .into()
}

/// One entry: its actions, then each input with its steps.
fn detail<'a>(app: &'a App, e: &'a Entry) -> Element<'a, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let s = &l.t.space;
    // A pick shows at once; its run follows when the reader has it.
    let loaded = app.queue.snap.shown == Some(e.id);
    let run = app.queue.snap.run.as_ref().filter(|_| loaded);
    let mut actions = row![].spacing(s.s2);
    for p in waiting_pauses(e, run) {
        let what = if p.per_file { format!("Approve all: {}", p.name) } else { format!("Approve {}", p.name) };
        actions = actions.push(app.tip(
            button(app.label(what, &ty.ui)).padding([s.s2, s.s4]).style(l.primary()).on_press(approve(e.id, p, None)),
            "queue.approve",
        ));
    }
    let cancel = Invocation::new("queue.cancel").arg("id", Value::Int(e.id as i64));
    actions = actions.push(
        app.tip(
            button(app.label("Cancel", &ty.ui))
                .padding([s.s2, s.s4])
                .style(l.secondary())
                .on_press_maybe((!e.finished() && !e.cancel).then_some(Message::Run(cancel))),
            "queue.cancel",
        ),
    );
    let mut body = column![app.label(e.workflow.as_str(), &ty.mono).color(l.text_muted)].spacing(s.s2);
    // The row above shows one line, cut at its edge.
    if !e.reason.is_empty() {
        body = body.push(container(app.label(e.reason.as_str(), &ty.ui).color(l.text_secondary)).id(REASON));
    }
    match run {
        Some(run) => {
            for b in &run.builds {
                body = body.push(app.label(format!("build \"{}\"", b.name), &ty.label).color(l.text_muted));
                let inputs = drawn(&b.inputs);
                let left = b.inputs.len() - inputs.len();
                for i in inputs {
                    body = body.push(input(app, e, i));
                }
                if left > 0 {
                    body = body.push(app.label(format!("{left} more: `tide queue show {}` lists all", e.id), &ty.ui).color(l.text_muted));
                }
            }
        }
        None if loaded => body = body.push(app.label("Not planned yet.", &ty.ui).color(l.text_muted)),
        None => {}
    }
    column![actions.wrap(), scrollable(body.width(Length::Fill)).spacing(s.s2).height(Length::Fill)].spacing(s.s3).into()
}

/// The inputs to draw: all of them, or past [`MAX_INPUTS`] the ones that need a look first.
fn drawn(inputs: &[RunInput]) -> Vec<&RunInput> {
    if inputs.len() <= MAX_INPUTS {
        return inputs.iter().collect();
    }
    let hot = |i: &&RunInput| matches!(i.state, State::Failed | State::Waiting | State::Running);
    inputs.iter().filter(hot).chain(inputs.iter().filter(|i| !hot(i))).take(MAX_INPUTS).collect()
}

fn input<'a>(app: &'a App, e: &'a Entry, i: &'a RunInput) -> Element<'a, Message> {
    let l = &app.look;
    let ty = &l.t.type_;
    let s = &l.t.space;
    let line = |state: State, name: &'a str| {
        row![
            app.step_dot(step(state)),
            app.label(name, &ty.ui).color(l.text).wrapping(text::Wrapping::WordOrGlyph).width(Length::Fill),
            app.label(state.as_str(), &ty.ui).color(l.text_secondary),
        ]
        .spacing(s.s3)
        .align_y(Alignment::Center)
    };
    let mut out = column![line(i.state, &i.path)].spacing(s.s1);
    for st in &i.steps {
        let mut r = line(st.state, &st.name);
        if let Some(p) = st.pause.as_ref().filter(|p| p.per_file && st.state == State::Waiting && approvable(e, p, Some(&i.path))) {
            r = r.push(app.tip(
                button(app.label("Approve", &ty.ui)).padding([s.s1, s.s3]).style(l.secondary()).on_press(approve(e.id, p, Some(&i.path))),
                "queue.approve",
            ));
        }
        out = out.push(container(r).padding(iced::Padding::ZERO.left(s.s5)));
    }
    out.into()
}

/// Each pause some input waits at and that can be approved now, once.
fn waiting_pauses<'a>(e: &Entry, run: Option<&'a Run>) -> Vec<&'a RunPause> {
    let mut out: Vec<&RunPause> = vec![];
    let steps = run.into_iter().flat_map(|r| &r.builds).flat_map(|b| &b.inputs).flat_map(|i| &i.steps);
    for p in steps.filter(|s| s.state == State::Waiting).filter_map(|s| s.pause.as_ref()) {
        if !out.contains(&p) && approvable(e, p, None) {
            out.push(p);
        }
    }
    out
}

/// Whether approving `p` (for `file`, or for every file) does something now. The run file keeps
/// saying "waiting" after an approval until the entry runs again, so a pending entry offers only
/// what is not approved yet: that way several files can be approved one after another.
fn approvable(e: &Entry, p: &RunPause, file: Option<&str>) -> bool {
    match e.status {
        State::Waiting => true,
        State::Pending => {
            // The command line may have named the pause without its build.
            let short = p.name.split_once('.').map_or(p.name.as_str(), |(_, n)| n);
            ![p.name.as_str(), short]
                .iter()
                .any(|n| e.approve.contains(*n) || file.is_some_and(|f| e.approve.contains(&format!("{n}={f}"))))
        }
        _ => false,
    }
}

fn approve(id: u64, p: &RunPause, file: Option<&str>) -> Message {
    let inv = Invocation::new("queue.approve").arg("id", Value::Int(id as i64)).arg("pause", Value::Text(p.name.clone()));
    Message::Run(match file {
        Some(f) => inv.arg("file", Value::Text(f.to_string())),
        None => inv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::{app_with, click, shows};
    use abyss_hadal_core::Config;
    use abyss_hadal_core::queue::{CANCELLED, RunBuild, RunStep};
    use std::collections::BTreeMap;

    struct Fixture {
        dir: PathBuf,
        queue: Queue,
        app: App,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        /// A window with the Queue tab in front, over a queue of `n` pending entries.
        fn new(name: &str, n: usize) -> Fixture {
            let dir = std::env::temp_dir().join(format!("hadal-gui-queue-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let queue = Queue::at(dir.join("queue"));
            for i in 1..=n {
                let wf = dir.join(format!("w{i}.tide.hcl"));
                std::fs::write(&wf, "").unwrap();
                queue.add(&wf, None, BTreeMap::new()).unwrap();
            }
            let mut app = app_with(Config { queue_dir: Some(queue.dir().to_path_buf()), ..Config::default() });
            let _ = app.update(Message::Run(Invocation::new("layout.select_tab").arg("panel", Value::Text("queue".into()))));
            Fixture { dir, queue, app }
        }

        fn set(&self, id: u64, status: State, reason: &str) {
            self.queue
                .update(|es| {
                    let e = es.iter_mut().find(|e| e.id == id).unwrap();
                    e.status = status;
                    e.reason = reason.into();
                    Ok(())
                })
                .unwrap();
        }

        /// Files a and b, each waiting at pause `review`.
        fn waiting(&self, id: u64, per_file: bool) {
            let input = |path: &str| RunInput {
                path: path.into(),
                state: State::Waiting,
                steps: vec![
                    RunStep { name: "stub.invert".into(), state: State::Complete, pause: None },
                    RunStep {
                        name: "pause review".into(),
                        state: State::Waiting,
                        pause: Some(RunPause { name: "b.review".into(), per_file }),
                    },
                ],
            };
            let inputs = vec![input("in/a.hstb"), input("in/b.hstb")];
            self.queue.write_run(id, &Run::new(vec![RunBuild { name: "b".into(), inputs }])).unwrap();
            self.set(id, State::Waiting, "waiting at pause review");
        }

        /// What the reader thread does on its next look.
        fn look(&mut self) {
            let snap = load(self.app.shell.queue().as_ref(), self.app.queue.pick);
            let _ = self.app.update(Message::Queue(snap));
        }

        fn click(&mut self, label: &str) -> usize {
            let n = click(&mut self.app, label);
            self.look();
            n
        }

        fn approvals(&self, id: u64) -> Vec<String> {
            self.queue.get(id).unwrap().approve.into_iter().collect()
        }
    }

    #[test]
    fn the_panel_and_status_bar_show_each_entry_as_the_store_has_it() {
        let mut f = Fixture::new("states", 5);
        f.look();
        assert!(shows(&f.app, "No workflow running"));
        assert!(shows(&f.app, "Pending entries start when `tide queue run` runs."));
        f.set(1, State::Complete, "");
        f.set(2, State::Failed, "in/a.hstb: engine refused\nmore");
        f.set(3, State::Running, "");
        f.set(4, State::Waiting, "waiting at pause review");
        f.look();
        for e in f.queue.list().unwrap() {
            assert!(shows(&f.app, e.status.as_str()), "{}", e.status);
            assert!(shows(&f.app, &format!("w{}.tide.hcl", e.id)));
        }
        assert!(shows(&f.app, "in/a.hstb: engine refused"), "the reason's first line");
        assert!(shows(&f.app, "3 w3.tide.hcl: running"), "status bar");
        assert!(!shows(&f.app, "Pending entries start when `tide queue run` runs."));
    }

    /// #171: a long reason is cut in the list, so entries keep one height, and is whole below it.
    #[test]
    fn a_long_reason_takes_one_line_in_the_list() {
        let mut f = Fixture::new("reason", 3);
        let mut third_row = |reason: &str| {
            f.set(2, State::Failed, reason);
            f.look();
            iced_test::simulator(f.app.view()).find("w3.tide.hcl").unwrap().bounds().y
        };
        let long = "/a/long/folder/name/in/a.hstb: export failed ".repeat(20);
        assert_eq!(third_row("short"), third_row(&long));
        f.click("w2.tide.hcl");
        let mut ui = iced_test::simulator(f.app.view());
        let tall = ui.find(iced_test::selector::id(REASON)).unwrap().bounds().height;
        assert!(tall > 3.0 * f.app.look.t.type_.ui.size, "wrapped in the detail: {tall}");
    }

    #[test]
    fn cancel_runs_the_command_and_the_entry_shows_failed_cancelled() {
        let mut f = Fixture::new("cancel", 2);
        f.look();
        assert_eq!(f.click("w1.tide.hcl"), 1, "picks entry 1");
        assert_eq!(f.click("Cancel"), 1);
        assert_eq!(f.app.status, "Cancelled entry 1", "queue.cancel's own message");
        let e = f.queue.get(1).unwrap();
        assert_eq!((e.status, e.reason.as_str()), (State::Failed, CANCELLED));
        assert_eq!(f.queue.get(2).unwrap().status, State::Pending);
        assert!(shows(&f.app, "failed") && shows(&f.app, CANCELLED));
        assert_eq!(f.click("Cancel"), 0, "nothing left to cancel");
        // Under a live runner the entry keeps running until the runner stops it.
        f.set(2, State::Running, "");
        let _lock = f.queue.runner_lock().unwrap().unwrap();
        f.click("w2.tide.hcl");
        assert_eq!(f.click("Cancel"), 1);
        assert!(f.queue.get(2).unwrap().cancel);
        assert!(shows(&f.app, "running (cancelling)") && shows(&f.app, "2 w2.tide.hcl: running (cancelling)"));
        assert_eq!(f.click("Cancel"), 0);
    }

    #[test]
    fn a_shared_pause_is_approved_once_for_every_file() {
        let mut f = Fixture::new("shared", 1);
        f.waiting(1, false);
        f.look();
        assert!(shows(&f.app, "in/b.hstb") && shows(&f.app, "pause review"));
        assert!(!shows(&f.app, "Approve"), "a shared pause takes no per-file approval");
        assert_eq!(f.click("Approve b.review"), 1);
        assert_eq!(f.app.status, "Approved b.review for entry 1; it is pending");
        assert_eq!(f.approvals(1), ["b.review"]);
        assert!(!shows(&f.app, "Approve b.review"), "approved, waiting for the runner");
    }

    #[test]
    fn a_per_file_pause_approves_files_one_after_another() {
        let mut f = Fixture::new("perfile", 1);
        // The test window is small: the canvas's group has room for every row.
        let _ = f
            .app
            .update(Message::Run(Invocation::new("layout.move_tab").arg("panel", Value::Text("queue".into())).arg("group", Value::Int(0))));
        f.waiting(1, true);
        f.look();
        assert_eq!(f.click("Approve"), 1);
        assert_eq!(f.approvals(1), ["b.review=in/a.hstb"]);
        // The entry is pending again; b can still be approved before the runner takes it.
        assert_eq!(f.click("Approve"), 1);
        assert_eq!(f.approvals(1), ["b.review=in/a.hstb", "b.review=in/b.hstb"]);
        assert!(!shows(&f.app, "Approve"));
        // Waiting again at a later look: everything is offered.
        f.waiting(1, true);
        f.look();
        assert_eq!(f.click("Approve all: b.review"), 1);
        assert!(f.approvals(1).contains(&"b.review".to_string()));
    }

    #[test]
    fn an_empty_or_unreadable_queue_says_so() {
        let mut f = Fixture::new("empty", 0);
        f.look();
        assert!(shows(&f.app, "The export queue is empty. Add a workflow with queue.add or `tide queue add`."));
        std::fs::create_dir_all(f.queue.dir()).unwrap();
        std::fs::write(f.queue.dir().join("queue.toml"), "format = 99\nnext_id = 1\n").unwrap();
        f.look();
        let e = f.app.queue.snap.error.clone().unwrap();
        assert!(e.contains("queue format 99") && shows(&f.app, &e));
    }

    /// The reader sends the store at once, then again when another process changes it, and a
    /// queue command of this window restarts it.
    #[test]
    fn the_reader_follows_the_store() {
        use iced::futures::{StreamExt, executor::block_on};
        let mut f = Fixture::new("reader", 1);
        let mut rx = watch(&Watch { dir: f.queue.dir().to_path_buf(), pick: None, nudge: 0 });
        let mut next = || match block_on(rx.next()) {
            Some(Message::Queue(s)) => s,
            m => panic!("{m:?}"),
        };
        assert_eq!(next().entries[0].status, State::Pending);
        f.set(1, State::Running, "");
        assert_eq!(next().entries[0].status, State::Running);
        let before = f.app.queue.nudge;
        f.look();
        f.click("Cancel");
        assert_eq!(f.app.queue.nudge, before + 1);
    }

    #[test]
    fn a_long_run_draws_the_inputs_that_need_a_look_first() {
        let mut inputs: Vec<RunInput> =
            (0..1000).map(|i| RunInput { path: i.to_string(), state: State::Complete, steps: vec![] }).collect();
        inputs[900].state = State::Waiting;
        let d = drawn(&inputs);
        assert_eq!((d.len(), d[0].path.as_str(), d[1].path.as_str()), (MAX_INPUTS, "900", "0"));
        assert_eq!(drawn(&inputs[..3]).len(), 3);
    }
}
