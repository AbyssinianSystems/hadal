// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! An app at the other end of a connection, as a program of its own will be (#310): it works as one that is
//! linked in, with the same version of the messages, a newer one or an older one.

mod schema;

use abyss_hadal_app::panel::{Button, Control, Fill, Role, Shows};
use abyss_hadal_app::wire::messages::{Ask, Say};
use abyss_hadal_app::wire::{self, connect, serve};
use abyss_hadal_app::{
    App, Choice, Choices, CommandSpec, Commands, Device, DeviceChoice, DeviceKind, DocAt, DocId, EngineDocs, EngineHealth, EngineRequest,
    EngineState, ExportOptions, ExportTo, ExportType, Invocation, Kept, Kind, Link, LiveStroke, NewFile, Outline, Painter, Panel,
    ParamKind, ParamSpec, PortEngine, Pyramid, Revision, Selects, Shown, Synced, Target, Thumbnail, Thumbnails, Value, link,
};
use abyss_hadal_app::{Fill as FillTile, IMAGE_FILE_TYPES, ImageData, Images};
use abyss_hadal_core::{Config, Shell};
use abyss_hadal_port_image::{Channels, Colour, Depth, EncodeFormat, EncodeSpec, Format, ImageInfo, tiles};
use brush_model::{Point, Setup, Stroke};
use gpu_canvas::TILE_BYTES;
use port_harness::pool::HostPool;
use prost::Message;
use schema::Schema;
use std::collections::BTreeMap;
use std::io::{PipeReader, PipeWriter, Read, Write, pipe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::JoinHandle;

/// Dots: each is a point that was painted.
#[derive(Clone, Debug, Default, PartialEq)]
struct Dots {
    dots: Vec<(u32, u32)>,
    level: f64,
}

struct Sketch;

const SIZE: (u32, u32) = (900, 600);

impl App for Sketch {
    type Doc = Dots;

    fn id(&self) -> &'static str {
        "sketch"
    }
    fn title(&self) -> Option<&'static str> {
        Some("Sketch")
    }
    fn commands_version(&self) -> u32 {
        2
    }
    fn commands(&self, r: &mut Commands<Dots>) {
        let edit = |id, title| CommandSpec::new(id, title, Kind::Edit).needs_document().menu("Image");
        let level = ParamSpec::required("to", ParamKind::Float { min: Some(0.0), max: Some(1.0) }, "Level").choices("sketch.levels");
        r.register(edit("sketch.level", "Level").shortcut("Mod+Shift+L").param(level), |d, a| {
            d.level = a.float("to");
            Ok(())
        });
        let clear = |d: &mut Dots| match std::mem::take(&mut d.dots).is_empty() {
            true => Err("nothing to clear".to_string()),
            false => Ok(()),
        };
        r.register_when(edit("sketch.clear", "Clear"), move |d| clear(&mut d.clone()), move |d, _| clear(d));
        let name = ParamSpec::optional("name", ParamKind::Text, Value::Text("New".into()), "Name");
        r.create(CommandSpec::new("sketch.new", "New", Kind::App).param(name), "dots", |a| {
            let name = a.text("name").to_string();
            Ok(NewFile { name, make: Box::new(|to| std::fs::write(to, "").map_err(|e| e.to_string())) })
        });
        let side = |name| ParamSpec::required(name, ParamKind::Int { min: None, max: None }, name);
        let crop = ["x", "y", "width", "height"].into_iter().fold(edit("sketch.crop", "Crop"), |c, n| c.param(side(n)));
        r.register(crop, |_, _| Ok(()));
        let word = |name| ParamSpec::required(name, ParamKind::Text, name);
        for id in ["sketch.rectangle", "sketch.ellipse"] {
            r.register(["x", "y", "width", "height"].into_iter().fold(edit(id, id).param(word("how")), |c, n| c.param(side(n))), |_, _| {
                Ok(())
            });
        }
        r.register(edit("sketch.lasso", "Lasso").param(word("points")).param(word("how")), |_, _| Ok(()));
        r.register(edit("sketch.none", "None"), |_, _| Ok(()));
        r.upgrade(1, "sketch.level", |i| Ok(Invocation { args: [("to".into(), Value::Float(0.5))].into(), ..i }));
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["dots"]
    }
    fn document_type(&self) -> Option<&'static str> {
        Some("dotsdoc")
    }
    fn exports(&self) -> &'static [ExportType] {
        const TEXT: ExportType = ExportType::new("TXT", &["txt"]);
        &[TEXT, ExportType::JPEG, ExportType::WEBP]
    }
    fn crop(&self) -> Option<&'static str> {
        Some("sketch.crop")
    }
    fn selects(&self) -> Option<Selects> {
        Some(Selects { rectangle: "sketch.rectangle", ellipse: "sketch.ellipse", lasso: "sketch.lasso", none: "sketch.none" })
    }
    fn new_doc(&self, _: &Path) -> Dots {
        Dots::default()
    }
    fn show(&self, d: &Dots) -> Shown {
        let fill = Fill::new(Invocation::new("sketch.level"), "to");
        let controls = vec![
            Control::text("Dots", Role::Status, format!("{} dots", d.dots.len())),
            Control::new("Level", Shows::Slider { value: d.level, on: true, fill }),
            Control::buttons("Actions", vec![Button::new("Clear", Invocation::new("sketch.clear")).on(!d.dots.is_empty())]),
        ];
        Shown { summary: format!("dots={} level={}", d.dots.len(), d.level), panels: vec![Panel::new(Panel::PROPERTIES, controls)] }
    }
    fn painter(&self) -> Option<&dyn Painter<Dots>> {
        Some(self)
    }
    fn choices(&self, _: &Dots, source: &str) -> Choices {
        assert_eq!(source, "sketch.levels");
        Choices { list: vec![Choice { value: Value::Float(0.25), label: "A quarter".into() }], picked: Some(Value::Float(0.25)) }
    }
    fn engines(&mut self) -> Vec<Box<dyn PortEngine<Dots>>> {
        vec![Box::new(Engine::default())]
    }
}

