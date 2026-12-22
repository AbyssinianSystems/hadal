// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The frame watchdog (ADR-030): what each GUI frame spent its time on, and a report when one
//! took too long.
//!
//! The GUI redraws on demand, so the time between two frames is mostly idle time and says
//! nothing. A frame here starts at the first thing that made it necessary (a message handled, a
//! view built, or the previous frame when that one asked for another) and ends when its present
//! returns. Every time comes in from outside, so this module needs no window and no GPU.

use std::collections::VecDeque;
use std::fmt::{self, Write};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// A frame at least this long is reported.
pub const LONG_FRAME: Duration = Duration::from_millis(100);
/// Frames kept for `app.save_frame_times`. More than one `hadal --bench` run (900).
pub const KEEP_FRAMES: usize = 1024;
/// At most [`REPORT_BURST`] reports per this long, so a machine where every frame is slow (a
/// software rasteriser) does not flood the log. The next report says how many were left out.
pub const REPORT_WINDOW: Duration = Duration::from_secs(10);
/// More than one, because hitches come in groups: at start, two of the first few frames are long.
pub const REPORT_BURST: u32 = 5;

/// The parts of a frame, in the order they happen. Their times add up to the frame's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The app handling messages.
    Update,
    /// The app building its widget tree.
    View,
    /// From the cause to the redraw, outside the app: the toolkit laying out the new tree and
    /// handling events, or the window system holding the redraw back.
    Wait,
    /// From the redraw to acquiring the surface texture, outside the app: the toolkit's own
    /// widget events, layout and draw lists.
    Draw,
    /// `get_current_texture`: waiting for the compositor or driver to free a texture. Vsync
    /// normally shows here.
    Acquire,
    /// Between acquire and present: uploads, every `prepare`, text, encoding and submit.
    Render,
    /// Handing the texture to the compositor or driver.
    Present,
}

impl Phase {
    pub const ALL: [Phase; 7] = [Phase::Update, Phase::View, Phase::Wait, Phase::Draw, Phase::Acquire, Phase::Render, Phase::Present];

    pub fn name(self) -> &'static str {
        match self {
            Phase::Update => "update",
            Phase::View => "view",
            Phase::Wait => "wait",
            Phase::Draw => "draw",
            Phase::Acquire => "acquire",
            Phase::Render => "render",
            Phase::Present => "present",
        }
    }
}

/// One finished frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Counts from 1 at start.
    pub number: u64,
    /// When its present returned, since the watchdog started.
    pub ended: Duration,
    pub total: Duration,
    /// By [`Phase::ALL`]'s order.
    phases: [Duration; Phase::ALL.len()],
    /// The longest canvas `prepare` inside the render phase, on the CPU.
    pub prepare: Duration,
    /// Canvas tiles uploaded.
    pub uploads: usize,
    /// The last command run before the frame ended, in this frame or an earlier one.
    pub command: Option<String>,
    /// The window had focus for the whole frame.
    pub focused: bool,
}

impl Frame {
    pub fn phase(&self, p: Phase) -> Duration {
        self.phases[p as usize]
    }

    /// The phase that took the longest.
    pub fn mostly(&self) -> Phase {
        Phase::ALL.into_iter().max_by_key(|p| self.phase(*p)).expect("phases")
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// A long frame, as one log line.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub frame: Frame,
    /// Long frames since the last report that got none of their own.
    pub skipped: u32,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = &self.frame;
        write!(f, "long frame {}: {:.0} ms, mostly {};", r.number, ms(r.total), r.mostly().name())?;
        for p in Phase::ALL {
            write!(f, " {} {:.1}", p.name(), ms(r.phase(p)))?;
        }
        write!(
            f,
            "; longest prepare {:.1} ms, {} uploads; last command {}; {}",
            ms(r.prepare),
            r.uploads,
            r.command.as_deref().unwrap_or("none"),
            if r.focused { "focused" } else { "not focused" }
        )?;
        if self.skipped > 0 {
            write!(f, "; {} more long frames since the last report", self.skipped)?;
        }
        Ok(())
    }
}

/// The frame being put together.
#[derive(Debug, Default)]
struct Open {
    start: Option<Instant>,
    redraw: Option<Instant>,
    update: Duration,
    view: Duration,
    /// Update and view time before the redraw began.
    before: Duration,
    acquire: Duration,
    /// When the last acquire returned.
    acquired: Option<Instant>,
    prepare: Duration,
    uploads: usize,
    unfocused: bool,
    /// This frame asked for another one straight after it.
    again: bool,
}

