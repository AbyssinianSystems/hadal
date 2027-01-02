// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Version 1 of the interface between Hadal and an app: its messages, as protobuf.
//!
//! These types are the source. `interface/v1.proto` is written from them and records every field there has
//! been; `tests/interface.rs` fails on a change the version rules forbid (`docs/design-app-interface.md`):
//!
//! - Add fields, message kinds and enum values under numbers never used before, and raise [`super::VERSION`]'s
//!   minor.
//! - Change or remove nothing. That takes a new major version, with messages of its own.
//! - A side that is older leaves a new field out, and it then reads as 0, empty or false. Where that would
//!   mean something else than "as before", make the field `optional`.

use std::collections::BTreeMap;

/// From Hadal to the app.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ToApp {
    /// Answers carry it back. 0: it wants no answer.
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(oneof = "Ask", tags = "2, 3, 4, 5, 6, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 30, 31, 32, 33, 34, 35, 40, 41, 42, 43")]
    pub ask: Option<Ask>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
#[allow(clippy::large_enum_variant)] // One at a time, on its way.
pub enum Ask {
    /// The answer to a hello Hadal can work with. The app answers with its manifest.
    #[prost(message, tag = "2")]
    Welcome(Welcome),
    /// The answer to any other hello. Nothing comes after it.
    #[prost(message, tag = "3")]
    Refused(Refused),
    /// More shared memory to fill. No answer.
    #[prost(message, tag = "4")]
    Slots(Slots),
    /// End: finish what was asked, stop the engines, answer done, and exit.
    #[prost(message, tag = "5")]
    Stop(Stop),
    /// Answer at once, whatever the engines do: it shows that the app has not stopped working. Answer: done.
    /// Any other answer does too, so an app that does not know this can say so.
    #[prost(message, tag = "6")]
    Ping(Ping),

    /// Open a document. Answer: its state.
    #[prost(message, tag = "10")]
    Open(Open),
    /// Forget a document and all its states. No answer.
    #[prost(message, tag = "11")]
    Close(Close),
    /// Run a command on a document. Answer: its state, or failed, with the document as it was.
    #[prost(message, tag = "12")]
    Run(Run),
    /// Run a command that makes a new document. Answer: created or failed; after created also done or
    /// failed, when the file it starts from is written.
    #[prost(message, tag = "13")]
    Create(Create),
    /// Undo: go back to an earlier state. The states after it are gone. Answer: the document's state.
    #[prost(message, tag = "14")]
    Restore(Restore),
    /// The valid values of a parameter. Answer: choices.
    #[prost(message, tag = "15")]
    ListChoices(ListChoices),
    /// Add a finished stroke to a document. Answer: its state, or failed, with the document as it was.
    #[prost(message, tag = "16")]
    Paint(Paint),
    /// Keep these states until release, whatever happens to their documents. Answer: held.
    #[prost(message, tag = "17")]
    Hold(Hold),
    /// No answer.
    #[prost(message, tag = "18")]
    Release(Release),
    /// Take a command from an older version of the app's command set to the next. Answer: upgraded.
    #[prost(message, tag = "19")]
    Upgrade(Upgrade),
    /// A document went out of sight or came back. The app need not work ahead for one that is paused. It
    /// still answers for it. No answer.
    #[prost(message, tag = "20")]
    Pause(Pause),

    /// The user's device setting, for an engine. No answer.
    #[prost(message, tag = "30")]
    SetDevice(SetDevice),
    /// Bring an engine to the documents as listed. Answer: the changed pixels, then synced.
    #[prost(message, tag = "31")]
    Sync(Sync),
    /// The same, then write one of them to a file. Answer: as for sync.
    #[prost(message, tag = "32")]
    Export(Export),
    /// What serves a port. Answer: the engine's version, or failed.
    #[prost(message, tag = "33")]
    AskVersion(AskVersion),
    /// What a saved document should hold for an engine. Answer: parts, then kept.
    #[prost(message, tag = "34")]
    Keep(Keep),
    /// Get an engine ready before it is needed. Answer: done, also if it did not work.
    #[prost(message, tag = "35")]
    WarmUp(WarmUp),

    /// What an image file is. The first part of the answer to read image and image size. This and the next
    /// three carry the app's own number for what it asked, and want no answer.
    #[prost(message, tag = "40")]
    Image(Image),
    /// The next pixels of an image that is read. There can be several.
    #[prost(message, tag = "41")]
    ImagePart(ImagePart),
    /// The app may send this many more tiles of the image it writes.
    #[prost(message, tag = "42")]
    MoreTiles(MoreTiles),
    /// Ends the answer to everything an app asks about image files.
    #[prost(message, tag = "43")]
    ImageDone(ImageDone),
}