impl Painter<Dots> for Sketch {
    fn target(&self, d: &Dots) -> Result<Target, String> {
        if d.level == 1.0 { Err("full".into()) } else { Ok(Target { layer: 7, mask: Some(1) }) }
    }
    fn paint(&self, d: &mut Dots, _: Target, stroke: Stroke) -> Result<(), String> {
        d.dots.extend(stroke.points.iter().map(at));
        Ok(())
    }
}

fn at(p: &Point) -> (u32, u32) {
    (p.x as u32, p.y as u32)
}

/// Draws the dots white on black, one tile at a time.
#[derive(Default)]
struct Engine {
    drawn: BTreeMap<DocId, (Vec<(u32, u32)>, Pyramid)>,
    blank: Option<Thumbnail>,
    /// Around the first two dots, which stay.
    outline: Option<Outline>,
    /// Gives a thumbnail that no slot of the shared memory holds.
    large: bool,
    health: EngineHealth,
}

impl PortEngine<Dots> for Engine {
    fn port(&self) -> &'static str {
        "dots"
    }
    fn sync(&mut self, docs: &mut EngineDocs<Dots>) -> Result<(), String> {
        self.health.state = EngineState::Up;
        let all: Vec<_> = docs
            .iter()
            .map(|d| {
                let live = d.stroke().iter().flat_map(|s| s.points.iter().map(at)).collect::<Vec<_>>();
                (d.id(), [&d.state().dots[..], &live].concat())
            })
            .collect();
        self.drawn.retain(|id, _| all.iter().any(|(a, _)| a == id));
        // The same pixels each time, so it is only sent once.
        let blank = self.blank.get_or_insert_with(|| Thumbnail::new(2, 1, vec![9; 8])).clone();
        for (id, dots) in all {
            if dots.contains(&(666, 0)) {
                docs.refuse_stroke(5);
                docs.say("That spot is taken.");
                return Err("not there".into());
            }
            let known = self.drawn.get(&id).is_some_and(|(old, _)| dots.starts_with(old));
            if !known {
                let black = vec![0; (SIZE.0 * SIZE.1 * 4) as usize];
                let p = Pyramid::from_rgba8(SIZE.0, SIZE.1, &black);
                docs.set_pixels(id, p.snapshot());
                self.drawn.insert(id, (vec![], p));
            }
            let (old, p) = self.drawn.get_mut(&id).unwrap();
            for (x, y) in &dots[old.len()..] {
                p.write_rgba8(*x, *y, 1, 1, &[255; 4]);
            }
            let n = dots.len() as u8;
            *old = dots;
            docs.edit_pixels(id, p.snapshot());
            let mut layers = Thumbnails::from([
                (Target { layer: 7, mask: None }, blank.clone()),
                (Target { layer: 7, mask: Some(1) }, Thumbnail::new(1, 1, vec![n; 4])),
            ]);
            if self.large {
                layers.insert(Target { layer: 8, mask: None }, Thumbnail::new(300, 300, vec![n; 360_000]));
            }
            docs.set_thumbnails(id, layers);
            if self.drawn[&id].0.len() > 1 {
                let at = |i: usize| self.drawn[&id].0[i];
                let [(x, y), (to_x, to_y)] = [at(0), at(1)].map(|(x, y)| (x as i32, y as i32));
                let around = || Outline::new(vec![vec![[x, y], [to_x, y], [to_x, to_y], [x, to_y]], vec![[-5, 2], [7, 2], [7, -9]]]);
                docs.set_outline(id, self.outline.get_or_insert_with(around).clone());
            }
        }
        Ok(())
    }
    fn export(&mut self, doc: DocId, to: &mut ExportTo) -> Result<u64, String> {
        let path = to.path().to_path_buf();
        if path.ends_with("large") {
            self.large = true;
            return Ok(0);
        }
        if path.ends_with("slow") {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let mut text = format!("{:?}", self.drawn[&doc].0);
        if to.options().quality.is_some() {
            text += &format!(" {:?}", to.options());
            to.say("All dots are round now.");
        }
        std::fs::write(&path, &text).map_err(|e| e.to_string())?;
        Ok(text.len() as u64)
    }
    /// More than fits into one slot of the shared memory.
    fn keep(&mut self, doc: DocId) -> Option<Kept> {
        let n = self.drawn.get(&doc)?.0.len();
        Some(Kept(vec![[1, 2, 3][..].into(), (0..600_000).map(|i| (i + n) as u8).collect::<Vec<_>>().into(), [][..].into()]))
    }
    fn version(&mut self) -> Result<String, String> {
        Ok("dots 4".into())
    }
    fn warm_up(&mut self) -> Result<(), String> {
        self.health.version = Some("dots 4".into());
        Ok(())
    }
    fn has_devices(&self) -> bool {
        true
    }
    fn set_device(&mut self, choice: &DeviceChoice) {
        self.health.last_loss = Some(format!("{choice:?}"));
    }
    fn devices(&mut self) -> Result<Vec<Device>, String> {
        let gpu = Device { id: Device::gpu_id(1, 2, 0), name: "G".into(), kind: DeviceKind::DiscreteGpu, driver: "d".into(), threads: 0 };
        Ok(vec![gpu])
    }
    fn health(&self) -> EngineHealth {
        self.health.clone()
    }
}

