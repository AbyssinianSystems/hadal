// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Between the messages and the types the two sides work with. What the other side may have left out,
//! because it is older or newer, is decided here.

use super::messages as m;
use crate::doc::{self, DocId, Revision};
use crate::export::{ExportOptions, ExportType};
use crate::link;
use crate::panel as p;
use crate::{EngineHealth, EngineState};
use abyss_hadal_port_image::{self as img, EncodeFormat, EncodeSpec, ImageInfo};
use brush_model::commands::Target;
use brush_model::{self as brush, Setting, text};
use command_registry::{CommandSpec, Invocation, Kind, ParamKind, ParamSpec, Shortcut, Value};
use port_harness::device::{Device, DeviceKind, DeviceStatus};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

/// Commands carry paths as text too, so one that is not Unicode never gets this far.
pub(super) fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn missing(what: &str) -> String {
    format!("a message came without {what}")
}

pub(super) fn need<T>(part: Option<T>, what: &str) -> Result<T, String> {
    part.ok_or_else(|| missing(what))
}

// Commands.

impl From<Value> for m::Value {
    fn from(v: Value) -> m::Value {
        let is = match v {
            Value::Bool(v) => m::Is::Bool(v),
            Value::Int(v) => m::Is::Int(v),
            Value::Float(v) => m::Is::Float(v),
            Value::Text(v) => m::Is::Text(v),
        };
        m::Value { is: Some(is) }
    }
}

/// `None`: a type of value this side does not know.
pub(super) fn value(v: m::Value) -> Option<Value> {
    Some(match v.is? {
        m::Is::Bool(v) => Value::Bool(v),
        m::Is::Int(v) => Value::Int(v),
        m::Is::Float(v) => Value::Float(v),
        m::Is::Text(v) => Value::Text(v),
    })
}

/// Without the values of an unknown type. A command that needs one says so when it is checked.
fn args(all: BTreeMap<String, m::Value>) -> BTreeMap<String, Value> {
    all.into_iter().filter_map(|(name, v)| Some((name, value(v)?))).collect()
}

impl From<Invocation> for m::Invocation {
    fn from(i: Invocation) -> m::Invocation {
        m::Invocation { command: i.id, args: i.args.into_iter().map(|(name, v)| (name, v.into())).collect() }
    }
}

impl From<m::Invocation> for Invocation {
    fn from(i: m::Invocation) -> Invocation {
        Invocation { id: i.command, args: args(i.args) }
    }
}

pub(super) fn invocation(i: Option<m::Invocation>) -> Result<Invocation, String> {
    need(i, "a command").map(Invocation::from)
}

// The manifest.

impl From<link::Manifest> for m::Manifest {
    fn from(a: link::Manifest) -> m::Manifest {
        let link::Manifest {
            id,
            title,
            commands_version,
            oldest,
            commands,
            upgrades,
            file_types,
            document_type,
            exports,
            paints,
            crop,
            place,
            selects,
            engines,
        } = a;
        let engine = |e: link::EngineInfo| m::Engine { port: e.port.into(), has_devices: e.has_devices };
        m::Manifest {
            id: id.into(),
            title: title.map(Into::into),
            commands_version,
            oldest,
            commands: commands.into_iter().map(command).collect(),
            upgrades: upgrades.into_iter().map(|(from, command)| m::UpgradeStep { from, command: command.into() }).collect(),
            file_types: file_types.iter().map(|t| t.to_string()).collect(),
            document_type: document_type.map(Into::into),
            export_type: exports.first().and_then(|e| e.extensions.first()).map(|ext| ext.to_string()),
            paints,
            crop: crop.map(Into::into),
            engines: engines.into_iter().map(engine).collect(),
            exports: exports.iter().map(export_type).collect(),
            place: place.map(Into::into),
            selects: selects.map(|s| m::Selects {
                rectangle: s.rectangle.into(),
                ellipse: s.ellipse.into(),
                lasso: s.lasso.into(),
                none: s.none.into(),
            }),
        }
    }
}

fn export_type(e: &ExportType) -> m::ExportType {
    let ExportType { name, extensions, quality, background } = *e;
    let extensions = extensions.iter().map(|e| e.to_string()).collect();
    m::ExportType { name: name.into(), extensions, quality: quality.map(Into::into), background }
}

/// A quality that is too high stays so, for the engine to refuse.
pub(super) fn export_options(quality: Option<u32>, background: Option<m::Rgba>) -> ExportOptions {
    ExportOptions { quality: quality.map(|q| q.min(255) as u8), background: background.map(|c| [c.r, c.g, c.b]) }
}

fn command(c: link::ManifestCommand) -> m::Command {
    let CommandSpec { id, title, kind, menu, shortcut, also, params, help, needs_document } = c.spec;
    let kind = match kind {
        Kind::Edit => m::CommandKind::Edit,
        Kind::View => m::CommandKind::View,
        Kind::App => m::CommandKind::App,
    };
    m::Command {
        id: id.into(),
        title: title.into(),
        kind: kind.into(),
        menu: menu.map(Into::into),
        shortcut: shortcut.map(|s| s.to_string()),
        also: also.iter().map(ToString::to_string).collect(),
        params: params.into_iter().map(param).collect(),
        help: help.into(),
        needs_document,
        creates: c.creates.map(Into::into),
    }
}

fn param(p: ParamSpec) -> m::Param {
    let r#type = match p.kind {
        ParamKind::Bool => m::ParamType::Bool(m::AnyBool {}),
        ParamKind::Int { min, max } => m::ParamType::Int(m::IntRange { min, max }),
        ParamKind::Float { min, max } => m::ParamType::Float(m::FloatRange { min, max }),
        ParamKind::Text => m::ParamType::Text(m::AnyText {}),
        ParamKind::Color => m::ParamType::Color(m::AnyColor {}),
        ParamKind::Path => m::ParamType::Path(m::AnyPath {}),
    };
    m::Param {
        name: p.name.into(),
        help: p.help.into(),
        default: p.default.map(Into::into),
        choices: p.choices.map(Into::into),
        kept: p.kept.map(Into::into),
        r#type: Some(r#type),
    }
}

