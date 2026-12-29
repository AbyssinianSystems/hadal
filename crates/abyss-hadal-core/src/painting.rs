// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Painting. The shell holds the brush in hand and the stroke under the pointer. An app whose
//! documents can be painted on says so with a [`Painter`], and every such app shares the brush and the
//! command set `brush` (crate `brush-model`).
//!
//! A stroke is one `brush.stroke`, which runs when the stroke is finished. Until then it is a
//! [`LiveStroke`]: no document has it, but the engine gets it with the documents and shows it.

use crate::app::App;
use crate::context::{Context, no_doc};
use crate::docs::{DocId, DocState, Documents};
use crate::jobs::Job;
use crate::shell::Shell;
use brush_model::commands::{BrushHost, Target, stroke_invocation};
use brush_model::{Brush, Mode, Point, Setup, Stroke, Symmetry};
use command_registry::{CommandError, Undo};
use std::sync::Arc;

/// How an app's documents are painted on ([`App::painter`]).
pub trait Painter {
    /// What a stroke of the pointer paints on in this document, or why there is nothing.
    fn target(&self, doc: &dyn DocState) -> Result<Target, String>;

    /// Adds a finished stroke to the document's state. Undo brings back the state from before, and so
    /// does an error.
    fn paint(&self, doc: &mut dyn DocState, target: Target, stroke: Stroke) -> Result<(), String>;
}

/// A stroke that is not finished. Cheap to clone.
#[derive(Clone, Debug)]
pub struct LiveStroke {
    /// No other stroke has it. A stroke only ever gains points.
    pub id: u64,
    pub target: Target,
    pub setup: Arc<Setup>,
    pub points: Arc<Vec<Point>>,
}

impl PartialEq for LiveStroke {
    fn eq(&self, o: &LiveStroke) -> bool {
        (self.id, self.points.len()) == (o.id, o.points.len())
    }
}

/// What a drag with the left button does on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Moves the view.
    Hand,
    Brush,
    /// The brush, in the mode that erases.
    Eraser,
}

impl Tool {
    /// In the order of the tool rail.
    pub const ALL: [Tool; 3] = [Tool::Hand, Tool::Brush, Tool::Eraser];

    /// The command that takes the tool in hand.
    pub fn command(self) -> &'static str {
        match self {
            Tool::Hand => "tool.hand",
            Tool::Brush => "tool.brush",
            Tool::Eraser => "tool.eraser",
        }
    }
}

#[derive(Default)]
pub(crate) struct Painting {
    /// The brush is in hand, not the hand tool. Whether it erases is up to its mode.
    painting: bool,
    brush: Brush,
    symmetry: Symmetry,
    live: Option<(DocId, LiveStroke)>,
    last_id: u64,
}

impl Painting {
    pub(crate) fn take(&mut self, tool: Tool) {
        self.painting = tool != Tool::Hand;
        match tool {
            Tool::Hand => {}
            Tool::Eraser => self.brush.mode = Mode::Erase,
            // One that paints behind stays as it is.
            Tool::Brush if self.brush.mode == Mode::Erase => self.brush.mode = Mode::Paint,
            Tool::Brush => {}
        }
    }

    pub(crate) fn live(&self) -> Option<&(DocId, LiveStroke)> {
        self.live.as_ref()
    }

    /// Lets go of a stroke on a document that is closed.
    pub(crate) fn prune(&mut self, docs: &Documents) {
        self.live.take_if(|(doc, _)| docs.get(*doc).is_none());
    }

    /// Lets go of stroke `id`, which an engine will not paint.
    pub(crate) fn refused(&mut self, id: u64) {
        self.live.take_if(|(_, s)| s.id == id);
    }
}

fn no_painter(doc: &str) -> String {
    format!("`{doc}` cannot be painted on")
}

impl Context {
    fn painter(&self, app: &str) -> Option<&dyn Painter> {
        self.app(app)?.app.painter()
    }
}

impl BrushHost for Context {
    fn brush(&mut self) -> &mut Brush {
        &mut self.painting.brush
    }

    fn symmetry(&mut self) -> &mut Symmetry {
        &mut self.painting.symmetry
    }