/// What happens to the messages on their way.
#[derive(Clone, Copy, PartialEq)]
enum Between {
    Nothing,
    /// One side is newer: everything has a field more, and there are messages the other does not know.
    Newer,
    /// One side is older: it neither sends nor reads what is in [`MISSING`].
    Older,
}

/// What a later version could have added: fields, message kinds, and a kind of control. What one side does not
/// know never reaches the other, whichever of the two it is.
const MISSING: [&str; 25] = [
    "Welcome.minor",
    "ToApp.list_choices",
    "ToApp.warm_up",
    "ToApp.release",
    "ToHadal.thumbnails",
    "ToHadal.outline",
    "Manifest.selects",
    "ToHadal.health",
    "Welcome.version",
    "Manifest.title",
    "Manifest.upgrades",
    "Manifest.crop",
    "Manifest.exports",
    "Export.quality",
    "Export.background",
    "Command.menu",
    "Param.choices",
    "State.blocked",
    "State.no_target",
    "Control.slider",
    "Button.on",
    "Setup.symmetry",
    "Point.tilt",
    "Sync.list_devices",
    "Synced.notices",
];

static SCHEMA: LazyLock<Schema> = LazyLock::new(schema::current);

fn varint(bytes: &mut &[u8]) -> u64 {
    prost::encoding::decode_varint(bytes).unwrap()
}

impl Between {
    /// The bytes of a message of type `of`, changed.
    fn change(self, of: &str, mut bytes: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        let put = |n: u64, out: &mut Vec<u8>| prost::encoding::encode_varint(n, out);
        while !bytes.is_empty() {
            let whole = bytes;
            let key = varint(&mut bytes);
            let field = SCHEMA.get(of).and_then(|t| t.fields.iter().find(|f| u64::from(f.number) == key >> 3)).expect("a known field");
            let inside = match key & 7 {
                0 => {
                    varint(&mut bytes);
                    None
                }
                1 => {
                    bytes = &bytes[8..];
                    None
                }
                5 => {
                    bytes = &bytes[4..];
                    None
                }
                2 => {
                    let len = varint(&mut bytes) as usize;
                    let (inside, rest) = bytes.split_at(len);
                    bytes = rest;
                    Some(inside)
                }
                other => panic!("wire type {other}"),
            };
            if self == Between::Older && MISSING.contains(&&*format!("{of}.{}", field.name)) {
                continue;
            }
            let kind = field.kind.split(' ').next_back().unwrap();
            match inside.filter(|_| SCHEMA.get(kind).is_some_and(|t| !t.is_enum)) {
                Some(inside) => {
                    let new = self.change(kind, inside);
                    put(key, &mut out);
                    put(new.len() as u64, &mut out);
                    out.extend(new);
                }
                None => out.extend(&whole[..whole.len() - bytes.len()]),
            }
        }
        if self == Between::Newer {
            // Field 5000, a number, and 5001, three bytes.
            put(5000 << 3, &mut out);
            put(1, &mut out);
            put(5001 << 3 | 2, &mut out);
            put(3, &mut out);
            out.extend([1, 2, 3]);
        }
        out
    }

    /// A connection's one direction, which carries messages of type `of`.
    fn pipe(self, of: &'static str) -> (PipeReader, PipeWriter) {
        let (from, to) = pipe().unwrap();
        if self == Between::Nothing {
            return (from, to);
        }
        let ((mut from, sender), (receiver, mut to)) = ((from, to), pipe().unwrap());
        std::thread::spawn(move || {
            let mut len = [0; 4];
            while from.read_exact(&mut len).is_ok() {
                let mut body = vec![0; u32::from_le_bytes(len) as usize];
                from.read_exact(&mut body).unwrap();
                let mut all = frame(&self.change(of, &body));
                if self == Between::Newer && of == "ToHadal" {
                    // The answer has a new part, which comes first: an unknown kind, number 900.
                    let id = wire::messages::ToHadal::decode(&body[..]).unwrap().id;
                    if id != 0 {
                        let mut part = wire::messages::ToHadal { id, slots: vec![], say: None }.encode_to_vec();
                        part.extend([0xA2, 0x38, 0]);
                        all.splice(0..0, frame(&part));
                    }
                }
                if self == Between::Newer && of != "ToHadal" {
                    // A request, and one nobody waits for: an unknown kind, number 900.
                    all.extend(frame(&[1 << 3, 0x80, 0x80, 0x40, 0xA2, 0x38, 0]));
                    all.extend(frame(&[0xA2, 0x38, 0]));
                }
                if to.write_all(&all).is_err() {
                    return;
                }
            }
        });
        (receiver, sender)
    }
}

fn frame(body: &[u8]) -> Vec<u8> {
    [&(body.len() as u32).to_le_bytes(), body].concat()
}

/// The sketch app at the other end of a connection.
fn far(between: Between) -> (Arc<dyn Link>, JoinHandle<Result<(), String>>) {
    let (from_hadal, to_app) = between.pipe("ToApp");
    let (from_app, to_hadal) = between.pipe("ToHadal");
    let app = std::thread::spawn(move || serve(from_hadal, to_hadal, |_| link(Sketch), "Sketch", "1.2.3"));
    (connect(from_app, to_app, "0.9.0", None).unwrap(), app)
}

