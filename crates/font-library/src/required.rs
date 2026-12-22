// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fonts a project needs, as text:
//!
//! ```toml
//! format = 1
//!
//! [[font]]
//! family = "Inter"
//! weight = 600        # default 400
//! style = "italic"    # default normal
//! width = "condensed" # default normal
//! ```

use crate::{Embedding, Index, Missing, Request};
use serde::Deserialize;
use std::fmt;

const FORMAT: u32 = 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: u32,
    #[serde(default)]
    font: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    family: String,
    weight: Option<u16>,
    style: Option<String>,
    width: Option<String>,
}

/// A list of required fonts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Required(pub Vec<Request>);

/// Why a required font cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    Missing(Missing),
    /// Found, but it does not declare that an export may embed it.
    NotEmbeddable(Request, Embedding),
    Unreadable(Request, String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::Missing(m) => m.fmt(f),
            Problem::NotEmbeddable(r, e) => write!(f, "{r}: not embeddable, the font declares: {e}"),
            Problem::Unreadable(r, why) => write!(f, "{r}: {why}"),
        }
    }
}

impl Required {
    pub fn parse(text: &str) -> Result<Required, String> {
        let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
        if file.format != FORMAT {
            return Err(format!("format {} is not supported; this build reads format {FORMAT}", file.format));
        }
        if file.font.is_empty() {
            return Err("no [[font]] entries".into());
        }
        let request = |e: Entry| -> Result<Request, String> {
            let at = |why| format!("font `{}`: {why}", e.family);
            Ok(Request {
                weight: e.weight.unwrap_or(400),
                style: e.style.as_deref().map(str::parse).transpose().map_err(at)?.unwrap_or_default(),
                width: e.width.as_deref().map(str::parse).transpose().map_err(at)?.unwrap_or_default(),
                family: e.family,
            })
        };
        file.font.into_iter().map(request).collect::<Result<_, _>>().map(Required)
    }

    /// Every problem, in list order. Empty: all fonts are there and may be embedded.
    pub fn check(&self, index: &Index) -> Vec<Problem> {
        let problem = |r: &Request| match index.find(r) {
            Err(m) => Some(Problem::Missing(m)),
            Ok(m) => match m.face.details() {
                Err(why) => Some(Problem::Unreadable(r.clone(), why)),
                Ok(d) if !d.embedding.allows_export() => Some(Problem::NotEmbeddable(r.clone(), d.embedding)),
                Ok(_) => None,
            },
        };
        self.0.iter().filter_map(problem).collect()
    }
}
