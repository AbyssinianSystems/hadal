// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a request to a headless shell did, one result per command, as `hadal serve` sends it: one
//! JSON object (ADR-027). Readers ignore fields they do not know, so a field can be added without
//! a new protocol version ([`crate::ipc::PROTOCOL_VERSION`]).

use serde::{Deserialize, Serialize};

/// The answer to one request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    /// Every command ran and succeeded.
    pub ok: bool,
    /// One per command that ran, in order. After a failure the last one is the command that failed.
    #[serde(default)]
    pub results: Vec<CommandResult>,
    /// Why the request as a whole failed: which command stopped it, or that the text does not parse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What one command did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandResult {
    /// The command's id, `domain.verb`.
    pub command: String,
    pub version: u32,
    pub ok: bool,
    /// The status line, or the error.
    pub message: String,
    /// The active document's id after the command: the one `file.open` opened, for example.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<u64>,
    /// The file the command exported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported: Option<Exported>,
}

/// An exported file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exported {
    pub path: String,
    pub bytes: u64,
    /// The port whose engine wrote it.
    pub port: String,
    /// That engine: adapter and engine with versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

impl Reply {
    /// The answer to a request none of whose commands ran.
    pub fn refused(why: String) -> Reply {
        Reply { ok: false, results: vec![], error: Some(why) }
    }

    /// The reply for people, as `hadal run` prints it: one line per command, then the error.
    pub fn lines(&self) -> Vec<String> {
        let line = |r: &CommandResult| format!("{} {} v{}: {}", if r.ok { "ok  " } else { "FAIL" }, r.command, r.version, r.message);
        self.results.iter().map(line).chain(self.error.clone()).collect()
    }

    /// One line of JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a reply has only string keys")
    }

    pub fn parse(json: &str) -> Result<Reply, String> {
        serde_json::from_str(json).map_err(|e| format!("the reply is not valid: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_one_line_and_round_trips() {
        let exported = Exported { path: "out/a.hstb".into(), bytes: 12, port: "stub".into(), engine: Some("stub 1".into()) };
        let result = |ok, message: &str| CommandResult {
            command: "file.export".into(),
            version: 1,
            ok,
            message: message.into(),
            doc: Some(3),
            exported: ok.then(|| exported.clone()),
        };
        let r = Reply {
            ok: false,
            results: vec![result(true, "Exported"), result(false, "no\nroom")],
            error: Some("command 2 of 2 failed".into()),
        };
        let json = r.to_json();
        assert!(!json.contains('\n'), "{json}");
        assert_eq!(Reply::parse(&json).unwrap(), r);
        assert_eq!(r.lines(), ["ok   file.export v1: Exported", "FAIL file.export v1: no\nroom", "command 2 of 2 failed"]);
    }

    #[test]
    fn unknown_fields_are_ignored_and_missing_ones_are_not() {
        let r =
            Reply::parse(r#"{"ok":true,"later":1,"results":[{"command":"a.b","version":1,"ok":true,"message":"","later":[]}]}"#).unwrap();
        assert_eq!((r.ok, r.results[0].doc), (true, None));
        assert!(Reply::parse(r#"{"results":[]}"#).is_err());
        assert!(Reply::parse("ok").is_err());
    }
}