const DOC: DocId = DocId(1);
const PORT: &str = "dots";

fn point(x: u32, y: u32) -> Point {
    Point::new(x as f32, y as f32, 0.0)
}

fn doc_at(revision: Revision, stroke: Option<LiveStroke>) -> DocAt {
    DocAt { id: DOC, revision, source: "a.dots".into(), name: "a".into(), kept: None, stroke }
}

fn live(id: u64, points: &[Point]) -> Option<LiveStroke> {
    Some(LiveStroke { id, target: Target { layer: 7, mask: None }, setup: Setup::default().into(), points: points.to_vec().into() })
}

fn sync(l: &dyn Link, revision: Revision, stroke: Option<LiveStroke>) -> Receiver<Synced> {
    let (reply, answer) = channel();
    l.engine(PORT, EngineRequest::Sync { docs: vec![doc_at(revision, stroke)], list: true, reply });
    answer
}

/// All of an answer, as text and pixels.
fn seen(s: &Synced) -> (String, Vec<Vec<u8>>) {
    let p = s.pixels.first().map(|p| &p.pyramid);
    let tiles = p.into_iter().flat_map(|p| {
        let grid = &p.levels[0];
        (0..grid.tiles_y).flat_map(move |y| (0..grid.tiles_x).map(move |x| p.tile(gpu_canvas::TileKey { level: 0, x, y }).to_vec()))
    });
    let docs: Vec<_> = s.pixels.iter().map(|p| (p.doc, p.edited)).collect();
    let thumbnails: Vec<_> =
        s.thumbnails.iter().map(|(d, t)| (d, t.iter().map(|(of, t)| (of, t.size(), t.rgba())).collect::<Vec<_>>())).collect();
    let rest = (&s.refused, &s.refused_stroke, &s.notices, &s.synced, &s.export, &s.devices);
    (format!("{docs:?} {thumbnails:?} {rest:?}"), tiles.collect())
}

/// Everything a [`Link`] does, as text.
fn tour(l: &dyn Link) -> Vec<String> {
    let mut out = vec![];
    let mut note = |what: String| out.push(what);
    let dir = tempfile::tempdir().unwrap();
    let m = l.manifest();
    note(format!("{m:?}"));
    let args = |id: &str, args: &[(&str, Value)]| {
        let spec = m.commands.iter().find(|c| c.spec.id == id).unwrap().spec.clone();
        spec.validate(&args.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()).unwrap()
    };
    let first = l.open(DOC, Path::new("a.dots")).unwrap();
    let state = |s: &Result<abyss_hadal_app::DocState, String>| {
        let s = s.as_ref().map(|s| (s.revision, s.shown.clone()));
        format!("{s:?} {:?} {:?} {:?}", l.check(DOC, "sketch.clear"), l.check(DOC, "sketch.level"), l.target(DOC))
    };
    note(state(&Ok(first.clone())));
    note(format!("{:?}", l.choices(DOC, "sketch.levels")));
    note(format!("{:?}", l.upgrade(1, Invocation::new("sketch.level"))));
    note(state(&l.run(DOC, "sketch.clear", &args("sketch.clear", &[]))));
    let stroke = Stroke { setup: Setup::default(), points: vec![point(3, 4), point(300, 4)] };
    let painted = l.paint(DOC, Target { layer: 7, mask: None }, stroke);
    note(state(&painted));
    let painted = painted.unwrap().revision;

    let mut points = vec![point(10, 10)];
    let mut answers = vec![sync(l, first.revision, None), sync(l, painted, None)];
    for x in [500, 700, 899] {
        points.push(point(x, 599));
        answers.push(sync(l, painted, live(4, &points)));
    }
    answers.push(sync(l, painted, live(5, &[point(666, 0)])));
    answers.push(sync(l, painted, live(6, &[point(1, 1), point(2, 2)])));
    let mut outline = Outline::default();
    for a in answers {
        let a = a.recv().unwrap();
        let (text, tiles) = seen(&a);
        note(text);
        // An app far away says it once.
        outline = a.outlines.into_iter().next().map_or(outline, |(_, o)| o);
        note(format!("{:?}", outline.loops()));
        note(tiles.iter().map(|t| t.iter().filter(|b| **b != 0).count().to_string()).collect::<Vec<_>>().join(" "));
    }

    let full = l.run(DOC, "sketch.level", &args("sketch.level", &[("to", Value::Float(1.0))]));
    note(state(&full));
    let hold = l.hold(&[(DOC, full.unwrap().revision)]);
    note(state(&l.restore(DOC, painted)));
    note(state(&l.restore(DOC, Revision(99))));
    let (reply, answer) = channel();
    let path = dir.path().join("out.txt");
    let options = ExportOptions { quality: Some(71), background: Some([0.25, 0.5, 1.0]) };
    l.engine(PORT, EngineRequest::Export { docs: vec![doc_at(painted, None)], doc: DOC, path: path.clone(), options, reply });
    note(seen(&answer.recv().unwrap()).0 + &std::fs::read_to_string(path).unwrap());
    l.release(hold);

    let (reply, answer) = channel();
    l.engine(PORT, EngineRequest::Keep(DOC, reply));
    let kept = answer.recv().unwrap().unwrap().0.concat();
    note(format!("{} {:?}", kept.len(), kept.iter().map(|b| u64::from(*b)).sum::<u64>()));
    let (reply, answer) = channel();
    l.engine(PORT, EngineRequest::Keep(DocId(9), reply));
    note(format!("{}", answer.recv().unwrap().is_none()));
    l.engine(PORT, EngineRequest::Device(DeviceChoice::Cpu { id: None, threads: Some(3) }));
    let (reply, answer) = channel();
    l.engine(PORT, EngineRequest::WarmUp(reply));
    let _ = answer.recv();
    note(format!("{:?}", l.health(PORT)));
    let (reply, answer) = channel();
    l.engine(PORT, EngineRequest::Version(reply));
    note(format!("{:?}", answer.recv()));

    let (done, made) = channel();
    let new = dir.path().join("new.dots");
    note(format!("{:?}", l.create("sketch.new", &args("sketch.new", &[]), new.clone(), done)));
    note(format!("{:?} {}", made.recv(), new.exists()));
    let (done, made) = channel();
    note(format!("{:?}", l.create("sketch.new", &args("sketch.new", &[]), dir.path().join("no/new.dots"), done)));
    note(format!("{}", made.recv().unwrap().is_err()));
    l.close(DOC);
    note(format!("{:?}", l.run(DOC, "sketch.clear", &args("sketch.clear", &[])).unwrap_err()));
    l.stop();
    out
}