    fn paint(&mut self, target: Target, stroke: Stroke) -> Result<Undo<Context>, String> {
        if stroke.points.is_empty() {
            return Err("a stroke needs at least one point".into());
        }
        let doc = self.docs.active_mut().ok_or_else(no_doc)?;
        let painter = self.apps.iter().find(|a| a.id == doc.app).and_then(|a| a.app.painter()).ok_or_else(|| no_painter(&doc.name))?;
        let (id, before) = (doc.id, doc.state.clone_box());
        if let Err(e) = painter.paint(&mut *doc.state, target, stroke) {
            doc.state = before;
            return Err(e);
        }
        Ok(Box::new(move |ctx| {
            if let Some(doc) = ctx.docs.get_mut(id) {
                doc.state = before;
            }
        }))
    }
}

/// Adds the command set `brush` if one of `apps` paints.
pub(crate) fn register<'a>(registry: &mut command_registry::Registry<Context>, mut apps: impl Iterator<Item = &'a dyn App>) {
    if apps.any(|a| a.painter().is_some()) {
        brush_model::commands::register(registry);
    }
}

/// The stroke under the pointer, for a window. What it paints reaches the document only through the
/// `brush.stroke` that [`Shell::end_stroke`] runs. Jobs are as for [`Shell::submit`].
impl Shell {
    /// The tool in hand.
    pub fn tool(&self) -> Tool {
        match &self.ctx.painting {
            Painting { painting: false, .. } => Tool::Hand,
            Painting { brush, .. } if brush.mode == Mode::Erase => Tool::Eraser,
            _ => Tool::Brush,
        }
    }

    /// The brush in hand, or the one last used.
    pub fn brush(&self) -> &Brush {
        &self.ctx.painting.brush
    }

    /// How strokes repeat around a point.
    pub fn symmetry(&self) -> &Symmetry {
        &self.ctx.painting.symmetry
    }

    /// Whether the active document's app paints.
    pub fn can_paint(&self) -> bool {
        self.active_doc().is_some_and(|d| self.ctx.painter(d.app).is_some())
    }

    /// Whether a stroke is under way.
    pub fn is_painting(&self) -> bool {
        self.ctx.painting.live.is_some()
    }

    /// Starts a stroke with the brush in hand on the active document. `seed` is where its random
    /// numbers start. Points are in the document's pixels.
    pub fn begin_stroke(&mut self, at: Point, seed: u64) -> Result<Vec<Job>, String> {
        if self.is_painting() {
            return Err("a stroke is already under way".into());
        }
        at.validate()?;
        let doc = self.ctx.docs.active().ok_or_else(no_doc)?;
        let target = self.ctx.painter(doc.app).ok_or_else(|| no_painter(&doc.name))?.target(&*doc.state)?;
        let id = doc.id;
        // As the finished stroke will name them.
        let mut brush = self.ctx.painting.brush.clone();
        for image in brush.images_mut().into_iter().flatten() {
            *image = self.ctx.capture(id, image)?;
        }
        let p = &mut self.ctx.painting;
        p.last_id += 1;
        let setup = Arc::new(Setup { brush, symmetry: p.symmetry, seed });
        p.live = Some((id, LiveStroke { id: p.last_id, target, setup, points: Arc::new(vec![at]) }));
        Ok(self.ctx.pump(false))
    }

    /// Goes on with the stroke, if one is under way. A point no stroke can have, such as one millions
    /// of pixels away, is left out.
    pub fn add_to_stroke(&mut self, points: &[Point]) -> Vec<Job> {
        let Some((_, live)) = &mut self.ctx.painting.live else { return vec![] };
        Arc::make_mut(&mut live.points).extend(points.iter().filter(|p| p.validate().is_ok()));
        self.ctx.pump(false)
    }

    /// Finishes the stroke: runs its `brush.stroke` on the document it was started on, whichever is
    /// active by now. `None` if there is no stroke.
    pub fn end_stroke(&mut self) -> Option<(Result<String, CommandError>, Vec<Job>)> {
        let (doc, LiveStroke { target, setup, points, .. }) = self.ctx.painting.live.take()?;
        let stroke = Stroke { setup: Arc::unwrap_or_clone(setup), points: Arc::unwrap_or_clone(points) };
        let active = self.ctx.docs.active_id();
        self.ctx.docs.set_active(Some(doc));
        let done = self.submit(&stroke_invocation(target, &stroke));
        self.ctx.docs.set_active(active);
        Some(done)
    }