/// The registry holds text for as long as the process runs. Each text is only kept once, however often apps
/// are started again.
fn keep(text: String) -> &'static str {
    use std::collections::BTreeSet;
    use std::sync::{Mutex, PoisonError};
    static KEPT: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(same) = kept.get(text.as_str()) {
        return same;
    }
    let new: &'static str = Box::leak(text.into_boxed_str());
    kept.insert(new);
    new
}

/// Refuses what would be a bug in an app that is linked in ([`crate::link()`] panics on it).
pub(crate) fn manifest(a: m::Manifest) -> Result<link::Manifest, String> {
    let id = keep(a.id);
    let wrong = |what: String| Err(format!("app `{id}` {what}"));
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return wrong("has an id that is not lowercase ASCII letters, digits and `_`".into());
    }
    if !(1..=a.commands_version).contains(&a.oldest) {
        return wrong(format!("has commands of version {} and reads files from version {}", a.commands_version, a.oldest));
    }
    let mut steps = BTreeSet::new();
    for u in &a.upgrades {
        if !(a.oldest..a.commands_version).contains(&u.from) || !steps.insert((u.from, &u.command)) {
            return wrong(format!("upgrades `{}` from version {} twice, or from one it does not read", u.command, u.from));
        }
    }
    if a.document_type.as_ref().is_some_and(|t| a.file_types.contains(t)) {
        return wrong("saves its documents as a file type that it opens as something else".into());
    }
    let mut ports = BTreeSet::new();
    if let Some(e) = a.engines.iter().find(|e| !ports.insert(&e.port)) {
        return wrong(format!("has two engines for port `{}`", e.port));
    }
    let mut commands: Vec<link::ManifestCommand> = vec![];
    for c in a.commands {
        if c.id.strip_prefix(id).and_then(|rest| rest.strip_prefix('.')).is_none_or(str::is_empty) {
            return Err(format!("app `{id}` has a command `{}`: its commands must be `{id}.<verb>`", c.id));
        }
        if commands.iter().any(|have| have.spec.id == c.id) {
            return Err(format!("app `{id}` has two commands `{}`", c.id));
        }
        if c.params.iter().any(|p| p.name == "version") {
            return wrong(format!("has a parameter `version` in `{}`: that name is reserved", c.id));
        }
        if let Some(ext) = c.creates.as_ref().filter(|ext| !a.file_types.contains(ext)) {
            return wrong(format!("makes .{ext} files with `{}` and does not open them", c.id));
        }
        let name = c.id.clone();
        match manifest_command(c) {
            Some(c) if !crate::runner::can_keep(&c.spec) => {
                return wrong(format!(
                    "has the document keep a file in `{name}` that is no path of an edit, or without a text for its name"
                ));
            }
            Some(c) => {
                let used: Vec<_> = commands.iter().flat_map(|have| shortcuts(&have.spec)).collect();
                if let Some(s) = shortcuts(&c.spec).find(|s| used.contains(s)) {
                    return wrong(format!("has two commands with the shortcut {s}"));
                }
                commands.push(c);
            }
            None => tracing::warn!("`{name}` is left out: this version of Hadal does not know its kind or a type of its parameters"),
        }
    }
    let crop = a.crop.map(keep).filter(|crop| {
        let fits = commands.iter().any(|c| c.spec.id == *crop && crate::runner::can_crop(&c.spec));
        if !fits {
            tracing::warn!("app `{id}` cannot crop: it names `{crop}`, which is no command of its own with x, y, width and height");
        }
        fits
    });
    let place = a.place.map(keep).filter(|place| {
        let fits = commands.iter().any(|c| c.spec.id == *place && crate::runner::can_place(&c.spec));
        if !fits {
            tracing::warn!("app `{id}` cannot place files: it names `{place}`, which is no edit of its own that needs only a path");
        }
        fits
    });
    let selects = a.selects.map(|s| crate::Selects {
        rectangle: keep(s.rectangle),
        ellipse: keep(s.ellipse),
        lasso: keep(s.lasso),
        none: keep(s.none),
    });
    let selects = selects.filter(|s| {
        let spec = |id: &str| commands.iter().map(|c| &c.spec).find(|c| c.id == id).cloned();
        let cannot = crate::runner::cannot_select(s, spec);
        if let Some(c) = cannot {
            tracing::warn!("app `{id}` cannot select: `{c}` is no edit of its own with the parameters that a selection tool gives");
        }
        cannot.is_none()
    });
    let mut exports = vec![];
    let mut extensions = BTreeSet::new();
    for e in &a.exports {
        if e.name.is_empty() || e.extensions.is_empty() {
            return wrong("exports a kind of file without a name or an extension".into());
        }
        if let Some(ext) = e.extensions.iter().find(|ext| !extensions.insert(*ext)) {
            return wrong(format!("exports .{ext} files as two kinds"));
        }
        let quality = match e.quality {
            Some(q @ 0..=100) => Some(q as u8),
            Some(q) => return wrong(format!("exports {} files with a quality of {q}: it goes to 100", e.name)),
            None => None,
        };
        let extensions = e.extensions.iter().cloned().map(keep).collect::<Vec<_>>().leak();
        exports.push(ExportType { name: keep(e.name.clone()), extensions, quality, background: e.background });
    }
    // An app of version 1.0.
    if let Some(ext) = a.export_type.filter(|_| exports.is_empty()) {
        exports.push(ExportType::new(keep(ext.to_uppercase()), vec![keep(ext)].leak()));
    }
    let file_types: Vec<_> = a.file_types.into_iter().map(keep).collect();
    Ok(link::Manifest {
        id,
        title: a.title.map(keep),
        commands_version: a.commands_version,
        oldest: a.oldest,
        commands,
        upgrades: a.upgrades.into_iter().map(|u| (u.from, keep(u.command))).collect(),
        // A few words for each start of the app.
        file_types: file_types.leak(),
        document_type: a.document_type.map(keep),
        exports: exports.leak(),
        paints: a.paints,
        crop,
        place,
        selects,
        engines: a.engines.into_iter().map(|e| link::EngineInfo { port: keep(e.port), has_devices: e.has_devices }).collect(),
    })
}