#[test]
fn an_app_far_away_answers_as_one_that_is_linked_in() {
    let near = tour(&*link(Sketch));
    for between in [Between::Nothing, Between::Newer] {
        let (l, app) = far(between);
        for (far, near) in tour(&*l).iter().zip(&near) {
            assert_eq!(far, near);
        }
        app.join().unwrap().unwrap();
    }
}

struct Test {
    s: Shell,
    dir: PathBuf,
}

impl Test {
    fn new(dir: &Path, between: Between) -> Test {
        let config = Config { documents_dir: Some(dir.join("state")), journal: true, ..Config::default() };
        Test { s: Shell::new(config, vec![far(between).0]).0, dir: dir.into() }
    }
    fn run(&mut self, id: &str, args: &[(&str, Value)]) -> Result<String, String> {
        let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, v.clone()));
        self.s.run(&inv).map_err(|e| e.to_string())
    }
    fn file(&mut self, id: &str, name: &str) -> Result<String, String> {
        let path = self.dir.join(name);
        self.run(id, &[("path", Value::Text(path.to_str().unwrap().into()))])
    }
    fn paint(&mut self, points: &str) {
        let text = |t: &str| Value::Text(t.into());
        self.run("brush.stroke", &[("layer", text("7")), ("brush", text("")), ("points", text(points))]).unwrap();
    }
    #[track_caller]
    fn holds(&mut self, want: &str) {
        self.file("file.export", "out.txt").unwrap();
        assert_eq!(std::fs::read_to_string(self.dir.join("out.txt")).unwrap(), want);
    }
}

/// What Hadal does for an app: opening, painting, undo, saving, crash recovery and export.
#[test]
fn hadal_works_with_an_app_that_is_older_or_newer() {
    for between in [Between::Nothing, Between::Newer, Between::Older] {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.dots"), "").unwrap();
        let mut t = Test::new(d.path(), between);
        t.file("file.open", "a.dots").unwrap();
        t.paint("1,2 3,4");
        t.run("sketch.level", &[("to", Value::Float(0.5))]).unwrap();
        t.paint("5,6");
        t.holds("[(1, 2), (3, 4), (5, 6)]");
        let pixel = |t: &Test, x, y| t.s.active_doc().unwrap().image().unwrap().pyramid.pixel(0, x, y);
        assert_eq!((pixel(&t, 5, 6), pixel(&t, 6, 6)), ([255; 4], [0; 4]));
        t.run("history.undo", &[]).unwrap();
        t.holds("[(1, 2), (3, 4)]");
        assert_eq!(pixel(&t, 5, 6), [0; 4]);
        t.run("history.redo", &[]).unwrap();
        t.file("file.save_as", "a.dotsdoc").unwrap();
        t.run("sketch.clear", &[]).unwrap();
        // Refused by the app, if Hadal was not told that it would be.
        assert!(t.run("sketch.clear", &[]).unwrap_err().contains("nothing to clear"));
        t.paint("8,9");
        // Dropped without quitting, as after a crash.
        drop(t);

        let mut t = Test::new(d.path(), between);
        t.run("doc.recover", &[]).unwrap();
        t.holds("[(8, 9)]");
        t.file("file.open", "a.dotsdoc").unwrap();
        t.holds("[(1, 2), (3, 4), (5, 6)]");

        let shown = t.s.active_doc().unwrap().shown().clone();
        let level = &shown.panels[0].controls[1];
        assert_eq!((shown.summary.as_str(), level.name.as_str()), ("dots=3 level=0.5", "Level"));
        assert_eq!(level.shows == Shows::Unknown, between == Between::Older, "a control one side does not know");
        t.run("sketch.new", &[]).unwrap();
        t.run("app.quit", &[]).unwrap();
    }
}

