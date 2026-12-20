// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hadal shell core.
//!
//! Everything the shell does goes through [`Shell::run`] with a command [`Invocation`]: the GUI,
//! shortcuts, menus, the palette and headless command files all call it. This crate has no UI
//! toolkit dependency, so the headless path never touches a window system.
//!
//! The document here is the shell 0.1 stub: an opened file plus the stub port's desired state
//! (`invert`, `tint`). Stub files (`.hstb`) get their pixels from the stub adapter, out of
//! process, kept in step by `engine::Engine::sync` after every command.

mod commands;
mod engine;
mod image_io;
pub mod ipc;
pub mod recipe;
mod shell;
mod workspace;

pub use command_registry::{CommandError, CommandSpec, Invocation, Kind, ParamKind, Value};
pub use engine::{EngineLaunch, STUB_EXT};
pub use gpu_canvas::View;
pub use shell::{Config, Shell};
pub use workspace::{
    Choice, DocId, Document, GROUPS, Image, Load, Loaded, PANELS, StubState, Workspace, Zoom, default_layout, panel_title,
};