fn shortcuts(c: &CommandSpec) -> impl Iterator<Item = Shortcut> {
    c.shortcut.iter().chain(&c.also).map(Shortcut::canonical)
}

fn manifest_command(c: m::Command) -> Option<link::ManifestCommand> {
    let kind = match m::CommandKind::try_from(c.kind).ok()? {
        m::CommandKind::Edit => Kind::Edit,
        m::CommandKind::View => Kind::View,
        m::CommandKind::App => Kind::App,
        m::CommandKind::Unspecified => return None,
    };
    let spec = CommandSpec {
        id: keep(c.id),
        title: keep(c.title),
        kind,
        menu: c.menu.map(keep),
        // One this side cannot read is only a shortcut less.
        shortcut: c.shortcut.and_then(|s| s.parse().ok()),
        also: c.also.iter().filter_map(|s| s.parse().ok()).collect(),
        params: c.params.into_iter().map(manifest_param).collect::<Option<_>>()?,
        help: keep(c.help),
        needs_document: c.needs_document,
    };
    Some(link::ManifestCommand { spec, creates: c.creates.map(keep) })
}

fn manifest_param(p: m::Param) -> Option<ParamSpec> {
    let kind = match p.r#type? {
        m::ParamType::Bool(_) => ParamKind::Bool,
        m::ParamType::Int(r) => ParamKind::Int { min: r.min, max: r.max },
        m::ParamType::Float(r) => ParamKind::Float { min: r.min, max: r.max },
        m::ParamType::Text(_) => ParamKind::Text,
        m::ParamType::Color(_) => ParamKind::Color,
        m::ParamType::Path(_) => ParamKind::Path,
    };
    let default = p.default.map(|v| value(v).ok_or(())).transpose().ok()?;
    Some(ParamSpec { name: keep(p.name), kind, default, help: keep(p.help), choices: p.choices.map(keep), kept: p.kept.map(keep) })
}

// Documents.

impl From<Target> for m::Target {
    fn from(t: Target) -> m::Target {
        m::Target { layer: t.layer, mask: t.mask }
    }
}

impl From<m::Target> for Target {
    fn from(t: m::Target) -> Target {
        Target { layer: t.layer, mask: t.mask }
    }
}

impl From<doc::Choice> for m::Choice {
    fn from(c: doc::Choice) -> m::Choice {
        m::Choice { value: Some(c.value.into()), label: c.label }
    }
}

fn choice_list(list: Vec<m::Choice>) -> Vec<doc::Choice> {
    list.into_iter().filter_map(|c| Some(doc::Choice { value: value(c.value?)?, label: c.label })).collect()
}

impl From<doc::Choices> for m::Choices {
    fn from(c: doc::Choices) -> m::Choices {
        m::Choices { list: c.list.into_iter().map(Into::into).collect(), picked: c.picked.map(Into::into) }
    }
}

impl From<m::Choices> for doc::Choices {
    fn from(c: m::Choices) -> doc::Choices {
        doc::Choices { list: choice_list(c.list), picked: c.picked.and_then(value) }
    }
}

impl From<(DocId, &doc::Outline)> for m::Outline {
    fn from((doc, outline): (DocId, &doc::Outline)) -> m::Outline {
        let steps = |l: &Vec<[i32; 2]>| {
            let mut at = [0; 2];
            l.iter()
                .flat_map(|p| std::mem::replace(&mut at, *p).iter().zip(p).map(|(a, b)| b.wrapping_sub(*a)).collect::<Vec<_>>())
                .collect()
        };
        m::Outline { doc: doc.0, loops: outline.loops().iter().map(|l| m::Loop { steps: steps(l) }).collect() }
    }
}

pub(super) fn outline(o: &m::Outline) -> doc::Outline {
    let corners = |l: &m::Loop| {
        let mut at = [0i32; 2];
        let step = |s: &[i32; 2]| {
            at = [at[0].wrapping_add(s[0]), at[1].wrapping_add(s[1])];
            at
        };
        l.steps.as_chunks().0.iter().map(step).collect()
    };
    doc::Outline::new(o.loops.iter().map(corners).collect())
}

pub(super) fn doc_state(s: m::State) -> doc::DocState {
    let shown = p::Shown { summary: s.summary, panels: s.panels.into_iter().map(Into::into).collect() };
    doc::DocState { revision: Revision(s.revision), shown: Arc::new(shown) }
}

// Panels.

impl From<&p::Panel> for m::Panel {
    fn from(panel: &p::Panel) -> m::Panel {
        m::Panel { id: panel.id.clone(), controls: panel.controls.iter().map(Into::into).collect() }
    }
}

impl From<m::Panel> for p::Panel {
    fn from(panel: m::Panel) -> p::Panel {
        p::Panel { id: panel.id, controls: panel.controls.into_iter().map(Into::into).collect() }
    }
}