/// The parts a scenario with the shell does not show.
#[test]
fn what_an_older_side_lacks_is_as_if_it_was_never_there() {
    let (l, app) = far(Between::Older);
    let m = l.manifest();
    assert!(m.title.is_none() && m.upgrades.is_empty() && m.crop.is_none() && m.selects.is_none() && m.commands.len() == 8);
    assert_eq!(m.exports, [ExportType::new("TXT", &["txt"])], "one kind, and no options that the app would not hear of");
    let first = l.open(DOC, Path::new("a.dots")).unwrap();
    // It cannot be asked, so there is no list and the field takes any text.
    assert_eq!(l.choices(DOC, "sketch.levels"), Choices::default());
    assert_eq!(l.check(DOC, "sketch.clear"), Ok(()));
    let mut points = vec![];
    // More than there are slots: those for the pictures it does not know come back too.
    for x in 1..200 {
        points.push(point(x, x));
        let done = sync(&*l, first.revision, live(1, &points)).recv().unwrap();
        assert_eq!((done.pixels.len(), done.thumbnails.len(), done.outlines.len(), done.devices.is_none()), (1, 0, 0, true));
        assert_eq!(done.pixels[0].pyramid.pixel(0, i64::from(x), i64::from(x)), [255; 4]);
    }
    let (reply, answer) = channel();
    l.engine(PORT, EngineRequest::WarmUp(reply));
    let _ = answer.recv();
    assert_eq!(l.health(PORT), EngineHealth::default());
    l.stop();
    app.join().unwrap().unwrap();
}

fn say_hello(major: u32) -> Vec<u8> {
    let hello = wire::messages::Hello { major, minor: 4, app: "Sketch".into(), version: "7.0.0".into() };
    let mut body = vec![];
    wire::messages::ToHadal { id: 0, slots: vec![], say: Some(Say::Hello(hello)) }.encode(&mut body).unwrap();
    frame(&body)
}

#[test]
fn a_version_that_does_not_fit_is_refused_and_both_sides_hear_why() {
    let major = wire::VERSION.major + 1;
    let (from_hadal, to_app) = pipe().unwrap();
    let why = connect(std::io::Cursor::new(say_hello(major)), to_app, "0.9.0", None).err().unwrap();
    assert!(why.contains(&format!("Sketch 7.0.0 speaks version {major}.4")), "{why}");
    assert!(why.contains(&format!("Hadal 0.9.0 speaks version {}", wire::VERSION)), "{why}");
    // The app's program can say the same.
    let (_reader, to_hadal) = pipe().unwrap();
    assert_eq!(serve(from_hadal, to_hadal, |_| link(Sketch), "Sketch", "7.0.0"), Err(why));
}

#[test]
fn an_app_that_goes_away_ends_what_waits_for_it() {
    let (from_hadal, to_app) = pipe().unwrap();
    let (from_app, to_hadal) = pipe().unwrap();
    // It answers the hello and nothing else.
    let app = std::thread::spawn(move || {
        let (mut from_hadal, mut to_hadal) = (from_hadal, to_hadal);
        to_hadal.write_all(&say_hello(wire::VERSION.major)).unwrap();
        let manifest = wire::messages::Manifest { id: "sketch".into(), commands_version: 1, oldest: 1, paints: true, ..Default::default() };
        let up = wire::messages::Health { port: PORT.into(), state: wire::messages::EngineState::Up.into(), ..Default::default() };
        for say in [Say::Manifest(manifest), Say::Health(up)] {
            to_hadal.write_all(&frame(&wire::messages::ToHadal { id: 0, slots: vec![], say: Some(say) }.encode_to_vec())).unwrap();
        }
        for _ in 0..3 {
            let mut len = [0; 4];
            from_hadal.read_exact(&mut len).unwrap();
            from_hadal.read_exact(&mut vec![0; u32::from_le_bytes(len) as usize]).unwrap();
        }
    });
    let l = connect(from_app, to_app, "0.9.0", None).unwrap();
    let answer = sync(&*l, Revision(1), None);
    let why = l.restore(DOC, Revision(1)).unwrap_err();
    assert_eq!(why, "Sketch stopped working");
    assert!(answer.recv().is_err(), "it died");
    app.join().unwrap();
    assert_eq!(l.restore(DOC, Revision(1)).unwrap_err(), why);
    assert_eq!(l.check(DOC, "sketch.clear").unwrap_err(), why);
    assert_eq!(l.target(DOC).unwrap_err(), why);
    let health = l.health(PORT);
    assert_eq!((health.state, health.last_loss), (EngineState::Down, Some(why)));
    assert!(sync(&*l, Revision(1), None).recv().is_err());
    l.stop();
}

#[test]
fn an_app_ends_when_hadal_does() {
    let (l, app) = far(Between::Nothing);
    l.open(DOC, Path::new("a.dots")).unwrap();
    drop(l);
    app.join().unwrap().unwrap();
}

#[test]
fn a_thumbnail_that_is_too_large_is_left_out_and_nothing_else() {
    let (l, app) = far(Between::Nothing);
    let first = l.open(DOC, Path::new("a.dots")).unwrap();
    let export = |to: &str| {
        let (reply, answer) = channel();
        l.engine(
            PORT,
            EngineRequest::Export {
                docs: vec![doc_at(first.revision, None)],
                doc: DOC,
                path: to.into(),
                options: ExportOptions::default(),
                reply,
            },
        );
        answer.recv().unwrap()
    };
    export("large");
    // More often than there is shared memory for, if some got lost each time.
    for x in 1..200 {
        let done = sync(&*l, first.revision, live(x, &[point(x as u32, 1), point(2, 2)])).recv().unwrap();
        assert_eq!((done.synced, done.thumbnails[0].1.len()), (Ok(()), 2));
        assert_eq!(done.outlines.len(), usize::from(x == 1), "the same outline is said once");
    }
    l.stop();
    app.join().unwrap().unwrap();
}

