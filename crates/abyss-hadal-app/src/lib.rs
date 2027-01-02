// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a Hadal app is built on (ADR-062).
//!
//! Hadal keeps the documents' histories, saving, recipes and the crash journal. An app keeps the state of
//! its documents, the handlers of its commands and the host side of its engines. The two know each other
//! only through [`Link`]: Hadal names documents by [`DocId`] and their states by [`Revision`], and never
//! needs to read a state. What it shows of one, the app describes ([`Shown`]).
//!
//! An app implements [`App`], and [`link`] puts the messages around it. What several apps need is Hadal's
//! and comes through here too: image files through [`Images`], and the brush in hand with each stroke
//! ([`LiveStroke`], [`Painter`]).
//!
//! An app is a program of its own ([`program`]) or, for now, linked into `hadal`. [`wire`] has the messages to
//! one that is a program, and both ends of the connection. This crate must not depend on `abyss-hadal-core`,
//! so that an app can leave it.

mod app;
pub mod colour;
mod doc;
mod engine;
mod export;
mod images;
mod link;
pub mod panel;
pub mod program;
mod runner;
pub mod wire;

pub use app::{App, Commands, NewFile, Painter, Selects};
pub use brush_model::commands::Target;
pub use command_registry::{Args, CommandSpec, Invocation, Kind, ParamKind, ParamSpec, Value};
pub use doc::{Choice, Choices, DocId, DocState, LiveStroke, Outline, Revision, Thumbnail, Thumbnails};
pub use engine::{EngineDoc, EngineDocs, EngineHealth, EngineState, Kept, NewPixels, PortEngine};
pub use export::{ExportOptions, ExportTo, ExportType};
pub use gpu_canvas::Pyramid;
pub use images::{FILE_TYPES as IMAGE_FILE_TYPES, Fill, ImageData, Images};
pub use link::{DocAt, EngineInfo, EngineRequest, HoldId, Link, Manifest, ManifestCommand, Synced};
pub use panel::{Panel, Shown};
pub use port_harness::device::{Device, DeviceChoice, DeviceKind, DeviceStatus};
pub use runner::{Peek, link, link_and_peek};