impl From<&p::Control> for m::Control {
    fn from(c: &p::Control) -> m::Control {
        let shows = match &c.shows {
            p::Shows::Text { text, role } => {
                let role = match role {
                    p::Role::Heading => m::Role::Heading,
                    p::Role::Status => m::Role::Status,
                    p::Role::Values => m::Role::Values,
                    p::Role::Note => m::Role::Note,
                };
                Some(m::Shows::Text(m::Text { text: text.clone(), role: role.into() }))
            }
            p::Shows::Buttons { buttons } => Some(m::Shows::Buttons(m::Buttons { buttons: buttons.iter().map(Into::into).collect() })),
            p::Shows::Row { controls } => Some(m::Shows::Row(m::ControlRow { controls: controls.iter().map(Into::into).collect() })),
            p::Shows::Pick { options, picked, empty, fill } => Some(m::Shows::Pick(m::Pick {
                options: options.iter().cloned().map(Into::into).collect(),
                picked: picked.clone().map(Into::into),
                empty: empty.clone(),
                fill: Some(fill.into()),
            })),
            p::Shows::Slider { value, on, fill } => Some(m::Shows::Slider(m::Slider { value: *value, on: *on, fill: Some(fill.into()) })),
            p::Shows::Colour { value, start, fill, clear } => Some(m::Shows::Colour(m::Colour {
                value: value.clone(),
                start: start.clone(),
                fill: Some(fill.into()),
                clear: clear.as_ref().map(Into::into),
            })),
            p::Shows::List(l) => Some(m::Shows::List(m::List {
                rows: l.rows.iter().map(Into::into).collect(),
                empty: l.empty.clone(),
                bottom: l.bottom.as_ref().map(more_args),
            })),
            p::Shows::Unknown => None,
        };
        m::Control { name: c.name.clone(), shows }
    }
}

impl From<m::Control> for p::Control {
    fn from(c: m::Control) -> p::Control {
        // Of a control without its command nothing can be used, so it is as good as unknown.
        p::Control { name: c.name, shows: c.shows.and_then(shows).unwrap_or(p::Shows::Unknown) }
    }
}

fn shows(s: m::Shows) -> Option<p::Shows> {
    Some(match s {
        m::Shows::Text(t) => {
            let role = match t.role() {
                m::Role::Heading => p::Role::Heading,
                m::Role::Status => p::Role::Status,
                m::Role::Values => p::Role::Values,
                m::Role::Note => p::Role::Note,
            };
            p::Shows::Text { text: t.text, role }
        }
        m::Shows::Buttons(b) => p::Shows::Buttons { buttons: b.buttons.into_iter().filter_map(button).collect() },
        m::Shows::Row(r) => p::Shows::Row { controls: r.controls.into_iter().map(Into::into).collect() },
        m::Shows::Pick(c) => {
            p::Shows::Pick { options: choice_list(c.options), picked: c.picked.and_then(value), empty: c.empty, fill: fill(c.fill)? }
        }
        m::Shows::Slider(s) => p::Shows::Slider { value: s.value, on: s.on, fill: fill(s.fill)? },
        m::Shows::Colour(c) => p::Shows::Colour { value: c.value, start: c.start, fill: fill(c.fill)?, clear: c.clear.and_then(button) },
        m::Shows::List(l) => p::Shows::List(p::List {
            rows: l.rows.into_iter().map(Into::into).collect(),
            empty: l.empty,
            bottom: l.bottom.map(|more| args(more.args)),
        }),
    })
}

impl From<&p::Button> for m::Button {
    fn from(b: &p::Button) -> m::Button {
        m::Button { label: b.label.clone(), run: Some(b.run.clone().into()), on: b.on }
    }
}

fn button(b: m::Button) -> Option<p::Button> {
    Some(p::Button { label: b.label, run: b.run?.into(), on: b.on })
}

impl From<&p::Fill> for m::Fill {
    fn from(f: &p::Fill) -> m::Fill {
        m::Fill { run: Some(f.run.clone().into()), arg: f.arg.clone() }
    }
}

fn fill(f: Option<m::Fill>) -> Option<p::Fill> {
    let f = f?;
    Some(p::Fill { run: f.run?.into(), arg: f.arg })
}

fn more_args(all: &p::MoreArgs) -> m::MoreArgs {
    m::MoreArgs { args: all.iter().map(|(name, v)| (name.clone(), v.clone().into())).collect() }
}

impl From<&p::Row> for m::Row {
    fn from(r: &p::Row) -> m::Row {
        let run = |i: &Option<Invocation>| i.clone().map(Into::into);
        m::Row {
            id: r.id,
            depth: r.depth,
            name: r.name.clone(),
            selected: r.selected,
            select: run(&r.select),
            also: run(&r.also),
            through: run(&r.through),
            visible: r.visible.as_ref().map(|s| m::Switch { on: s.on, run: Some(s.run.clone().into()) }),
            pictures: r.pictures.iter().map(Into::into).collect(),
            notes: r.notes.clone(),
            rename: r.rename.as_ref().map(Into::into),
            moves: run(&r.moves),
            above: Some(more_args(&r.above)),
            bottom: r.bottom.as_ref().map(more_args),
        }
    }
}

impl From<m::Row> for p::Row {
    fn from(r: m::Row) -> p::Row {
        p::Row {
            id: r.id,
            depth: r.depth,
            name: r.name,
            selected: r.selected,
            select: r.select.map(Into::into),
            also: r.also.map(Into::into),
            through: r.through.map(Into::into),
            visible: r.visible.and_then(|s| Some(p::Switch { on: s.on, run: s.run?.into() })),
            pictures: r.pictures.into_iter().map(Into::into).collect(),
            notes: r.notes,
            rename: fill(r.rename),
            moves: r.moves.map(Into::into),
            above: r.above.map(|more| args(more.args)).unwrap_or_default(),
            bottom: r.bottom.map(|more| args(more.args)),
        }
    }
}