#[derive(Debug)]
struct State {
    began: Instant,
    open: Open,
    unfocused: bool,
    continuous: bool,
    command: Option<String>,
    count: u64,
    recent: VecDeque<Frame>,
    reports: Option<Sender<Report>>,
    /// When the current report window began, and the reports made in it.
    window: Option<(Instant, u32)>,
    skipped: u32,
}

/// Follows the GUI's frames. Cheap enough to stay on: a few clock reads and one uncontended
/// lock each time something is noted.
#[derive(Debug)]
pub struct Frames(Mutex<State>);

impl Default for Frames {
    fn default() -> Frames {
        Frames::new(None)
    }
}

impl Frames {
    /// Long frames go to `reports`. A channel, because the caller that ends a frame may be
    /// inside a log subscriber, where nothing may log.
    pub fn new(reports: Option<Sender<Report>>) -> Frames {
        Frames(Mutex::new(State {
            began: Instant::now(),
            open: Open::default(),
            unfocused: false,
            continuous: false,
            command: None,
            count: 0,
            recent: VecDeque::new(),
            reports,
            window: None,
            skipped: 0,
        }))
    }

    /// Timing must never take the GUI down, so a poisoned lock is used as it is.
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every frame follows straight from the one before (`hadal --bench`).
    pub fn set_continuous(&self) {
        self.state().continuous = true;
    }

    /// The app handled a message from `start` to `end`.
    pub fn update(&self, start: Instant, end: Instant) {
        let open = &mut self.state().open;
        open.start.get_or_insert(start);
        let d = end.saturating_duration_since(start);
        open.update += d;
        if open.redraw.is_none() {
            open.before += d;
        }
    }

    /// The app built its view from `start` to `end`.
    pub fn view(&self, start: Instant, end: Instant) {
        let open = &mut self.state().open;
        open.start.get_or_insert(start);
        let d = end.saturating_duration_since(start);
        open.view += d;
        if open.redraw.is_none() {
            open.before += d;
        }
    }

    pub fn command(&self, id: &str) {
        self.state().command = Some(id.to_string());
    }

    pub fn focus(&self, gained: bool) {
        let mut s = self.state();
        s.unfocused = !gained;
        s.open.unfocused |= !gained;
    }

    /// The window began to redraw. The toolkit may say so more than once a frame.
    pub fn redraw(&self, at: Instant) {
        let open = &mut self.state().open;
        open.start.get_or_insert(at);
        open.redraw.get_or_insert(at);
    }

    /// The frame being drawn wants another one straight after it.
    pub fn again(&self) {
        self.state().open.again = true;
    }

    /// `get_current_texture` ran from `start` to `end`.
    pub fn acquire(&self, start: Instant, end: Instant) {
        let open = &mut self.state().open;
        open.start.get_or_insert(start);
        open.redraw.get_or_insert(start);
        open.acquire += end.saturating_duration_since(start);
        open.acquired = Some(end);
    }

    /// The canvas prepared its part of the frame.
    pub fn prepare(&self, took: Duration, uploads: usize) {
        let open = &mut self.state().open;
        open.prepare = open.prepare.max(took);
        open.uploads += uploads;
    }