/// From the app to Hadal. The first one is a hello. Where an answer has parts, they come before the one that
/// ends it, and Hadal skips those it does not know.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ToHadal {
    /// Of the message this answers. 0: it answers none.
    #[prost(uint64, tag = "1")]
    pub id: u64,
    /// The shared memory this message fills. Hadal gives it back after reading, also if it does not know the
    /// message. The message names a slot by its place in this list, from 0.
    #[prost(message, repeated, tag = "50")]
    pub slots: Vec<Slot>,
    #[prost(oneof = "Say", tags = "2, 3, 4, 5, 6, 10, 11, 12, 13, 14, 20, 21, 22, 23, 24, 25, 26, 30, 31, 32, 33, 34, 35, 36")]
    pub say: Option<Say>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum Say {
    #[prost(message, tag = "2")]
    Hello(Hello),
    #[prost(message, tag = "3")]
    Manifest(Manifest),
    /// It did not work, or this version of the app does not know what was asked.
    #[prost(message, tag = "4")]
    Failed(Failed),
    #[prost(message, tag = "5")]
    Done(Done),
    /// An engine's condition changed. Answers nothing; it comes before the answer that shows the change.
    #[prost(message, tag = "6")]
    Health(Health),

    #[prost(message, tag = "10")]
    State(State),
    #[prost(message, tag = "11")]
    Created(Created),
    #[prost(message, tag = "12")]
    Choices(Choices),
    #[prost(message, tag = "13")]
    Held(Held),
    #[prost(message, tag = "14")]
    Upgraded(Upgraded),

    /// Part of the answer to a sync or an export. There can be several for one document.
    #[prost(message, tag = "20")]
    Pixels(Pixels),
    /// As pixels.
    #[prost(message, tag = "21")]
    Thumbnails(Thumbnails),
    /// Part of the answer to keep: the next bytes of the file.
    #[prost(message, tag = "22")]
    Part(Part),
    /// Ends the answer to a sync or an export.
    #[prost(message, tag = "23")]
    Synced(Synced),
    /// Ends the answer to keep.
    #[prost(message, tag = "24")]
    Kept(Kept),
    #[prost(message, tag = "25")]
    EngineVersion(EngineVersion),
    /// As pixels, but at most one for a document. Without one it keeps the outline it has.
    #[prost(message, tag = "26")]
    Outline(Outline),

    // Image files, which Hadal reads and writes for the app. Any time after the manifest. The app numbers what it
    // asks in `ask`, from 1, and does not use a number again.
    /// Read an image file. Answer: image, its parts, then image done.
    #[prost(message, tag = "30")]
    ReadImage(ReadImage),
    /// How large the image in a file is. Quick, and does not wait for other images. Answer: image, then image done.
    #[prost(message, tag = "31")]
    ImageSize(ImageSize),
    /// Write an image file. Hadal says with more tiles how many it takes. Answer: image done.
    #[prost(message, tag = "32")]
    WriteImage(WriteImage),
    /// The next pixels of the image that is written.
    #[prost(message, tag = "33")]
    ImageTiles(ImageTiles),
    /// The app cannot supply the rest. The file stays as it was. Hadal still answers image done.
    #[prost(message, tag = "34")]
    StopImage(StopImage),
    /// What reads and writes image files. Answer: image done, with the version.
    #[prost(message, tag = "35")]
    ImagesVersion(ImagesVersion),
    /// Gives back the shared memory of image parts, once the app has read it.
    #[prost(message, tag = "36")]
    Took(Slots),
}

/// What an app says first. Every major version keeps this message as it is, and the numbers of it, of
/// welcome and of refused: they are how two sides find out that they do not fit.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Hello {
    /// The version of the interface the app speaks.
    #[prost(uint32, tag = "1")]
    pub major: u32,
    #[prost(uint32, tag = "2")]
    pub minor: u32,
    /// The app's name, for the user.
    #[prost(string, tag = "3")]
    pub app: String,
    /// The app's own version, for the user.
    #[prost(string, tag = "4")]
    pub version: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Welcome {
    /// The version of the interface Hadal speaks to this app: the app's major version.
    #[prost(uint32, tag = "1")]
    pub major: u32,
    #[prost(uint32, tag = "2")]
    pub minor: u32,
    /// Hadal's own version, for the user.
    #[prost(string, tag = "3")]
    pub version: String,
    /// The shared memory for pixels.
    #[prost(message, optional, tag = "4")]
    pub pool: Option<Pool>,
    /// The first slots the app may fill.
    #[prost(message, optional, tag = "5")]
    pub free: Option<Slots>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Refused {
    /// A full sentence that names both versions.
    #[prost(string, tag = "1")]
    pub why: String,
}

/// Shared memory of `slots` slots, made by Hadal.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Pool {
    /// As the system names it.
    #[prost(string, tag = "1")]
    pub name: String,
    /// At least a tile: 256 x 256 pixels of 4 bytes.
    #[prost(uint64, tag = "2")]
    pub slot_bytes: u64,
    #[prost(uint32, tag = "3")]
    pub slots: u32,
}