impl From<&p::Picture> for m::Picture {
    fn from(a: &p::Picture) -> m::Picture {
        let blank = match a.blank {
            p::Blank::Group => Some(m::Blank::Group(m::GroupMark {})),
            p::Blank::Colour { rgba: [r, g, b, a] } => Some(m::Blank::Colour(m::Rgba { r, g, b, a })),
            p::Blank::Nothing => None,
        };
        m::Picture { of: a.of.map(Into::into), off: a.off, pick: a.pick.clone().map(Into::into), picked: a.picked, blank }
    }
}

impl From<m::Picture> for p::Picture {
    fn from(a: m::Picture) -> p::Picture {
        let blank = match a.blank {
            Some(m::Blank::Group(_)) => p::Blank::Group,
            Some(m::Blank::Colour(m::Rgba { r, g, b, a })) => p::Blank::Colour { rgba: [r, g, b, a] },
            None => p::Blank::Nothing,
        };
        p::Picture { of: a.of.map(Into::into), blank, off: a.off, pick: a.pick.map(Into::into), picked: a.picked }
    }
}

// Strokes.

impl From<&brush::Setup> for m::Setup {
    fn from(s: &brush::Setup) -> m::Setup {
        let brush::Symmetry { center: [x, y], angle, sectors, mirrored } = s.symmetry;
        m::Setup { brush: Some((&s.brush).into()), symmetry: Some(m::Symmetry { x, y, angle, sectors, mirrored }), seed: s.seed }
    }
}

pub(super) fn setup(s: m::Setup) -> Result<brush::Setup, String> {
    let symmetry = s.symmetry.map_or_else(brush::Symmetry::default, |s| brush::Symmetry {
        center: [s.x, s.y],
        angle: s.angle,
        sectors: s.sectors,
        mirrored: s.mirrored,
    });
    Ok(brush::Setup { brush: need(s.brush, "a brush")?.try_into()?, symmetry, seed: s.seed })
}

impl From<&brush::Brush> for m::Brush {
    fn from(b: &brush::Brush) -> m::Brush {
        let drive = |d: &brush::Drive| m::Drive {
            setting: d.setting.info().name.into(),
            input: d.input.name().into(),
            span: d.span,
            curve: d.curve.0.iter().map(|[x, y]| m::CurvePoint { x: *x, y: *y }).collect(),
        };
        let second = |s: &brush::SecondTip| m::SecondTip {
            image: s.image.clone(),
            size: s.size,
            angle: s.angle,
            scatter: s.scatter,
            join: s.join.name().into(),
        };
        m::Brush {
            values: brush::SETTINGS.iter().map(|s| (s.name.to_string(), b.get(s.setting))).collect(),
            drives: b.drives.iter().map(drive).collect(),
            mode: b.mode.name().into(),
            color: b.color.into(),
            second_color: b.second_color.into(),
            pigment: b.pigment,
            tip: b.tip.clone(),
            second_tip: b.second_tip.as_ref().map(second),
            grain: b.grain.as_ref().map(|g| m::Grain {
                image: g.image.clone(),
                scale: g.scale,
                join: g.join.name().into(),
                moves: g.moves,
            }),
            smoothing: b.smoothing,
            string: b.string,
            taper_in: b.taper_in,
            taper_out: b.taper_out,
            taper_size: b.taper_size,
            taper_opacity: b.taper_opacity,
        }
    }
}

impl TryFrom<m::Brush> for brush::Brush {
    type Error = String;

    fn try_from(b: m::Brush) -> Result<brush::Brush, String> {
        let color = |c: Vec<f32>| <[f32; 3]>::try_from(c).map_err(|c| format!("a colour has {} parts, not 3", c.len()));
        let drive = |d: m::Drive| {
            let curve = brush::Curve(d.curve.iter().map(|p| [p.x, p.y]).collect());
            Some(brush::Drive { setting: Setting::from_name(&d.setting)?, input: brush::Input::from_name(&d.input)?, span: d.span, curve })
        };
        let second = |s: m::SecondTip| {
            Ok::<_, String>(brush::SecondTip {
                image: s.image,
                size: s.size,
                angle: s.angle,
                scatter: s.scatter,
                join: text::join(&s.join)?,
            })
        };
        let grain =
            |g: m::Grain| Ok::<_, String>(brush::Grain { image: g.image, scale: g.scale, join: text::join(&g.join)?, moves: g.moves });
        let mut out = brush::Brush {
            drives: b.drives.into_iter().filter_map(drive).collect(),
            mode: text::mode(&b.mode)?,
            color: color(b.color)?,
            second_color: color(b.second_color)?,
            pigment: b.pigment,
            tip: b.tip,
            second_tip: b.second_tip.map(second).transpose()?,
            grain: b.grain.map(grain).transpose()?,
            smoothing: b.smoothing,
            string: b.string,
            taper_in: b.taper_in,
            taper_out: b.taper_out,
            taper_size: b.taper_size,
            taper_opacity: b.taper_opacity,
            ..brush::Brush::default()
        };
        for (name, v) in b.values {
            if let Some(setting) = Setting::from_name(&name) {
                out.set(setting, v);
            }
        }
        Ok(out)
    }
}

pub(super) fn points(all: &[brush::Point]) -> Vec<m::Point> {
    let point = |p: &brush::Point| {
        let brush::Point { x, y, pressure, tilt, tilt_direction, rotation, time } = *p;
        m::Point { x, y, pressure, tilt, tilt_direction, rotation, time }
    };
    all.iter().map(point).collect()
}

impl From<m::Point> for brush::Point {
    fn from(p: m::Point) -> brush::Point {
        let m::Point { x, y, pressure, tilt, tilt_direction, rotation, time } = p;
        brush::Point { x, y, pressure, tilt, tilt_direction, rotation, time }
    }
}

// Engines.