/// Hadal says stop and goes away before that is done.
#[test]
fn an_app_finishes_its_work_before_it_ends() {
    let (from_hadal, mut to_app) = pipe().unwrap();
    let (mut from_app, to_hadal) = pipe().unwrap();
    let pool = HostPool::create("hadal", 8, TILE_BYTES as u64).unwrap();
    let free = (0..8).map(|_| pool.alloc_write().unwrap()).map(|s| wire::messages::Slot { slot: s.slot, generation: s.generation });
    let spec = pool.spec();
    let welcome = wire::messages::Welcome {
        major: wire::VERSION.major,
        pool: Some(wire::messages::Pool { name: spec.id, slot_bytes: spec.slot_bytes, slots: spec.slots }),
        free: Some(wire::messages::Slots { free: free.collect() }),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slow");
    let doc = wire::messages::DocAt { doc: 1, revision: 1, source: "a.dots".into(), ..Default::default() };
    let export =
        wire::messages::Export { port: PORT.into(), docs: vec![doc], doc: 1, path: path.to_str().unwrap().into(), ..Default::default() };
    let open = wire::messages::Open { doc: 1, source: "a.dots".into() };
    let asks = [Ask::Welcome(welcome), Ask::Open(open), Ask::Export(export), Ask::Stop(wire::messages::Stop {})];
    for (id, ask) in asks.into_iter().enumerate() {
        to_app.write_all(&frame(&wire::messages::ToApp { id: id as u64, ask: Some(ask) }.encode_to_vec())).unwrap();
    }
    std::thread::spawn(move || {
        // The stop is under way by then, and the export is not done.
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(to_app);
    });
    let all = std::thread::spawn(move || from_app.read_to_end(&mut vec![]).unwrap());
    serve(from_hadal, to_hadal, |_| link(Sketch), "Sketch", "1.2.3").unwrap();
    assert!(path.is_file(), "the export was cut off");
    all.join().unwrap();
}

/// A file, how it was written, and its tiles.
type Written = (PathBuf, EncodeSpec, Vec<Vec<u8>>);

/// Hadal's image files, for the tests: `WIDTHxHEIGHT-DEPTH` is a picture of that size.
#[derive(Default)]
struct Pictures {
    written: Mutex<Vec<Written>>,
}

const GAMMA: Colour = Colour { icc: None, srgb_intent: None, gama: Some(80_000), chrm: Some([1, 2, 3, 4, 5, 6, 7, 8]), cicp: None };

impl Pictures {
    fn info(path: &Path) -> Result<ImageInfo, String> {
        let name = path.to_str().unwrap();
        let (size, depth) = name.split_once('-').ok_or_else(|| format!("{name} is no picture"))?;
        let (width, height) = size.split_once('x').unwrap();
        let depth = match depth {
            "8" => Depth::U8,
            "16" => Depth::U16,
            _ => Depth::F32,
        };
        let (width, height) = (width.parse().unwrap(), height.parse().unwrap());
        Ok(ImageInfo { format: Format::Tiff, width, height, depth, channels: Channels::Rgb, colour: GAMMA, orientation: 6 })
    }
}

/// The pixels of a tile: no two parts of a picture are the same.
fn tile_of(tx: u32, ty: u32, depth: Depth) -> Vec<u8> {
    (0..depth.tile_bytes() as u32).map(|i| (i / 251 + i + 7 * tx + 13 * ty) as u8).collect()
}

impl Images for Pictures {
    fn file_types(&self) -> &'static [&'static str] {
        IMAGE_FILE_TYPES
    }
    fn read(&self, path: &Path) -> Result<ImageData, String> {
        let info = Pictures::info(path)?;
        let all = tiles(info.width, info.height).map(|(x, y)| tile_of(x, y, info.depth).into()).collect();
        Ok(ImageData::new(info, all))
    }
    fn size(&self, path: &Path) -> Result<(u32, u32), String> {
        Pictures::info(path).map(|i| (i.width, i.height))
    }
    fn write(&self, path: &Path, spec: EncodeSpec, fill: &mut FillTile<'_>) -> Result<u64, String> {
        if spec.format == EncodeFormat::Png && spec.depth == Depth::F32 {
            return Err("a PNG holds no floats".into());
        }
        let mut all = vec![];
        for (tx, ty) in tiles(spec.width, spec.height) {
            let mut tile = vec![0; spec.depth.tile_bytes()];
            fill(tx, ty, &mut tile)?;
            all.push(tile);
        }
        self.written.lock().unwrap().push((path.into(), spec, all));
        Ok(1234)
    }
    fn version(&self) -> Result<String, String> {
        Ok("pictures 7".into())
    }
}

type Connected = (Arc<dyn Link>, Arc<dyn Images>, JoinHandle<Result<(), String>>);

/// The sketch app far away, and the image files it gets.
fn far_with_images(between: Between, images: Option<Arc<dyn Images>>) -> Connected {
    let (from_hadal, to_app) = between.pipe("ToApp");
    let (from_app, to_hadal) = between.pipe("ToHadal");
    let (gives, given) = channel();
    let make = move |images| {
        gives.send(images).unwrap();
        link(Sketch)
    };
    let app = std::thread::spawn(move || serve(from_hadal, to_hadal, make, "Sketch", "1.2.3"));
    let l = connect(from_app, to_app, "0.9.0", images).unwrap();
    // The app is ready once it answers.
    l.open(DOC, Path::new("a.dots")).unwrap();
    (l, given.recv().unwrap(), app)
}

