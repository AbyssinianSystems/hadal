// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hadal shell core.
//!
//! Everything the shell does goes through [`Shell::run`] with a command [`Invocation`]: the GUI,
//! shortcuts, menus, the palette and headless command files all call it. This crate has no UI
//! toolkit dependency, so the headless path never touches a window system.
//!
//! Apps link in through [`App`] (ADR-003): each registers commands under its own id prefix,
//! opens its own file types with its own [`DocState`], and supplies a [`PortEngine`] per port it
//! uses. Every command, the shell's and every app's, runs through one path with one handler
//! context, [`Context`]. This crate knows no app and no port.

mod app;
mod commands;
mod context;
mod docs;
pub mod frames;
pub mod ipc;
mod jobs;
mod journal;
mod painting;
pub mod paths;
pub mod queue;
pub mod recipe;
mod remora;
pub mod reply;
mod saved;
mod saving;
pub mod schema;
mod settings;
mod shell;
pub mod steps;
mod ui;

pub use abyss_hadal_remora::{Asset, Listing, MAX_RATING};
pub use app::{
    App, AppCommands, EngineDocs, EngineHealth, EngineState, ImageOpener, Kept, OpenedImage, PortEngine, SHELL_DOCS, SHELL_GROUPS,
    SHELL_SET, SHELL_SET_VERSION,
};
pub use command_registry::{
    Args, CommandError, CommandSet, CommandSpec, Effect, Invocation, Kind, ParamKind, ParamSpec, Pins, Registry, SetInfo, Value,
};
pub use context::Context;
pub use docs::{DocId, DocState, Document, Documents, Image, Thumbnail, Thumbnails, Zoom};
pub use gpu_canvas::{Pyramid, View};
pub use jobs::{Done, EngineDoc, Job};
pub use journal::Recovery;
pub use painting::{LiveStroke, Painter, Tool};
pub use port_harness::device::{Device, DeviceChoice, DeviceKind, DeviceStatus};
pub use remora::{Browser, Filter};
pub use settings::DeviceSetting;
pub use shell::{Config, EngineStatus, Shell};
pub use ui::{Choice, Choices, DEVICES, GROUPS, PANELS, RECOVERIES, default_layout, panel_title};