/// A slot the app may fill once.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Slot {
    #[prost(uint32, tag = "1")]
    pub slot: u32,
    /// Another one each time the slot is used again.
    #[prost(uint32, tag = "2")]
    pub generation: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Slots {
    #[prost(message, repeated, tag = "1")]
    pub free: Vec<Slot>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Stop {}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Ping {}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Done {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Failed {
    /// For the user.
    #[prost(string, tag = "1")]
    pub why: String,
}

/// The file beside an app's program that says what the app is, so that Hadal knows without starting it. The
/// program writes it (`--manifest FILE`). It is this one message, without a length.
#[derive(Clone, PartialEq, prost::Message)]
pub struct AppFile {
    /// What the program will say first.
    #[prost(message, optional, tag = "1")]
    pub hello: Option<Hello>,
    /// What it will say after a welcome.
    #[prost(message, optional, tag = "2")]
    pub manifest: Option<Manifest>,
}

/// What an app is and has. It never changes while it runs.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Manifest {
    /// Lowercase ASCII letters, digits and `_`. The ids of the app's commands begin with it and a dot.
    #[prost(string, tag = "1")]
    pub id: String,
    /// What the window calls itself while one of the app's documents is in front.
    #[prost(string, optional, tag = "2")]
    pub title: Option<String>,
    /// The version of the app's command set.
    #[prost(uint32, tag = "3")]
    pub commands_version: u32,
    /// The oldest version of it that files may be pinned at.
    #[prost(uint32, tag = "4")]
    pub oldest: u32,
    #[prost(message, repeated, tag = "5")]
    pub commands: Vec<Command>,
    /// What there is an upgrade for.
    #[prost(message, repeated, tag = "6")]
    pub upgrades: Vec<UpgradeStep>,
    /// Extensions the app opens, lowercase, without the dot. So are the next two.
    #[prost(string, repeated, tag = "7")]
    pub file_types: Vec<String>,
    /// Of its own documents.
    #[prost(string, optional, tag = "8")]
    pub document_type: Option<String>,
    /// Of what it exports: the first of `exports`, for a Hadal that does not know that field.
    #[prost(string, optional, tag = "9")]
    pub export_type: Option<String>,
    /// Brushes work on its documents.
    #[prost(bool, tag = "10")]
    pub paints: bool,
    #[prost(message, repeated, tag = "11")]
    pub engines: Vec<Engine>,
    /// The command that cuts a document to a rectangle, with the whole numbers `x`, `y`, `width` and `height`.
    /// Hadal's crop tool runs it. Missing: the app's documents cannot be cropped.
    #[prost(string, optional, tag = "12")]
    pub crop: Option<String>,
    /// What it exports, the usual one first. Empty: only `export_type`, without options.
    #[prost(message, repeated, tag = "13")]
    pub exports: Vec<ExportType>,
    /// The command that puts a file into a document, an edit that needs only the text `path`. Hadal runs it for
    /// a file of one of `file_types` that is dropped on a document. Missing: such a file opens by itself.
    #[prost(string, optional, tag = "14")]
    pub place: Option<String>,
    /// The commands that change which part of a document is selected. Hadal's selection tools run them. Missing:
    /// the app's documents have no selection.
    #[prost(message, optional, tag = "15")]
    pub selects: Option<Selects>,
}

/// Edits. The first three take the text `how`: `replace`, `add`, `subtract` or `intersect`.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Selects {
    /// Takes the numbers `x`, `y`, `width` and `height`, in the document's pixels.
    #[prost(string, tag = "1")]
    pub rectangle: String,
    /// As `rectangle`, which is around the ellipse.
    #[prost(string, tag = "2")]
    pub ellipse: String,
    /// Takes the text `points`: the corners of a shape, each as `x,y`, with spaces between them.
    /// At most 32,768 of them.
    #[prost(string, tag = "3")]
    pub lasso: String,
    /// Drops the selection, so that all of the document can be changed. It needs no argument.
    #[prost(string, tag = "4")]
    pub none: String,
}

