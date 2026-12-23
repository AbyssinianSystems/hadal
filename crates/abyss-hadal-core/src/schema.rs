// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a `hadal` build is and can do, as `hadal commands --json` prints it (ADR-028): its build
//! id, its apps and their ports, the engines behind them and every command with its parameters.
//! Tide reads it for its cache keys; other programs can check or generate command files from it.
//! Readers ignore fields they do not know.

use crate::{ParamKind, Shell};
use command_registry::Value;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Schema {
    /// The IPC protocol version the build speaks ([`crate::ipc::PROTOCOL_VERSION`]).
    pub ipc: u32,
    /// The build id, as in the IPC handshake.
    pub build: String,
    pub apps: Vec<AppSchema>,
    /// What serves each port. Empty unless asked for: only a started engine can say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub engines: Vec<EngineSchema>,
    /// The command sets, with the versions a file may pin (ADR-007).
    pub sets: Vec<SetSchema>,
    pub commands: Vec<CommandSchema>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSchema {
    pub id: String,
    /// The file extensions it opens, lowercase, without the dot.
    pub file_types: Vec<String>,
    /// The ports it uses, by name.
    pub ports: Vec<String>,
}

/// One port's engine: its version, or why it could not say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineSchema {
    pub port: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The device it runs on under the user's setting, and its driver: another one may give
    /// slightly different pixels (ADR-048). Absent if the engine has no choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetSchema {
    pub name: String,
    /// The current version, which `commands` describes.
    pub version: u32,
    /// The oldest version a file may still pin.
    pub oldest: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandSchema {
    pub id: String,
    /// The command set it is in.
    pub set: String,
    pub title: String,
    /// What it does, where the title does not say enough.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// The top-level menu it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<String>,
    /// Its shortcut, with `Mod` for Ctrl (Cmd on macOS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    /// It acts on the active document, so one must be open.
    pub needs_document: bool,
    pub params: Vec<ParamSchema>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParamSchema {
    pub name: String,
    /// `bool`, `int`, `float`, `text`, `color` or `path`.
    pub kind: String,
    /// Absent: the parameter is required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<Value>,
    pub help: String,
}

impl Schema {
    /// Describes `shell`, a build called `build`. `engines` starts every engine to ask its version.
    pub fn of(shell: &Shell, build: &str, engines: bool) -> Schema {
        let strings = |l: &[&'static str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let apps = shell.file_types().into_iter().zip(shell.app_ports());
        let versions = if engines { shell.engine_versions() } else { vec![] };
        let statuses = shell.engines();
        let device = |port: &str| {
            let d = &statuses.iter().find(|e| e.port == port)?.health.device.as_ref()?.device;
            Some(format!("{} {}", d.id, d.driver).trim_end().to_string())
        };
        Schema {
            ipc: crate::ipc::PROTOCOL_VERSION,
            build: build.to_string(),
            apps: apps.map(|((id, t), (_, p))| AppSchema { id: id.into(), file_types: strings(t), ports: strings(p) }).collect(),
            engines: versions
                .into_iter()
                .map(|(port, v)| {
                    let (version, error) = match v {
                        Ok(v) => (Some(v), None),
                        Err(e) => (None, Some(e)),
                    };
                    EngineSchema { port: port.into(), version, device: device(port), error }
                })
                .collect(),
            sets: shell.registry().sets().map(|s| SetSchema { name: s.name.into(), version: s.version, oldest: s.oldest }).collect(),
            commands: shell
                .registry()
                .specs()
                .map(|s| CommandSchema {
                    id: s.id.into(),
                    set: shell.registry().set_of(s.id).map(|s| s.name.to_string()).unwrap_or_default(),
                    title: s.title.into(),
                    help: (!s.help.is_empty()).then(|| s.help.into()),
                    menu: s.menu.map(Into::into),
                    shortcut: s.shortcut.as_ref().map(ToString::to_string),
                    needs_document: s.needs_document,
                    params: s
                        .params
                        .iter()
                        .map(|p| {
                            let (min, max) = match p.kind {
                                ParamKind::Int { min, max } => (min.map(Value::Int), max.map(Value::Int)),
                                ParamKind::Float { min, max } => (min.map(Value::Float), max.map(Value::Float)),
                                _ => (None, None),
                            };
                            ParamSchema {
                                name: p.name.into(),
                                kind: p.kind.name().into(),
                                default: p.default.clone(),
                                min,
                                max,
                                help: p.help.into(),
                            }
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a schema has only string keys")
    }

    pub fn parse(json: &str) -> Result<Schema, String> {
        serde_json::from_str(json).map_err(|e| e.to_string())
    }
}