impl From<Device> for m::Device {
    fn from(d: Device) -> m::Device {
        let kind = match d.kind {
            DeviceKind::Cpu => m::DeviceKind::Cpu,
            DeviceKind::DiscreteGpu => m::DeviceKind::DiscreteGpu,
            DeviceKind::IntegratedGpu => m::DeviceKind::IntegratedGpu,
            DeviceKind::OtherGpu => m::DeviceKind::OtherGpu,
        };
        m::Device { id: d.id, name: d.name, kind: kind.into(), driver: d.driver, threads: d.threads }
    }
}

impl From<m::Device> for Device {
    fn from(d: m::Device) -> Device {
        let kind = match d.kind() {
            m::DeviceKind::Cpu => DeviceKind::Cpu,
            m::DeviceKind::DiscreteGpu => DeviceKind::DiscreteGpu,
            m::DeviceKind::IntegratedGpu => DeviceKind::IntegratedGpu,
            m::DeviceKind::OtherGpu => DeviceKind::OtherGpu,
        };
        Device { id: d.id, name: d.name, kind, driver: d.driver, threads: d.threads }
    }
}

pub(super) fn health(port: &str, h: EngineHealth) -> m::Health {
    let state = match h.state {
        EngineState::NotStarted => m::EngineState::NotStarted,
        EngineState::Up => m::EngineState::Up,
        EngineState::Down => m::EngineState::Down,
    };
    let (device, fell_back) = h.device.map_or((None, None), |d| (Some(d.device.into()), d.fell_back));
    m::Health {
        port: port.into(),
        state: state.into(),
        pid: h.pid,
        restarts: h.restarts,
        last_loss: h.last_loss,
        version: h.version,
        device,
        fell_back,
    }
}

impl From<m::Health> for EngineHealth {
    fn from(h: m::Health) -> EngineHealth {
        let state = match h.state() {
            m::EngineState::NotStarted => EngineState::NotStarted,
            m::EngineState::Up => EngineState::Up,
            m::EngineState::Down => EngineState::Down,
        };
        let device = h.device.map(|d| DeviceStatus { device: d.into(), fell_back: h.fell_back });
        EngineHealth { state, pid: h.pid, restarts: h.restarts, last_loss: h.last_loss, version: h.version, device }
    }
}

// Image files.

pub(super) fn image(ask: u64, i: ImageInfo) -> m::Image {
    let format = match i.format {
        img::Format::Png => m::ImageFormat::Png,
        img::Format::Jpeg => m::ImageFormat::Jpeg,
        img::Format::Tiff => m::ImageFormat::Tiff,
        img::Format::Webp => m::ImageFormat::Webp,
    };
    m::Image {
        ask,
        width: i.width,
        height: i.height,
        format: format.into(),
        depth: from_depth(i.depth),
        channels: from_channels(i.channels),
        colour: Some(i.colour.into()),
        orientation: i.orientation.into(),
    }
}

pub(super) fn image_info(i: m::Image) -> Result<ImageInfo, String> {
    let format = match i.format() {
        m::ImageFormat::Unspecified => return Err("the image is in a format that this app does not know".into()),
        m::ImageFormat::Png => img::Format::Png,
        m::ImageFormat::Jpeg => img::Format::Jpeg,
        m::ImageFormat::Tiff => img::Format::Tiff,
        m::ImageFormat::Webp => img::Format::Webp,
    };
    Ok(ImageInfo {
        format,
        width: i.width,
        height: i.height,
        depth: depth(i.depth())?,
        channels: channels(i.channels())?,
        colour: colour(i.colour)?,
        orientation: u8::try_from(i.orientation).unwrap_or(1),
    })
}

pub(super) fn write_image(ask: u64, to: &Path, s: &EncodeSpec) -> m::WriteImage {
    let (format, quality) = match s.format {
        EncodeFormat::Png => (m::ImageFormat::Png, None),
        EncodeFormat::Jpeg { quality } => (m::ImageFormat::Jpeg, Some(quality)),
        EncodeFormat::Tiff => (m::ImageFormat::Tiff, None),
        EncodeFormat::WebpLossless => (m::ImageFormat::Webp, None),
        EncodeFormat::WebpLossy { quality } => (m::ImageFormat::Webp, Some(quality)),
    };
    m::WriteImage {
        ask,
        path: path(to),
        width: s.width,
        height: s.height,
        format: format.into(),
        quality: quality.map(Into::into),
        depth: from_depth(s.depth),
        channels: from_channels(s.channels),
        colour: Some(s.colour.clone().into()),
    }
}

pub(super) fn encode_spec(w: m::WriteImage) -> Result<EncodeSpec, String> {
    let quality = w.quality.map(|q| q.min(100) as u8);
    let format = match (w.format(), quality) {
        (m::ImageFormat::Unspecified, _) => return Err("this Hadal does not write this format".into()),
        (m::ImageFormat::Png, _) => EncodeFormat::Png,
        (m::ImageFormat::Jpeg, quality) => EncodeFormat::Jpeg { quality: need(quality, "the quality of a JPEG")? },
        (m::ImageFormat::Tiff, _) => EncodeFormat::Tiff,
        (m::ImageFormat::Webp, None) => EncodeFormat::WebpLossless,
        (m::ImageFormat::Webp, Some(quality)) => EncodeFormat::WebpLossy { quality },
    };
    let (depth, channels) = (depth(w.depth())?, channels(w.channels())?);
    Ok(EncodeSpec { format, width: w.width, height: w.height, depth, channels, colour: colour(w.colour)? })
}

fn from_depth(d: img::Depth) -> i32 {
    match d {
        img::Depth::U8 => m::ImageDepth::Int8,
        img::Depth::U16 => m::ImageDepth::Int16,
        img::Depth::F32 => m::ImageDepth::Float32,
    }
    .into()
}