    /// The present ran from `start` to `end`: the frame is over.
    pub fn present(&self, start: Instant, end: Instant) {
        let mut s = self.state();
        let next = Open { start: (s.open.again || s.continuous).then_some(end), unfocused: s.unfocused, ..Open::default() };
        let o = std::mem::replace(&mut s.open, next);
        let redraw = o.redraw.unwrap_or(start);
        let mut wait = redraw.saturating_duration_since(o.start.unwrap_or(redraw)).saturating_sub(o.before);
        // A minimised or covered window may not be asked to redraw until it is shown again.
        // Without focus that is the likely reason for a wait, not a hitch.
        if o.unfocused {
            wait = Duration::ZERO;
        }
        let drawing = end.saturating_duration_since(redraw);
        let present = end.saturating_duration_since(start);
        let render = start.saturating_duration_since(o.acquired.unwrap_or(start));
        // What is left of the redraw is the toolkit's: this keeps the phases adding up.
        let app = (o.update + o.view).saturating_sub(o.before);
        let draw = drawing.saturating_sub(app + o.acquire + render + present);
        s.count += 1;
        let frame = Frame {
            number: s.count,
            ended: end.saturating_duration_since(s.began),
            total: o.before + wait + drawing,
            phases: [o.update, o.view, wait, draw, o.acquire, render, present],
            prepare: o.prepare,
            uploads: o.uploads,
            command: s.command.clone(),
            focused: !o.unfocused,
        };
        if frame.total >= LONG_FRAME {
            let (since, made) = s.window.filter(|(at, _)| end.saturating_duration_since(*at) < REPORT_WINDOW).unwrap_or((end, 0));
            if made == REPORT_BURST {
                s.skipped += 1;
            } else {
                s.window = Some((since, made + 1));
                let skipped = std::mem::take(&mut s.skipped);
                if let Some(tx) = &s.reports {
                    // The receiver may be gone as the app exits.
                    let _ = tx.send(Report { frame: frame.clone(), skipped });
                }
            }
        }
        if s.recent.len() == KEEP_FRAMES {
            s.recent.pop_front();
        }
        s.recent.push_back(frame);
    }

    /// The last [`KEEP_FRAMES`] frames, oldest first.
    pub fn recent(&self) -> Vec<Frame> {
        self.state().recent.iter().cloned().collect()
    }
}