#[test]
fn an_app_reads_images_through_hadal() {
    for between in [Between::Nothing, Between::Newer] {
        let (l, images, app) = far_with_images(between, Some(Arc::new(Pictures::default())));
        // The last has more pixels than there is shared memory for.
        for name in ["1x1-8", "300x700-16", "1500x1300-32"] {
            let (far, near) = (images.read(Path::new(name)).unwrap(), Pictures::default().read(Path::new(name)).unwrap());
            assert_eq!((&far.info, &far.colour, &far.notice), (&near.info, &near.colour, &near.notice), "{name}");
            assert!(far.tiles == near.tiles, "{name}");
            assert_eq!(images.size(Path::new(name)).unwrap(), (near.info.width, near.info.height));
        }
        assert_eq!(images.read(Path::new("no")).unwrap_err(), "no is no picture");
        assert_eq!(images.size(Path::new("no")).unwrap_err(), "no is no picture");
        assert_eq!(images.version().unwrap(), "pictures 7");
        // Several at once, while the document's own pictures come and go.
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| assert_eq!(images.read(Path::new("900x900-16")).unwrap().tiles.len(), 16));
            }
            for x in 1..60 {
                sync(&*l, Revision(1), live(x, &[point(x as u32, 1)])).recv().unwrap();
            }
        });
        l.stop();
        app.join().unwrap().unwrap();
        assert!(images.read(Path::new("1x1-8")).unwrap_err().contains("no Hadal"));
    }
}

#[test]
fn an_app_writes_images_through_hadal() {
    let pictures = Arc::new(Pictures::default());
    let (l, images, app) = far_with_images(Between::Newer, Some(pictures.clone()));
    let spec = |format, depth, channels| EncodeSpec { format, width: 1500, height: 1300, depth, channels, colour: GAMMA };
    let icc = Colour { icc: Some(vec![5; 3000]), cicp: Some([9, 16, 0, 1]), srgb_intent: Some(2), ..Colour::default() };
    let specs = [
        spec(EncodeFormat::Png, Depth::U8, Channels::GrayAlpha),
        spec(EncodeFormat::Jpeg { quality: 71 }, Depth::U8, Channels::Gray),
        spec(EncodeFormat::Tiff, Depth::F32, Channels::Rgb),
        spec(EncodeFormat::WebpLossless, Depth::U8, Channels::Rgba),
        EncodeSpec { colour: icc, ..spec(EncodeFormat::WebpLossy { quality: 0 }, Depth::U16, Channels::Rgba) },
    ];
    for want in specs {
        let path = Path::new("out");
        let bytes = images.write(path, want.clone(), &mut |tx, ty, tile| {
            assert!(tile.iter().all(|b| *b == 0), "cleared before each");
            tile.copy_from_slice(&tile_of(tx, ty, want.depth));
            Ok(())
        });
        assert_eq!(bytes, Ok(1234));
        let (to, spec, all) = pictures.written.lock().unwrap().pop().unwrap();
        assert_eq!((&*to, &spec), (path, &want));
        assert!(all.iter().zip(tiles(1500, 1300)).all(|(t, (x, y))| *t == tile_of(x, y, want.depth)) && all.len() == 36);
    }
    let refused = images.write(Path::new("out"), spec(EncodeFormat::Png, Depth::F32, Channels::Rgba), &mut |_, _, _| Ok(()));
    assert_eq!(refused.unwrap_err(), "a PNG holds no floats");
    let mut n = 0;
    let stopped = images.write(Path::new("out"), spec(EncodeFormat::Tiff, Depth::U8, Channels::Rgba), &mut |_, _, _| {
        n += 1;
        if n == 20 { Err("the engine is gone".into()) } else { Ok(()) }
    });
    assert_eq!((stopped.unwrap_err().as_str(), n), ("the engine is gone", 20));
    assert!(pictures.written.lock().unwrap().is_empty());
    l.stop();
    app.join().unwrap().unwrap();
}

#[test]
fn image_files_that_cannot_be_had_are_an_error_and_never_a_wait() {
    let read = |images: &Arc<dyn Images>| images.read(Path::new("900x900-8")).unwrap_err();
    // Hadal is older than the messages about them.
    let (l, images, app) = far_with_images(Between::Older, Some(Arc::new(Pictures::default())));
    assert_eq!(read(&images), "Hadal  is too old to read and write images for this app. Update Hadal");
    l.stop();
    app.join().unwrap().unwrap();
    // It has none.
    let (l, images, app) = far_with_images(Between::Nothing, None);
    assert_eq!(read(&images), "this Hadal reads and writes no images");
    l.stop();
    app.join().unwrap().unwrap();
    // Either side goes away in the middle: here while a tile is being made.
    let pictures = Arc::new(Pictures::default());
    let (l, images, app) = far_with_images(Between::Nothing, Some(pictures.clone()));
    let spec = EncodeSpec {
        format: EncodeFormat::Tiff,
        width: 5000,
        height: 300,
        depth: Depth::U8,
        channels: Channels::Rgba,
        colour: Colour::default(),
    };
    let mut l = Some(l);
    let gone = images.write(Path::new("out"), spec, &mut |_, _, _| {
        drop(l.take());
        std::thread::sleep(std::time::Duration::from_millis(100));
        Ok(())
    });
    assert!(gone.unwrap_err().contains("Hadal"));
    app.join().unwrap().unwrap();
    assert!(pictures.written.lock().unwrap().is_empty());
}