fn depth(d: m::ImageDepth) -> Result<img::Depth, String> {
    Ok(match d {
        m::ImageDepth::Unspecified => return Err("the image has a depth that this version does not know".into()),
        m::ImageDepth::Int8 => img::Depth::U8,
        m::ImageDepth::Int16 => img::Depth::U16,
        m::ImageDepth::Float32 => img::Depth::F32,
    })
}

fn from_channels(c: img::Channels) -> i32 {
    match c {
        img::Channels::Gray => m::ImageChannels::Grey,
        img::Channels::GrayAlpha => m::ImageChannels::GreyAlpha,
        img::Channels::Rgb => m::ImageChannels::Rgb,
        img::Channels::Rgba => m::ImageChannels::Rgba,
    }
    .into()
}

fn channels(c: m::ImageChannels) -> Result<img::Channels, String> {
    Ok(match c {
        m::ImageChannels::Unspecified => return Err("the image has channels that this version does not know".into()),
        m::ImageChannels::Grey => img::Channels::Gray,
        m::ImageChannels::GreyAlpha => img::Channels::GrayAlpha,
        m::ImageChannels::Rgb => img::Channels::Rgb,
        m::ImageChannels::Rgba => img::Channels::Rgba,
    })
}

impl From<img::Colour> for m::ColourData {
    fn from(c: img::Colour) -> m::ColourData {
        m::ColourData {
            icc: c.icc,
            srgb_intent: c.srgb_intent.map(Into::into),
            gama: c.gama,
            chrm: c.chrm.map(Vec::from).unwrap_or_default(),
            cicp: c.cicp.iter().flatten().map(|n| (*n).into()).collect(),
        }
    }
}