/// `frames` as CSV with a header line. Times are in milliseconds.
pub fn to_csv(frames: &[Frame]) -> String {
    let mut out = String::from("frame,ended_ms,total_ms");
    for p in Phase::ALL {
        let _ = write!(out, ",{}_ms", p.name());
    }
    out.push_str(",longest_prepare_ms,uploads,focused,last_command\n");
    for f in frames {
        let _ = write!(out, "{},{:.3},{:.3}", f.number, ms(f.ended), ms(f.total));
        for p in Phase::ALL {
            let _ = write!(out, ",{:.3}", ms(f.phase(p)));
        }
        // Command ids are dotted words, so nothing needs quoting.
        let _ = writeln!(out, ",{:.3},{},{},{}", ms(f.prepare), f.uploads, f.focused, f.command.as_deref().unwrap_or(""));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    struct Rig {
        t0: Instant,
        frames: Frames,
        reports: Receiver<Report>,
    }

    impl Rig {
        fn new() -> Rig {
            let (tx, reports) = channel();
            Rig { t0: Instant::now(), frames: Frames::new(Some(tx)), reports }
        }

        fn at(&self, ms: u64) -> Instant {
            self.t0 + Duration::from_millis(ms)
        }

        /// A message at `ms`, then a redraw that ends `took` ms later, all of it in acquire.
        fn frame(&self, ms: u64, took: u64) {
            self.frames.update(self.at(ms), self.at(ms));
            self.frames.redraw(self.at(ms));
            self.frames.acquire(self.at(ms), self.at(ms + took));
            self.frames.present(self.at(ms + took), self.at(ms + took));
        }

        fn last(&self) -> Frame {
            self.frames.recent().pop().expect("a frame")
        }
    }

    fn millis(f: &Frame) -> Vec<u128> {
        Phase::ALL.iter().map(|p| f.phase(*p).as_millis()).collect()
    }

    #[test]
    fn phases_are_attributed_and_add_up() {
        let r = Rig::new();
        let f = &r.frames;
        f.command("view.pan");
        f.update(r.at(0), r.at(3));
        f.view(r.at(3), r.at(5));
        f.redraw(r.at(12)); // 7 ms of layout or waiting
        f.update(r.at(13), r.at(14)); // a message from the redraw itself
        f.view(r.at(14), r.at(16));
        f.redraw(r.at(16)); // said again; the first one counts
        f.acquire(r.at(20), r.at(50));
        f.prepare(Duration::from_millis(6), 26);
        f.prepare(Duration::from_millis(2), 1);
        f.present(r.at(170), r.at(175));
        let got = r.last();
        assert_eq!(millis(&got), [4, 4, 7, 5, 30, 120, 5]);
        assert_eq!(got.total.as_millis(), 175);
        assert_eq!(got.total, Phase::ALL.iter().map(|p| got.phase(*p)).sum());
        assert_eq!(got.mostly(), Phase::Render);
        assert_eq!(
            r.reports.try_recv().unwrap().to_string(),
            "long frame 1: 175 ms, mostly render; update 4.0 view 4.0 wait 7.0 draw 5.0 acquire 30.0 render 120.0 present 5.0; \
             longest prepare 6.0 ms, 27 uploads; last command view.pan; focused"
        );
    }

    #[test]
    fn idle_time_between_frames_is_not_a_long_frame() {
        let r = Rig::new();
        r.frame(0, 10);
        r.frame(60_000, 10);
        assert_eq!(r.last().total.as_millis(), 10);
        assert!(r.reports.try_recv().is_err());
    }

    #[test]
    fn a_frame_that_was_asked_for_counts_from_the_one_before() {
        let r = Rig::new();
        r.frames.update(r.at(0), r.at(1));
        r.frames.redraw(r.at(1));
        r.frames.again();
        r.frames.present(r.at(2), r.at(3));
        // Nothing happens on this thread until the redraw 200 ms later.
        r.frames.redraw(r.at(203));
        r.frames.present(r.at(204), r.at(205));
        assert_eq!(r.last().total.as_millis(), 202);
        assert_eq!(r.last().mostly(), Phase::Wait);
        assert!(r.reports.try_recv().is_ok());
        // That one asked for nothing, so the next starts on its own.
        r.frame(900, 5);
        assert_eq!(r.last().total.as_millis(), 5);
    }

    #[test]
    fn waiting_without_focus_is_not_counted_but_slow_drawing_is() {
        let r = Rig::new();
        r.frames.focus(false);
        r.frames.update(r.at(0), r.at(2));
        // Shown again a minute later. Focus comes back before the redraw.
        r.frames.focus(true);
        r.frames.redraw(r.at(60_000));
        r.frames.present(r.at(60_005), r.at(60_006));
        assert_eq!((r.last().total.as_millis(), r.last().focused), (8, false));
        assert!(r.reports.try_recv().is_err());

        r.frames.focus(false);
        r.frame(61_000, 150);
        assert_eq!(r.last().total.as_millis(), 150);
        assert!(r.reports.try_recv().unwrap().to_string().ends_with("not focused"));

        r.frames.focus(true);
        r.frame(70_000, 5);
        r.frame(71_000, 5);
        assert!(r.last().focused);
    }

    #[test]
    fn reports_are_limited_and_count_what_they_leave_out() {
        let r = Rig::new();
        r.frame(0, 99); // just under
        for i in 0..10 {
            r.frame(200 + i * 100, 100); // ends at 300, 400, .. 1200
        }
        r.frame(10_200, 100);
        let got: Vec<(u64, u32)> = r.reports.try_iter().map(|p| (p.frame.number, p.skipped)).collect();
        // The last ends ten seconds after the first; five of those between got no line.
        assert_eq!(got, [(2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (12, 5)]);
    }

    #[test]
    fn a_frame_retried_after_a_lost_surface_still_adds_up() {
        let r = Rig::new();
        r.frames.update(r.at(0), r.at(1));
        r.frames.redraw(r.at(1));
        r.frames.acquire(r.at(2), r.at(4)); // failed: no present follows
        r.frames.redraw(r.at(10));
        r.frames.acquire(r.at(11), r.at(12));
        r.frames.present(r.at(15), r.at(16));
        assert_eq!(millis(&r.last()), [1, 0, 0, 8, 3, 3, 1]);
        assert_eq!(r.last().total.as_millis(), 16);
    }

    #[test]
    fn the_newest_frames_are_kept() {
        let r = Rig::new();
        for i in 0..KEEP_FRAMES as u64 + 5 {
            r.frame(i * 10, 1);
        }
        let kept = r.frames.recent();
        assert_eq!((kept.len(), kept[0].number), (KEEP_FRAMES, 6));
    }

    #[test]
    fn csv_has_a_column_for_every_header() {
        let r = Rig::new();
        r.frame(0, 10);
        r.frames.command("view.fit");
        r.frame(20, 10);
        let csv = to_csv(&r.frames.recent());
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(
            lines[0],
            "frame,ended_ms,total_ms,update_ms,view_ms,wait_ms,draw_ms,acquire_ms,render_ms,present_ms,longest_prepare_ms,uploads,focused,last_command"
        );
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|l| l.split(',').count() == 14), "{csv}");
        assert!(lines[2].ends_with(",true,view.fit"), "{csv}");
    }
}