/// A kind of file an app exports.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ExportType {
    /// What people call it.
    #[prost(string, tag = "1")]
    pub name: String,
    /// Lowercase, without the dot, the usual one first.
    #[prost(string, repeated, tag = "2")]
    pub extensions: Vec<String>,
    /// It takes a quality from 1 to 100. This is the one it has if an export gives none, or 0 if it then keeps
    /// every pixel as it is.
    #[prost(uint32, optional, tag = "3")]
    pub quality: Option<u32>,
    /// It takes the colour that goes behind transparent parts.
    #[prost(bool, tag = "4")]
    pub background: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct UpgradeStep {
    /// From this version of the command set to the next.
    #[prost(uint32, tag = "1")]
    pub from: u32,
    #[prost(string, tag = "2")]
    pub command: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Engine {
    #[prost(string, tag = "1")]
    pub port: String,
    /// It follows the device setting.
    #[prost(bool, tag = "2")]
    pub has_devices: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Command {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub title: String,
    #[prost(enumeration = "CommandKind", tag = "3")]
    pub kind: i32,
    /// The top-level menu it is in.
    #[prost(string, optional, tag = "4")]
    pub menu: Option<String>,
    /// For example `Mod+Shift+Z`. `Mod` is Cmd on macOS and Ctrl elsewhere.
    #[prost(string, optional, tag = "5")]
    pub shortcut: Option<String>,
    /// More of them, which menus do not show.
    #[prost(string, repeated, tag = "6")]
    pub also: Vec<String>,
    #[prost(message, repeated, tag = "7")]
    pub params: Vec<Param>,
    #[prost(string, tag = "8")]
    pub help: String,
    #[prost(bool, tag = "9")]
    pub needs_document: bool,
    /// It makes a new document, which starts from a file with this extension.
    #[prost(string, optional, tag = "10")]
    pub creates: Option<String>,
}

/// Hadal leaves out a command of a kind it does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum CommandKind {
    Unspecified = 0,
    /// Changes a document. In its history.
    Edit = 1,
    /// Changes how a document is shown. Not in its history.
    View = 2,
    App = 3,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Param {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub help: String,
    /// Without one the parameter is required.
    #[prost(message, optional, tag = "3")]
    pub default: Option<Value>,
    /// The app has a list of valid values under this name.
    #[prost(string, optional, tag = "4")]
    pub choices: Option<String>,
    /// Only for a path of an edit. The document keeps a copy of the file, and the command gets the copy's path.
    /// The text parameter that this names gets what the file was called, if it is empty.
    #[prost(string, optional, tag = "5")]
    pub kept: Option<String>,
    /// Hadal leaves out a command with a type it does not know.
    #[prost(oneof = "ParamType", tags = "10, 11, 12, 13, 14, 15")]
    pub r#type: Option<ParamType>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum ParamType {
    #[prost(message, tag = "10")]
    Bool(AnyBool),
    #[prost(message, tag = "11")]
    Int(IntRange),
    #[prost(message, tag = "12")]
    Float(FloatRange),
    #[prost(message, tag = "13")]
    Text(AnyText),
    /// Text: `#RRGGBB` or `#RRGGBBAA`, sRGB.
    #[prost(message, tag = "14")]
    Color(AnyColor),
    /// Text: a file system path.
    #[prost(message, tag = "15")]
    Path(AnyPath),
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct AnyBool {}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct IntRange {
    #[prost(int64, optional, tag = "1")]
    pub min: Option<i64>,
    #[prost(int64, optional, tag = "2")]
    pub max: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct FloatRange {
    #[prost(double, optional, tag = "1")]
    pub min: Option<f64>,
    #[prost(double, optional, tag = "2")]
    pub max: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct AnyText {}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct AnyColor {}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct AnyPath {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Value {
    #[prost(oneof = "Is", tags = "1, 2, 3, 4")]
    pub is: Option<Is>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum Is {
    #[prost(bool, tag = "1")]
    Bool(bool),
    #[prost(int64, tag = "2")]
    Int(i64),
    #[prost(double, tag = "3")]
    Float(f64),
    #[prost(string, tag = "4")]
    Text(String),
}

/// A command with its arguments, by parameter.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Invocation {
    #[prost(string, tag = "1")]
    pub command: String,
    #[prost(btree_map = "string, message", tag = "2")]
    pub args: BTreeMap<String, Value>,
}

/// `doc` in these messages is Hadal's number for a document. It never gives one to two documents.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Open {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    /// The file's path.
    #[prost(string, tag = "2")]
    pub source: String,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Close {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Run {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    /// Every parameter of the command has a value of its type.
    #[prost(message, optional, tag = "2")]
    pub run: Option<Invocation>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Create {
    #[prost(message, optional, tag = "1")]
    pub run: Option<Invocation>,
    /// Where to write the file the document starts from.
    #[prost(string, tag = "2")]
    pub to: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Created {
    /// The document's.
    #[prost(string, tag = "1")]
    pub name: String,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Restore {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ListChoices {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    /// The list's name, from the parameter.
    #[prost(string, tag = "2")]
    pub source: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Choices {
    #[prost(message, repeated, tag = "1")]
    pub list: Vec<Choice>,
    /// What a required parameter starts with.
    #[prost(message, optional, tag = "2")]
    pub picked: Option<Value>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Choice {
    #[prost(message, optional, tag = "1")]
    pub value: Option<Value>,
    #[prost(string, tag = "2")]
    pub label: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Upgrade {
    #[prost(uint32, tag = "1")]
    pub from: u32,
    #[prost(message, optional, tag = "2")]
    pub run: Option<Invocation>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Upgraded {
    #[prost(message, optional, tag = "1")]
    pub run: Option<Invocation>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Pause {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    #[prost(bool, tag = "2")]
    pub paused: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Hold {
    #[prost(message, repeated, tag = "1")]
    pub states: Vec<HeldState>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct HeldState {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Held {
    #[prost(uint64, tag = "1")]
    pub hold: u64,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Release {
    #[prost(uint64, tag = "1")]
    pub hold: u64,
}

/// The state a document is in, and all that Hadal asks about it often, so that it does not have to.
#[derive(Clone, PartialEq, prost::Message)]
pub struct State {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    /// The app's name for this state. No other state has it. After a command that changed nothing it is
    /// the same as before.
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    /// The state in one line, for people and scripts.
    #[prost(string, tag = "3")]
    pub summary: String,
    #[prost(message, repeated, tag = "4")]
    pub panels: Vec<Panel>,
    /// The commands that cannot run now. All others can.
    #[prost(message, repeated, tag = "5")]
    pub blocked: Vec<Blocked>,
    /// What a stroke paints on.
    #[prost(message, optional, tag = "6")]
    pub target: Option<Target>,
    /// Why there is no target.
    #[prost(string, tag = "7")]
    pub no_target: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Blocked {
    #[prost(string, tag = "1")]
    pub command: String,
    #[prost(string, tag = "2")]
    pub why: String,
}

/// What an app shows in one of Hadal's panels. Hadal draws it. Colours in it are the document's.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Panel {
    /// `properties`, `layers`, or `canvas` for what stands there while the document has no pixels.
    #[prost(string, tag = "1")]
    pub id: String,
    /// From the top down.
    #[prost(message, repeated, tag = "2")]
    pub controls: Vec<Control>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Control {
    /// What a person would call it. All that a Hadal shows of a kind of control it does not know.
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(oneof = "Shows", tags = "10, 11, 12, 13, 14, 15, 16")]
    pub shows: Option<Shows>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum Shows {
    #[prost(message, tag = "10")]
    Text(Text),
    #[prost(message, tag = "11")]
    Buttons(Buttons),
    #[prost(message, tag = "12")]
    Row(ControlRow),
    #[prost(message, tag = "13")]
    Pick(Pick),
    #[prost(message, tag = "14")]
    Slider(Slider),
    #[prost(message, tag = "15")]
    Colour(Colour),
    #[prost(message, tag = "16")]
    List(List),
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Text {
    #[prost(string, tag = "1")]
    pub text: String,
    #[prost(enumeration = "Role", tag = "2")]
    pub role: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum Role {
    /// An explanation. Also what a role reads as that Hadal does not know.
    Note = 0,
    /// Over the controls it names.
    Heading = 1,
    /// One line on what the controls work on now.
    Status = 2,
    /// Values, in letters of one width.
    Values = 3,
}

/// Next to each other, on more lines if there is no room.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Buttons {
    #[prost(message, repeated, tag = "1")]
    pub buttons: Vec<Button>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Button {
    #[prost(string, tag = "1")]
    pub label: String,
    #[prost(message, optional, tag = "2")]
    pub run: Option<Invocation>,
    /// Of one that is off, only the command counts: its tooltip names it.
    #[prost(bool, tag = "3")]
    pub on: bool,
}

/// Controls next to each other, each as wide as the others.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ControlRow {
    #[prost(message, repeated, tag = "1")]
    pub controls: Vec<Control>,
}

/// One value out of a list.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Pick {
    /// Without any it cannot be used.
    #[prost(message, repeated, tag = "1")]
    pub options: Vec<Choice>,
    #[prost(message, optional, tag = "2")]
    pub picked: Option<Value>,
    /// Shown while nothing is picked.
    #[prost(string, tag = "3")]
    pub empty: String,
    #[prost(message, optional, tag = "4")]
    pub fill: Option<Fill>,
}

/// A number from 0 to 1. The command runs when it is let go.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Slider {
    #[prost(double, tag = "1")]
    pub value: f64,
    /// One that is off only shows its value.
    #[prost(bool, tag = "2")]
    pub on: bool,
    #[prost(message, optional, tag = "3")]
    pub fill: Option<Fill>,
}

/// A colour that can be absent: sRGB, `#RRGGBB`.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Colour {
    #[prost(string, optional, tag = "1")]
    pub value: Option<String>,
    /// What it offers until there has been one.
    #[prost(string, tag = "2")]
    pub start: String,
    #[prost(message, optional, tag = "3")]
    pub fill: Option<Fill>,
    #[prost(message, optional, tag = "4")]
    pub clear: Option<Button>,
}

/// A command that is complete but for the value from a control.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Fill {
    #[prost(message, optional, tag = "1")]
    pub run: Option<Invocation>,
    /// The parameter that takes the value.
    #[prost(string, tag = "2")]
    pub arg: String,
}

/// Rows in a tree, from the top down.
#[derive(Clone, PartialEq, prost::Message)]
pub struct List {
    /// Each row is followed by those in it.
    #[prost(message, repeated, tag = "1")]
    pub rows: Vec<Row>,
    /// Shown without rows.
    #[prost(string, tag = "2")]
    pub empty: String,
    /// Where a row is dropped: as a row's bottom, for the list itself.
    #[prost(message, optional, tag = "3")]
    pub bottom: Option<MoreArgs>,
}

/// Arguments that complete a command.
#[derive(Clone, PartialEq, prost::Message)]
pub struct MoreArgs {
    #[prost(btree_map = "string, message", tag = "1")]
    pub args: BTreeMap<String, Value>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Row {
    /// No other row in the document's panels has it, and it stays the same while the row is there.
    #[prost(uint64, tag = "1")]
    pub id: u64,
    /// How many rows it is in.
    #[prost(uint32, tag = "2")]
    pub depth: u32,
    #[prost(string, tag = "3")]
    pub name: String,
    #[prost(bool, tag = "4")]
    pub selected: bool,
    #[prost(message, optional, tag = "5")]
    pub select: Option<Invocation>,
    #[prost(message, optional, tag = "6")]
    pub visible: Option<Switch>,
    #[prost(message, repeated, tag = "7")]
    pub pictures: Vec<Picture>,
    /// At the right end.
    #[prost(string, repeated, tag = "8")]
    pub notes: Vec<String>,
    #[prost(message, optional, tag = "9")]
    pub rename: Option<Fill>,
    /// Moves the row when it is dropped, completed by where: `above` of the row that will be right under
    /// it, or, without one, the `bottom` of what it will be in.
    #[prost(message, optional, tag = "10")]
    pub moves: Option<Invocation>,
    #[prost(message, optional, tag = "11")]
    pub above: Option<MoreArgs>,
    /// Only a row with this can have others in it.
    #[prost(message, optional, tag = "12")]
    pub bottom: Option<MoreArgs>,
    /// What a click with Ctrl, or Cmd on a Mac, runs instead of `select`.
    #[prost(message, optional, tag = "13")]
    pub also: Option<Invocation>,
    /// What a click with Shift runs instead of `select`.
    #[prost(message, optional, tag = "14")]
    pub through: Option<Invocation>,
}

/// Something that is on or off.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Switch {
    #[prost(bool, tag = "1")]
    pub on: bool,
    /// Changes it to the other.
    #[prost(message, optional, tag = "2")]
    pub run: Option<Invocation>,
}

/// A small picture in a row.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Picture {
    /// The thumbnail it shows.
    #[prost(message, optional, tag = "1")]
    pub of: Option<Target>,
    /// It has no effect: it is crossed out.
    #[prost(bool, tag = "2")]
    pub off: bool,
    /// What a click runs.
    #[prost(message, optional, tag = "3")]
    pub pick: Option<Invocation>,
    #[prost(bool, tag = "4")]
    pub picked: bool,
    /// What it is without a thumbnail, or until there is one.
    #[prost(oneof = "Blank", tags = "10, 11")]
    pub blank: Option<Blank>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum Blank {
    /// The mark of a row that has others in it.
    #[prost(message, tag = "10")]
    Group(GroupMark),
    #[prost(message, tag = "11")]
    Colour(Rgba),
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct GroupMark {}

/// sRGB with straight alpha, each from 0 to 1.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Rgba {
    #[prost(float, tag = "1")]
    pub r: f32,
    #[prost(float, tag = "2")]
    pub g: f32,
    #[prost(float, tag = "3")]
    pub b: f32,
    #[prost(float, tag = "4")]
    pub a: f32,
}

/// What a stroke paints on.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Target {
    #[prost(uint64, tag = "1")]
    pub layer: u64,
    /// A painted shape of the layer's mask, instead of its pixels.
    #[prost(uint32, optional, tag = "2")]
    pub mask: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Paint {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    #[prost(message, optional, tag = "2")]
    pub target: Option<Target>,
    #[prost(message, optional, tag = "3")]
    pub setup: Option<Setup>,
    #[prost(message, repeated, tag = "4")]
    pub points: Vec<Point>,
}

/// Everything about a stroke but its points.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Setup {
    #[prost(message, optional, tag = "1")]
    pub brush: Option<Brush>,
    #[prost(message, optional, tag = "2")]
    pub symmetry: Option<Symmetry>,
    /// Where random numbers start.
    #[prost(uint64, tag = "3")]
    pub seed: u64,
}

/// The names in here are those of Hadal's recipes. An app skips a setting or an input it does not know, and
/// refuses the stroke for a mode or a join it does not know.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Brush {
    /// By setting, for example `size`. One that is missing has its default.
    #[prost(btree_map = "string, float", tag = "1")]
    pub values: BTreeMap<String, f32>,
    #[prost(message, repeated, tag = "2")]
    pub drives: Vec<Drive>,
    /// `paint`, `behind`, `erase` or `inside`.
    #[prost(string, tag = "3")]
    pub mode: String,
    /// Red, green, blue, in the document's own numbers.
    #[prost(float, repeated, tag = "4")]
    pub color: Vec<f32>,
    #[prost(float, repeated, tag = "5")]
    pub second_color: Vec<f32>,
    /// Mixes like paint instead of like light.
    #[prost(bool, tag = "6")]
    pub pigment: bool,
    /// An image's path. Without one the tip is round.
    #[prost(string, optional, tag = "7")]
    pub tip: Option<String>,
    #[prost(message, optional, tag = "8")]
    pub second_tip: Option<SecondTip>,
    #[prost(message, optional, tag = "9")]
    pub grain: Option<Grain>,
    #[prost(float, tag = "10")]
    pub smoothing: f32,
    #[prost(float, tag = "11")]
    pub string: f32,
    #[prost(float, tag = "12")]
    pub taper_in: f32,
    #[prost(float, tag = "13")]
    pub taper_out: f32,
    #[prost(float, tag = "14")]
    pub taper_size: f32,
    #[prost(float, tag = "15")]
    pub taper_opacity: f32,
}

/// An input that changes a setting.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Drive {
    #[prost(string, tag = "1")]
    pub setting: String,
    /// For example `pressure`.
    #[prost(string, tag = "2")]
    pub input: String,
    /// What counts as 1 for speed, distance and time.
    #[prost(float, tag = "3")]
    pub span: f32,
    #[prost(message, repeated, tag = "4")]
    pub curve: Vec<CurvePoint>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct CurvePoint {
    #[prost(float, tag = "1")]
    pub x: f32,
    #[prost(float, tag = "2")]
    pub y: f32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SecondTip {
    /// An image's path. Without one it is round.
    #[prost(string, optional, tag = "1")]
    pub image: Option<String>,
    #[prost(float, tag = "2")]
    pub size: f32,
    #[prost(float, tag = "3")]
    pub angle: f32,
    #[prost(float, tag = "4")]
    pub scatter: f32,
    /// `multiply`, `subtract`, `darken` or `lighten`.
    #[prost(string, tag = "5")]
    pub join: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Grain {
    /// An image's path.
    #[prost(string, tag = "1")]
    pub image: String,
    #[prost(float, tag = "2")]
    pub scale: f32,
    /// As for a second tip, but not `lighten`.
    #[prost(string, tag = "3")]
    pub join: String,
    /// Goes along with the brush instead of lying still.
    #[prost(bool, tag = "4")]
    pub moves: bool,
}

/// Copies of a stroke around a point.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Symmetry {
    /// In canvas pixels.
    #[prost(float, tag = "1")]
    pub x: f32,
    #[prost(float, tag = "2")]
    pub y: f32,
    /// Of the mirror's line, in turns.
    #[prost(float, tag = "3")]
    pub angle: f32,
    #[prost(uint32, tag = "4")]
    pub sectors: u32,
    #[prost(bool, tag = "5")]
    pub mirrored: bool,
}

/// Where the pointer was, in canvas pixels: the middle of the first one is at (0.5, 0.5).
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Point {
    #[prost(float, tag = "1")]
    pub x: f32,
    #[prost(float, tag = "2")]
    pub y: f32,
    /// 0 to 1. A mouse has 1.
    #[prost(float, tag = "3")]
    pub pressure: f32,
    #[prost(float, tag = "4")]
    pub tilt: f32,
    #[prost(float, tag = "5")]
    pub tilt_direction: f32,
    #[prost(float, tag = "6")]
    pub rotation: f32,
    /// In milliseconds, from any start.
    #[prost(float, tag = "7")]
    pub time: f32,
}

/// A stroke that is not finished: the pointer's input as it comes.
#[derive(Clone, PartialEq, prost::Message)]
pub struct LiveStroke {
    /// No other stroke has it.
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(message, optional, tag = "2")]
    pub target: Option<Target>,
    /// Only the first time this engine is told of the stroke.
    #[prost(message, optional, tag = "3")]
    pub setup: Option<Setup>,
    /// How many points the engine was told before.
    #[prost(uint64, tag = "4")]
    pub from: u64,
    /// Those that came after them.
    #[prost(message, repeated, tag = "5")]
    pub points: Vec<Point>,
}

/// A document as an engine is to have it.
#[derive(Clone, PartialEq, prost::Message)]
pub struct DocAt {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    /// The path of the file it was opened from.
    #[prost(string, tag = "3")]
    pub source: String,
    #[prost(string, tag = "4")]
    pub name: String,
    /// The path of a file with what this engine had the document keep.
    #[prost(string, optional, tag = "5")]
    pub kept: Option<String>,
    /// The stroke under the pointer, if it is on this document.
    #[prost(message, optional, tag = "6")]
    pub stroke: Option<LiveStroke>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SetDevice {
    #[prost(string, tag = "1")]
    pub port: String,
    /// `auto`, `cpu`, or a device's id.
    #[prost(string, tag = "2")]
    pub device: String,
    /// The most threads to use, for a CPU.
    #[prost(uint32, optional, tag = "3")]
    pub threads: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Sync {
    #[prost(string, tag = "1")]
    pub port: String,
    /// All documents of the app. The engine closes others it has.
    #[prost(message, repeated, tag = "2")]
    pub docs: Vec<DocAt>,
    /// Also list the engine's devices.
    #[prost(bool, tag = "3")]
    pub list_devices: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Export {
    #[prost(string, tag = "1")]
    pub port: String,
    /// As for a sync. Their states are current or held.
    #[prost(message, repeated, tag = "2")]
    pub docs: Vec<DocAt>,
    #[prost(uint64, tag = "3")]
    pub doc: u64,
    /// The path to write to.
    #[prost(string, tag = "4")]
    pub path: String,
    /// 1 to 100. Missing: the one the file's type has.
    #[prost(uint32, optional, tag = "5")]
    pub quality: Option<u32>,
    /// Goes behind transparent parts. Its alpha means nothing. Missing: white.
    #[prost(message, optional, tag = "6")]
    pub background: Option<Rgba>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AskVersion {
    #[prost(string, tag = "1")]
    pub port: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct EngineVersion {
    #[prost(string, tag = "1")]
    pub version: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Keep {
    #[prost(string, tag = "1")]
    pub port: String,
    #[prost(uint64, tag = "2")]
    pub doc: u64,
}

/// The first `bytes` bytes of the message's first slot.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Part {
    #[prost(uint64, tag = "1")]
    pub bytes: u64,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Kept {
    /// There is something to keep: the parts before this.
    #[prost(bool, tag = "1")]
    pub any: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WarmUp {
    #[prost(string, tag = "1")]
    pub port: String,
}

/// Tiles of a document's picture.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Pixels {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    /// Of the picture.
    #[prost(uint32, tag = "2")]
    pub width: u32,
    #[prost(uint32, tag = "3")]
    pub height: u32,
    /// The picture the document shows, edited, rather than another one.
    #[prost(bool, tag = "4")]
    pub edited: bool,
    /// Every tile of the picture comes. Otherwise those that do not come stay as they were.
    #[prost(bool, tag = "5")]
    pub whole: bool,
    #[prost(message, repeated, tag = "6")]
    pub tiles: Vec<Tile>,
}

/// 256 x 256 pixels, row by row: sRGB with straight alpha, 8 bits a channel, red first. What lies outside
/// the picture is not read.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Tile {
    /// Column and row, in tiles.
    #[prost(uint32, tag = "1")]
    pub x: u32,
    #[prost(uint32, tag = "2")]
    pub y: u32,
    /// Which of the message's slots has it.
    #[prost(uint32, tag = "3")]
    pub at: u32,
}

/// Small pictures of a document's layers and masks. An answer can have several of these for one document;
/// pictures that none of them names are gone.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Thumbnails {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    #[prost(message, repeated, tag = "2")]
    pub list: Vec<Thumbnail>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Thumbnail {
    #[prost(message, optional, tag = "1")]
    pub of: Option<Target>,
    #[prost(uint32, tag = "2")]
    pub width: u32,
    #[prost(uint32, tag = "3")]
    pub height: u32,
    /// Which of the message's slots has its pixels, row by row, in the format of a tile. Without it they are
    /// as they were.
    #[prost(uint32, optional, tag = "4")]
    pub at: Option<u32>,
}

/// Where a document's selection ends, to draw over it. No loops: there is nothing to draw.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Outline {
    #[prost(uint64, tag = "1")]
    pub doc: u64,
    #[prost(message, repeated, tag = "2")]
    pub loops: Vec<Loop>,
}

/// A closed line along the edges of pixels.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Loop {
    /// Its corners in order, in the document's pixels: x and y of the first, then how far each next one is from
    /// the one before.
    #[prost(sint32, repeated, tag = "1")]
    pub steps: Vec<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Synced {
    /// Why the engine could not follow.
    #[prost(string, optional, tag = "1")]
    pub failed: Option<String>,
    /// Documents it cannot open. Hadal closes them.
    #[prost(uint64, repeated, tag = "2")]
    pub refused: Vec<u64>,
    /// A live stroke it will not paint.
    #[prost(uint64, optional, tag = "3")]
    pub refused_stroke: Option<u64>,
    /// Sentences for the user.
    #[prost(string, repeated, tag = "4")]
    pub notices: Vec<String>,
    /// Only after an export.
    #[prost(message, optional, tag = "5")]
    pub exported: Option<Exported>,
    /// Only if they were asked for.
    #[prost(message, optional, tag = "6")]
    pub devices: Option<Devices>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Exported {
    #[prost(string, optional, tag = "1")]
    pub failed: Option<String>,
    #[prost(uint64, tag = "2")]
    pub bytes: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Devices {
    #[prost(string, optional, tag = "1")]
    pub failed: Option<String>,
    #[prost(message, repeated, tag = "2")]
    pub list: Vec<Device>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Device {
    /// For example `cpu:0` or `gpu:10de:2684:0`.
    #[prost(string, tag = "1")]
    pub id: String,
    /// For the user.
    #[prost(string, tag = "2")]
    pub name: String,
    #[prost(enumeration = "DeviceKind", tag = "3")]
    pub kind: i32,
    /// A GPU's driver and its version, for the user.
    #[prost(string, tag = "4")]
    pub driver: String,
    /// Hardware threads of a CPU.
    #[prost(uint32, tag = "5")]
    pub threads: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum DeviceKind {
    /// Virtual, software or unknown.
    OtherGpu = 0,
    Cpu = 1,
    DiscreteGpu = 2,
    IntegratedGpu = 3,
}

/// An engine's condition.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Health {
    #[prost(string, tag = "1")]
    pub port: String,
    #[prost(enumeration = "EngineState", tag = "2")]
    pub state: i32,
    /// Of the engine's process.
    #[prost(uint32, optional, tag = "3")]
    pub pid: Option<u32>,
    #[prost(uint32, tag = "4")]
    pub restarts: u32,
    /// Why it last went down or could not start.
    #[prost(string, optional, tag = "5")]
    pub last_loss: Option<String>,
    #[prost(string, optional, tag = "6")]
    pub version: Option<String>,
    /// The device in use.
    #[prost(message, optional, tag = "7")]
    pub device: Option<Device>,
    /// Why that is not the device the user chose, if it is not.
    #[prost(string, optional, tag = "8")]
    pub fell_back: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum EngineState {
    NotStarted = 0,
    Up = 1,
    /// It stopped and did not come back. Its next request starts it again.
    Down = 2,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReadImage {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
    #[prost(string, tag = "2")]
    pub path: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ImageSize {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
    #[prost(string, tag = "2")]
    pub path: String,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct ImagesVersion {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
}

/// An image file, as it is. Its pixels come upright, whatever the file says, and nothing is converted.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Image {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
    /// Of the upright image. The answer to image size holds only these two.
    #[prost(uint32, tag = "2")]
    pub width: u32,
    #[prost(uint32, tag = "3")]
    pub height: u32,
    #[prost(enumeration = "ImageFormat", tag = "4")]
    pub format: i32,
    #[prost(enumeration = "ImageDepth", tag = "5")]
    pub depth: i32,
    /// What the file has. The pixels always have four.
    #[prost(enumeration = "ImageChannels", tag = "6")]
    pub channels: i32,
    #[prost(message, optional, tag = "7")]
    pub colour: Option<ColourData>,
    /// As EXIF numbers it, 1 to 8. It is already applied.
    #[prost(uint32, tag = "8")]
    pub orientation: u32,
}

/// The pixels are a row of bytes: tile after tile, row by row, each 256 x 256 pixels, red first, with straight
/// alpha, at the image's depth, the lowest byte first. It is cut into parts of 262144 bytes, one in each of
/// these slots.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ImagePart {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
    #[prost(message, repeated, tag = "2")]
    pub filled: Vec<Slot>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct MoreTiles {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
    #[prost(uint32, tag = "2")]
    pub tiles: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ImageDone {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
    /// For the user.
    #[prost(string, optional, tag = "2")]
    pub failed: Option<String>,
    /// How large the file is that was written.
    #[prost(uint64, tag = "3")]
    pub bytes: u64,
    /// Only the answer to images version has it.
    #[prost(string, tag = "4")]
    pub version: String,
}

/// The file to write. Nothing is converted: what the format cannot hold is refused.
#[derive(Clone, PartialEq, prost::Message)]
pub struct WriteImage {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(uint32, tag = "3")]
    pub width: u32,
    #[prost(uint32, tag = "4")]
    pub height: u32,
    #[prost(enumeration = "ImageFormat", tag = "5")]
    pub format: i32,
    /// 0 to 100, for a JPEG and a lossy WebP. A WebP without it keeps every pixel as it is.
    #[prost(uint32, optional, tag = "6")]
    pub quality: Option<u32>,
    #[prost(enumeration = "ImageDepth", tag = "7")]
    pub depth: i32,
    /// What to keep of the pixels, which always have four.
    #[prost(enumeration = "ImageChannels", tag = "8")]
    pub channels: i32,
    #[prost(message, optional, tag = "9")]
    pub colour: Option<ColourData>,
}

/// The message's slots hold the next parts, cut as those of an image that is read.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct ImageTiles {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct StopImage {
    #[prost(uint64, tag = "1")]
    pub ask: u64,
    /// For the user.
    #[prost(string, tag = "2")]
    pub why: String,
}

/// What a file says about its colours. The first of these that is there describes the pixels: `cicp`, `icc`,
/// `srgb_intent`, `gama` with `chrm`. Without any they are sRGB, or linear light with its primaries if they are
/// float.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ColourData {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub icc: Option<Vec<u8>>,
    #[prost(uint32, optional, tag = "2")]
    pub srgb_intent: Option<u32>,
    /// The file's gamma times 100,000.
    #[prost(uint32, optional, tag = "3")]
    pub gama: Option<u32>,
    /// x and y of white, red, green and blue, times 100,000. Empty, or eight numbers.
    #[prost(uint32, repeated, tag = "4")]
    pub chrm: Vec<u32>,
    /// Primaries, transfer function, matrix, full range flag. Empty, or four numbers.
    #[prost(uint32, repeated, tag = "5")]
    pub cicp: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum ImageFormat {
    Unspecified = 0,
    Png = 1,
    Jpeg = 2,
    Tiff = 3,
    Webp = 4,
}

/// Of one sample. Integers have no sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum ImageDepth {
    Unspecified = 0,
    Int8 = 1,
    Int16 = 2,
    Float32 = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum ImageChannels {
    Unspecified = 0,
    Grey = 1,
    GreyAlpha = 2,
    Rgb = 3,
    Rgba = 4,
}