    /// Gives up the stroke: the document stays as it was before it.
    pub fn cancel_stroke(&mut self) -> Vec<Job> {
        match self.ctx.painting.live.take() {
            Some(_) => self.ctx.pump(false),
            None => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppCommands, Config, EngineDocs, Invocation, PortEngine, Value};
    use brush_model::Setting;
    use std::path::Path;
    use std::sync::Mutex;

    /// What a document holds: the strokes on it. One called `locked.paint` takes none.
    #[derive(Clone, Debug, Default, PartialEq)]
    struct Canvas {
        locked: bool,
        strokes: Vec<Stroke>,
    }

    /// For each sync, how many strokes each document has, and how many points are on the way.
    type Seen = Arc<Mutex<Vec<Vec<(usize, usize)>>>>;

    struct Engine(&'static str, Seen);

    /// More points than this in a stroke, and the engine will not paint it.
    const TOO_LONG: usize = 4;

    impl PortEngine for Engine {
        fn port(&self) -> &'static str {
            self.0
        }
        fn sync(&mut self, docs: &mut EngineDocs) -> Result<(), String> {
            let points = |d: &crate::EngineDoc| d.stroke().map_or(0, |s| s.points.len());
            let of = |d: &crate::EngineDoc| (d.state_as::<Canvas>().map_or(0, |c| c.strokes.len()), points(d));
            self.1.lock().unwrap().push(docs.iter().map(of).collect());
            match docs.iter().find(|d| points(d) > TOO_LONG).and_then(|d| Some(d.stroke()?.id)) {
                Some(id) => {
                    docs.refuse_stroke(id);
                    Err("the stroke is too long".into())
                }
                None => Ok(()),
            }
        }
        fn export(&mut self, _: DocId, _: &Path) -> Result<u64, String> {
            Err("no".into())
        }
    }

    struct Paints(Seen);

    impl App for Paints {
        fn id(&self) -> &'static str {
            "paints"
        }
        fn commands(&self, _: &mut AppCommands<'_>) {}
        fn file_types(&self) -> &'static [&'static str] {
            &["paint"]
        }
        fn new_doc(&self, source: &Path) -> Box<dyn DocState> {
            Box::new(Canvas { locked: source.ends_with("locked.paint"), strokes: vec![] })
        }
        fn painter(&self) -> Option<&dyn Painter> {
            Some(self)
        }
        fn engines(&mut self) -> Vec<Box<dyn PortEngine>> {
            vec![Box::new(Engine("canvas", self.0.clone()))]
        }
    }

    impl Painter for Paints {
        fn target(&self, doc: &dyn DocState) -> Result<Target, String> {
            let canvas = doc.as_any().downcast_ref::<Canvas>().unwrap();
            if canvas.locked { Err("it is locked".into()) } else { Ok(Target { layer: 1, mask: None }) }
        }
        fn paint(&self, doc: &mut dyn DocState, target: Target, stroke: Stroke) -> Result<(), String> {
            doc.as_any_mut().downcast_mut::<Canvas>().unwrap().strokes.push(stroke);
            if target.layer == 1 { Ok(()) } else { Err(format!("no layer {}", target.layer)) }
        }
    }

    /// An app that does not paint, with an engine of its own.
    struct Plain(Seen);

