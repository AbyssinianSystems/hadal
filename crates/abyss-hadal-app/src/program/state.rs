// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! How a document came to be in a state: enough for a new process to get there too.

use crate::doc::Revision;
use brush_model::Stroke;
use brush_model::commands::Target;
use command_registry::Args;
use std::path::PathBuf;
use std::sync::Arc;

/// One change of a document.
pub(super) enum Step {
    Open(PathBuf),
    Run(String, Args),
    Paint(Target, Box<Stroke>),
}

/// A state of a document: the change that led to it, after the state before. States share what they have in
/// common, so keeping one costs nothing.
pub(super) struct State {
    /// The one Hadal knows. Each process of the app gives its own.
    pub revision: Revision,
    pub step: Step,
    pub before: Option<Arc<State>>,
}

impl State {
    /// This state and those before it, the last first.
    pub fn back(self: &Arc<State>) -> impl Iterator<Item = &Arc<State>> {
        std::iter::successors(Some(self), |s| s.before.as_ref())
    }

    /// The state called `revision` among this one and those before it.
    pub fn find(self: &Arc<State>, revision: Revision) -> Option<Arc<State>> {
        self.back().find(|s| s.revision == revision).cloned()
    }
}

impl Drop for State {
    /// Without this, a long history would drop each state inside the drop of the next.
    fn drop(&mut self) {
        let mut before = self.before.take();
        while let Some(mut state) = before.and_then(Arc::into_inner) {
            before = state.before.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_history_can_be_dropped() {
        let mut now = Arc::new(State { revision: Revision(0), step: Step::Open("x".into()), before: None });
        for n in 1..300_000 {
            now = Arc::new(State { revision: Revision(n), step: Step::Open("x".into()), before: Some(now) });
        }
        let shared = now.find(Revision(299_990)).unwrap();
        drop(now);
        assert_eq!(shared.back().count(), 299_991);
    }
}