fn colour(c: Option<m::ColourData>) -> Result<img::Colour, String> {
    let c = c.unwrap_or_default();
    let bad = |what: &str| format!("the colour data of an image is broken: {what}");
    let small = |n: u32, what| u8::try_from(n).map_err(|_| bad(what));
    let chrm = match c.chrm.len() {
        0 => None,
        _ => Some(c.chrm.try_into().map_err(|_| bad("chrm"))?),
    };
    let cicp = match c.cicp[..] {
        [] => None,
        [a, b, c, d] => Some([small(a, "cicp")?, small(b, "cicp")?, small(c, "cicp")?, small(d, "cicp")?]),
        _ => return Err(bad("cicp")),
    };
    Ok(img::Colour { icc: c.icc, srgb_intent: c.srgb_intent.map(|n| small(n, "srgb_intent")).transpose()?, gama: c.gama, chrm, cicp })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::tests::everything;

    fn back(shown: &p::Shown) -> p::Shown {
        let panels: Vec<m::Panel> = shown.panels.iter().map(Into::into).collect();
        p::Shown { summary: shown.summary.clone(), panels: panels.into_iter().map(Into::into).collect() }
    }

    #[test]
    fn a_description_arrives_as_it_was_sent() {
        assert_eq!(back(&everything()), everything());
        let odd = p::Control::new("Curves", p::Shows::Unknown);
        assert_eq!(p::Control::from(m::Control::from(&odd)), odd);
    }

    #[test]
    fn a_brush_arrives_as_it_was_sent_and_loses_only_what_is_unknown() {
        let b = brush::Brush {
            mode: brush::Mode::Behind,
            color: [0.1, 2.0, -0.5],
            pigment: true,
            tip: Some("/a b.png".into()),
            second_tip: Some(brush::SecondTip { image: Some("c.png".into()), ..Default::default() }),
            grain: Some(brush::Grain { image: "g.png".into(), scale: 2.0, join: brush::Join::Subtract, moves: true }),
            taper_out: 12.0,
            ..brush::Brush::default()
        };
        let b = b.with(Setting::Size, 41.5).driven(Setting::Flow, brush::Input::Tilt, 1.0, brush::Curve::rising());
        let symmetry = brush::Symmetry { center: [3.0, 4.0], angle: 0.25, sectors: 5, mirrored: true };
        let all = brush::Setup { brush: b.clone(), symmetry, seed: u64::MAX };
        assert_eq!(setup((&all).into()).unwrap(), all);

        let mut sent = m::Brush::from(&b);
        sent.values.insert("sparkle".into(), 1.0);
        sent.values.remove("opacity");
        sent.drives.push(m::Drive { setting: "size".into(), input: "mood".into(), ..Default::default() });
        assert_eq!(brush::Brush::try_from(sent.clone()).unwrap(), b);
        sent.mode = "dissolve".into();
        assert!(brush::Brush::try_from(sent).unwrap_err().contains("dissolve"));
    }

    #[test]
    fn an_outline_arrives_as_it_was_sent() {
        let o = doc::Outline::new(vec![vec![[3, 4], [9, 4], [9, -4]], vec![[i32::MIN, 0], [i32::MAX, 0], [5, 5], [0, 1]], vec![[1, 1]]]);
        assert_eq!(o.loops().len(), 2, "a point is no loop");
        assert_eq!(outline(&(DocId(1), &o).into()), o);
        let odd = m::Outline { doc: 1, loops: vec![m::Loop { steps: vec![1, 2, 3, 4, 5, 6, 7] }] };
        assert_eq!(outline(&odd).loops(), [vec![[1, 2], [4, 6], [9, 12]]]);
        let many = vec![vec![[0, 0]; 4]; doc::Outline::MAX_CORNERS];
        let long = vec![[1, 1]; doc::Outline::MAX_CORNERS - 6];
        assert_eq!(
            doc::Outline::new([many, vec![long]].concat()).loops().iter().map(Vec::len).collect::<Vec<_>>(),
            [doc::Outline::MAX_CORNERS - 6, 4]
        );
    }

    #[test]
    fn a_manifest_is_checked_and_loses_only_what_is_unknown() {
        let param = |r#type| m::Param { name: "to".into(), r#type, ..Default::default() };
        let c = |id: &str, kind, param| m::Command { id: id.into(), kind, params: vec![param], ..Default::default() };
        let text = || param(Some(m::ParamType::Text(m::AnyText {})));
        let mut a = m::Manifest {
            id: "a".into(),
            commands_version: 1,
            oldest: 1,
            commands: vec![c("a.x", 1, text()), c("a.y", 9, text())],
            ..Default::default()
        };
        a.commands.push(c("a.z", 1, param(None)));
        a.commands[0].shortcut = Some("Hyper+X".into());
        let read = manifest(a.clone()).unwrap();
        assert_eq!(read.commands.iter().map(|c| (c.spec.id, c.spec.shortcut.is_some())).collect::<Vec<_>>(), [("a.x", false)]);
        a.crop = Some("a.x".into());
        assert_eq!(manifest(a.clone()).unwrap().crop, None, "it takes no rectangle");
        a.commands[0].params = ["x", "y", "width", "height"].map(|n| m::Param { name: n.into(), ..text() }).into();
        assert_eq!(manifest(a.clone()).unwrap().crop, Some("a.x"));
        a.place = Some("a.x".into());
        assert_eq!(manifest(a.clone()).unwrap().place, None, "it needs more than a path");
        let path = |kept: &str| m::Param { name: "path".into(), kept: Some(kept.into()), ..param(Some(m::ParamType::Path(m::AnyPath {}))) };
        let named = m::Param { name: "name".into(), default: Some(Value::Text(String::new()).into()), ..text() };
        a.commands.push(m::Command { params: vec![path("name"), named.clone()], ..c("a.put", 1, text()) });
        a.place = Some("a.put".into());
        let read = manifest(a.clone()).unwrap();
        assert_eq!((read.place, read.commands[1].spec.params[0].kept), (Some("a.put"), Some("name")));
        a.commands.last_mut().unwrap().params = vec![path("nothing"), named];
        assert!(manifest(a.clone()).unwrap_err().contains("keep a file in `a.put`"));
        a.commands.pop();
        let shape = ["x", "y", "width", "height", "how"];
        let takes = |id: &str, names: &[&str]| {
            let params = names.iter().map(|n| m::Param { name: n.to_string(), ..text() }).collect();
            m::Command { params, ..c(id, 1, text()) }
        };
        let used = a.commands.len();
        a.commands.extend([takes("a.oval", &shape), takes("a.free", &["points", "how"]), takes("a.off", &[])]);
        a.selects = Some(m::Selects { rectangle: "a.oval".into(), ellipse: "a.oval".into(), lasso: "a.free".into(), none: "a.off".into() });
        let all = crate::Selects { rectangle: "a.oval", ellipse: "a.oval", lasso: "a.free", none: "a.off" };
        assert_eq!(manifest(a.clone()).unwrap().selects, Some(all));
        a.selects.as_mut().unwrap().rectangle = "a.x".into();
        assert_eq!(manifest(a.clone()).unwrap().selects, None, "it cannot say how");
        a.selects.as_mut().unwrap().rectangle = "a.oval".into();
        a.selects.as_mut().unwrap().none = "a.free".into();
        assert_eq!(manifest(a.clone()).unwrap().selects, None, "it needs more than a tool gives");
        a.commands.truncate(used);
        a.commands.push(c("a.x", 1, text()));
        assert!(manifest(a.clone()).unwrap_err().contains("two commands `a.x`"));
        a.commands[0].id = "file.open".into();
        assert!(manifest(a).unwrap_err().contains("`file.open`"));
    }

    #[test]
    fn a_manifest_that_hadal_could_not_start_with_is_refused() {
        let command = |id: &str| m::Command { id: id.into(), kind: 1, ..Default::default() };
        let good = m::Manifest {
            id: "a".into(),
            commands_version: 3,
            oldest: 2,
            commands: vec![command("a.x"), command("a.y")],
            upgrades: vec![m::UpgradeStep { from: 2, command: "a.old".into() }],
            file_types: vec!["dots".into()],
            document_type: Some("dotsdoc".into()),
            engines: vec![m::Engine { port: "p".into(), has_devices: false }],
            exports: vec![export_type(&ExportType::JPEG)],
            ..Default::default()
        };
        manifest(good.clone()).unwrap();
        type Spoil = fn(&mut m::Manifest);
        let bad: [(&str, Spoil); 14] = [
            ("lowercase", |a| a.id = "A b".into()),
            ("version 0", |a| a.oldest = 0),
            ("version 0", |a| a.commands_version = 0),
            ("version 4", |a| a.oldest = 4),
            ("from version 1", |a| a.upgrades[0].from = 1),
            ("from version 3", |a| a.upgrades[0].from = 3),
            ("twice", |a| a.upgrades.push(a.upgrades[0].clone())),
            ("saves", |a| a.document_type = Some("dots".into())),
            ("two engines", |a| a.engines.push(a.engines[0].clone())),
            ("without a name", |a| a.exports[0].name.clear()),
            ("as two kinds", |a| a.exports.push(a.exports[0].clone())),
            ("quality of 101", |a| a.exports[0].quality = Some(101)),
            (".png files", |a| a.commands[0].creates = Some("png".into())),
            ("`version`", |a| a.commands[0].params = vec![m::Param { name: "version".into(), ..Default::default() }]),
        ];
        for (what, spoil) in bad {
            let mut a = good.clone();
            spoil(&mut a);
            let why = manifest(a).unwrap_err();
            assert!(why.contains(what), "{what}: {why}");
        }
        let mut a = good.clone();
        a.commands[0].shortcut = Some("Mod+Shift+L".into());
        a.commands[1].also = vec!["Shift+Mod+L".into()];
        assert!(manifest(a).unwrap_err().contains("two commands with the shortcut"));
    }
}