    impl App for Plain {
        fn id(&self) -> &'static str {
            "plain"
        }
        fn commands(&self, _: &mut AppCommands<'_>) {}
        fn file_types(&self) -> &'static [&'static str] {
            &["plain"]
        }
        fn new_doc(&self, _: &Path) -> Box<dyn DocState> {
            Box::new(())
        }
        fn engines(&mut self) -> Vec<Box<dyn PortEngine>> {
            vec![Box::new(Engine("other", self.0.clone()))]
        }
    }

    struct Test {
        shell: Shell,
        dir: tempfile::TempDir,
        seen: Seen,
        other: Seen,
    }

    impl Test {
        fn new() -> Test {
            let (seen, other) = (Seen::default(), Seen::default());
            let apps: Vec<Box<dyn App>> = vec![Box::new(Paints(seen.clone())), Box::new(Plain(other.clone()))];
            Test { shell: Shell::new(Config::default(), apps).0, dir: tempfile::tempdir().unwrap(), seen, other }
        }

        fn open(&mut self, name: &str) {
            let path = self.dir.path().join(name);
            std::fs::write(&path, b"x").unwrap();
            self.run("file.open", &[("path", path.to_str().unwrap())]).unwrap();
            self.taken();
        }

        fn run(&mut self, id: &str, args: &[(&str, &str)]) -> Result<String, String> {
            let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, Value::Text(v.to_string())));
            self.shell.run(&inv).map_err(|e| e.to_string())
        }

        fn begin(&mut self) {
            let jobs = self.shell.begin_stroke(point(0), 7).unwrap();
            self.finish(jobs).unwrap();
        }

        fn add(&mut self, points: std::ops::Range<u8>) -> Result<(), String> {
            let jobs = self.shell.add_to_stroke(&points.map(point).collect::<Vec<_>>());
            self.finish(jobs)
        }

        fn end(&mut self) -> Result<(), String> {
            let (r, jobs) = self.shell.end_stroke().expect("a stroke is under way");
            r.map_err(|e| e.to_string())?;
            self.finish(jobs)
        }

        fn finish(&mut self, mut jobs: Vec<Job>) -> Result<(), String> {
            let mut done = Ok(());
            while let Some(job) = jobs.pop() {
                let (r, more) = self.shell.finish(job.run());
                done = done.and(r.map(drop).map_err(|e| e.to_string()));
                jobs.extend(more);
            }
            done
        }

        fn taken(&mut self) -> Vec<Vec<(usize, usize)>> {
            self.other.lock().unwrap().clear();
            std::mem::take(&mut self.seen.lock().unwrap())
        }

        fn strokes(&self) -> Vec<Stroke> {
            self.shell.active_doc().unwrap().state_as::<Canvas>().unwrap().strokes.clone()
        }
    }

    fn point(i: u8) -> Point {
        Point::new(f32::from(i) / 3.0, 5.0, f32::from(i))
    }

    #[test]
    fn a_stroke_shows_as_it_grows_and_is_one_edit() {
        let mut t = Test::new();
        t.open("a.paint");
        t.run("brush.size", &[]).unwrap_err();
        t.shell.run(&Invocation::new("brush.size").arg("value", Value::Float(40.0))).unwrap();
        t.run("brush.mode", &[("mode", "erase")]).unwrap();
        t.taken();
        t.begin();
        t.add(1..3).unwrap();
        // The brush in hand changes, but not the stroke.
        t.run("brush.reset", &[]).unwrap();
        assert!(t.shell.history().0.is_empty() && t.strokes().is_empty(), "nothing is done yet");
        assert!(t.other.lock().unwrap().is_empty(), "an engine that has no part in it is left alone");
        t.end().unwrap();
        assert_eq!(t.taken(), [[(0, 1)], [(0, 3)], [(1, 0)]]);

        let brush = Brush { mode: Mode::Erase, ..Brush::default().with(Setting::Size, 40.0) };
        let want = Stroke { setup: Setup { brush, seed: 7, ..Setup::default() }, points: (0..3).map(point).collect() };
        assert_eq!(t.strokes(), std::slice::from_ref(&want));
        assert_eq!(t.shell.history().0.iter().map(|e| &e.invocation.id[..]).collect::<Vec<_>>(), ["brush.stroke"]);
        t.run("history.undo", &[]).unwrap();
        assert!(t.strokes().is_empty());
        t.run("history.redo", &[]).unwrap();
        assert_eq!(t.strokes(), [want]);
    }

    #[test]
    fn a_cancelled_stroke_leaves_nothing() {
        let mut t = Test::new();
        t.open("a.paint");
        t.begin();
        let jobs = t.shell.cancel_stroke();
        t.finish(jobs).unwrap();
        assert_eq!(t.taken(), [[(0, 1)], [(0, 0)]]);
        assert!(t.shell.end_stroke().is_none() && t.shell.cancel_stroke().is_empty());
        assert!(t.shell.add_to_stroke(&[point(1)]).is_empty());
        assert!(t.shell.history().0.is_empty());
    }

    #[test]
    fn a_stroke_stays_on_its_document() {
        let mut t = Test::new();
        t.open("a.paint");
        t.begin();
        // As when a file that was loading opens during it.
        t.open("b.paint");
        t.add(1..2).unwrap();
        assert_eq!(t.taken(), [[(0, 2), (0, 0)]]);
        t.end().unwrap();
        assert!(t.strokes().is_empty(), "`b` is active");
        t.shell.run(&Invocation::new("doc.select").arg("index", Value::Int(0))).unwrap();
        assert_eq!(t.strokes().len(), 1);

        t.begin();
        t.run("file.close", &[]).unwrap();
        assert!(!t.shell.is_painting(), "it goes with its document");
    }

    #[test]
    fn a_stroke_the_engine_refuses_is_let_go() {
        let mut t = Test::new();
        t.open("a.paint");
        t.begin();
        assert_eq!(t.add(1..6).unwrap_err(), "the stroke is too long");
        assert!(!t.shell.is_painting());
        assert_eq!(t.taken().last().unwrap(), &[(0, 0)], "the engine hears that it is gone");
        assert!(!t.shell.out_of_sync(t.shell.docs().active_id().unwrap()));
        t.begin();
        t.end().unwrap();
        assert_eq!(t.strokes().len(), 1);
    }

    #[test]
    fn what_cannot_be_painted_on_says_so() {
        let mut t = Test::new();
        assert_eq!(t.shell.begin_stroke(point(0), 0).unwrap_err(), "no open document");
        t.open("locked.paint");
        assert!(t.shell.can_paint());
        assert_eq!(t.shell.begin_stroke(point(0), 0).unwrap_err(), "it is locked");
        let stroke = |layer, points| [("layer", layer), ("brush", ""), ("points", points)];
        assert_eq!(t.run("brush.stroke", &stroke("2", "1,1")).unwrap_err(), "no layer 2");
        assert!(t.run("brush.stroke", &stroke("1", "")).unwrap_err().contains("at least one point"));
        assert!(t.strokes().is_empty() && t.shell.history().0.is_empty(), "a refused stroke leaves nothing");
        t.open("a.plain");
        assert!(!t.shell.can_paint());
        assert_eq!(t.shell.begin_stroke(point(0), 0).unwrap_err(), "`a.plain` cannot be painted on");
        assert_eq!(t.run("brush.stroke", &stroke("1", "1,1")).unwrap_err(), "`a.plain` cannot be painted on");
    }

    #[test]
    fn the_eraser_is_the_brush_in_another_mode() {
        let mut t = Test::new();
        assert_eq!(t.shell.tool(), Tool::Hand);
        t.shell.run(&Invocation::new("brush.size").arg("value", Value::Float(40.0))).unwrap();
        for tool in [Tool::Eraser, Tool::Brush, Tool::Hand] {
            t.run(tool.command(), &[]).unwrap();
            assert_eq!((t.shell.tool(), t.shell.brush().get(Setting::Size)), (tool, 40.0));
        }
        t.run("brush.mode", &[("mode", "behind")]).unwrap();
        assert_eq!(t.shell.tool(), Tool::Hand, "it stays in hand");
        t.run("tool.brush", &[]).unwrap();
        assert_eq!(t.shell.brush().mode, Mode::Behind);
        t.run("brush.mode", &[("mode", "erase")]).unwrap();
        assert_eq!(t.shell.tool(), Tool::Eraser);
    }

    #[test]
    fn without_an_app_that_paints_there_are_no_brush_commands() {
        let sets = |apps| Shell::new(Config::default(), apps).0.registry().sets().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(sets(vec![Box::new(Plain(Seen::default()))]), ["hadal", "plain"]);
        assert_eq!(sets(vec![Box::new(Paints(Seen::default()))]), ["hadal", "paints", "brush"]);
    }
}
