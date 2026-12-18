// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hadal shell core.
//!
//! Everything the shell does goes through [`Shell::run`] with a command [`Invocation`]: the GUI,
//! shortcuts, menus, the palette and headless command files all call it. This crate has no UI
//! toolkit dependency, so the headless path never touches a window system.
//!
//! The document here is the shell 0.1 stub: an opened file plus the stub port's desired state
//! (`invert`, `tint`). Pixels arrive with the port harness and stub adapter.

mod commands;
mod image_io;
pub mod recipe;
mod shell;
mod workspace;

pub use command_registry::{CommandError, CommandSpec, Invocation, Kind, ParamKind, Value};
pub use gpu_canvas::View;
pub use shell::{Config, Shell};
pub use workspace::{DocId, Document, Image, StubState, Workspace, Zoom, default_layout};
