// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Undo and redo through commands. Redo runs the recorded invocation again rather than keeping
//! state, so history holds commands, not snapshots.

use crate::{CommandError, CommandSpec, Invocation, Kind, Registry, Undo};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub invocation: Invocation,
    pub title: String,
}

/// One change to a history, for a log that can repeat it on another copy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// An edit ran, as validated. It cleared the redo list.
    Ran(Invocation),
    Undid,
    Redid,
}

/// An entry with its number, which no other entry of the same history ever has.
type Numbered = (u64, HistoryEntry);

pub struct History<C> {
    done: Vec<(Numbered, Undo<C>)>,
    undone: Vec<Numbered>,
    /// The last number given to an entry.
    last: u64,
    /// What changed since [`History::mark`], oldest first, so [`History::rollback`] can take it back.
    journal: Vec<Step>,
}

/// One change to a history, with what taking it back needs.
enum Step {
    /// An edit ran; it cleared these undone entries (in stack order).
    Ran(Invocation, Vec<Numbered>),
    Undid,
    Redid,
}

impl<C> Default for History<C> {
    fn default() -> Self {
        History { done: vec![], undone: vec![], last: 0, journal: vec![] }
    }
}

impl<C> History<C> {
    /// Runs a command and records it if it is an edit. A new edit clears the redo list.
    pub fn execute<'r>(&mut self, reg: &'r Registry<C>, ctx: &mut C, inv: &Invocation) -> Result<&'r CommandSpec, CommandError> {
        let ex = reg.execute(ctx, inv)?;
        if let Some(undo) = ex.undo {
            debug_assert_eq!(ex.spec.kind, Kind::Edit);
            self.journal.push(Step::Ran(ex.invocation.clone(), std::mem::take(&mut self.undone)));
            let entry = self.number(ex.spec, ex.invocation);
            self.done.push((entry, undo));
        }
        Ok(ex.spec)
    }

    fn number(&mut self, spec: &CommandSpec, invocation: Invocation) -> Numbered {
        self.last += 1;
        (self.last, HistoryEntry { invocation, title: spec.title.into() })
    }

    /// Rebuilds a history from its saved edits, on a context in the state they started from: runs
    /// `done` (oldest first), then lists `undone` (in redo order) without running them. The result
    /// has nothing to roll back. On an error `ctx` holds the edits before the one that failed.
    pub fn restore(reg: &Registry<C>, ctx: &mut C, done: &[Invocation], undone: &[Invocation]) -> Result<Self, CommandError> {
        let mut h = Self::default();
        for inv in done {
            h.execute(reg, ctx, inv)?;
        }
        for inv in undone.iter().rev() {
            let (spec, args) = reg.validate(inv)?;
            let entry = h.number(spec, Invocation { id: inv.id.clone(), args: args.into_map() });
            h.undone.push(entry);
        }
        h.mark();
        Ok(h)
    }

    /// Names the applied edits: equal for the same edits of this history, reached by any path of
    /// undo and redo, and different for any others. 0 is no edits.
    pub fn position(&self) -> u64 {
        self.done.last().map_or(0, |((n, _), _)| *n)
    }

    pub fn undo(&mut self, ctx: &mut C) -> Result<HistoryEntry, CommandError> {
        let (entry, undo) = self.done.pop().ok_or(CommandError::Nothing("undo"))?;
        undo(ctx);
        self.undone.push(entry.clone());
        self.journal.push(Step::Undid);
        Ok(entry.1)
    }

    pub fn redo(&mut self, reg: &Registry<C>, ctx: &mut C) -> Result<HistoryEntry, CommandError> {
        let entry = self.undone.pop().ok_or(CommandError::Nothing("redo"))?;
        match reg.execute(ctx, &entry.1.invocation) {
            Ok(ex) => {
                let undo = ex.undo.expect("recorded entries are edits");
                self.done.push((entry.clone(), undo));
                self.journal.push(Step::Redid);
                Ok(entry.1)
            }
            Err(e) => {
                self.undone.push(entry);
                Err(e)
            }
        }
    }

    /// Starts a unit of work: [`History::rollback`] takes back what happens from here on.
    pub fn mark(&mut self) {
        self.journal.clear();
    }

    /// Whether anything changed since the last [`History::mark`].
    pub fn changed(&self) -> bool {
        !self.journal.is_empty()
    }

    /// What changed since the last [`History::mark`], oldest first.
    pub fn changes(&self) -> Vec<Change> {
        let change = |s: &Step| match s {
            Step::Ran(inv, _) => Change::Ran(inv.clone()),
            Step::Undid => Change::Undid,
            Step::Redid => Change::Redid,
        };
        self.journal.iter().map(change).collect()
    }

    /// Takes back everything since the last [`History::mark`], newest first: edits are undone
    /// and leave no trace (the redo list they cleared comes back), an undo is run again, a redo
    /// is undone. The history then reads as it did at the mark. Fails only if running an undone
    /// edit again fails; the steps before that one are then still in place.
    pub fn rollback(&mut self, reg: &Registry<C>, ctx: &mut C) -> Result<(), CommandError> {
        while let Some(step) = self.journal.pop() {
            match step {
                Step::Ran(_, cleared) => {
                    let (_, undo) = self.done.pop().expect("a journalled edit is in the done list");
                    undo(ctx);
                    self.undone = cleared;
                }
                Step::Undid => {
                    let entry = self.undone.pop().expect("a journalled undo left its entry");
                    match reg.execute(ctx, &entry.1.invocation) {
                        Ok(ex) => self.done.push((entry, ex.undo.expect("recorded entries are edits"))),
                        Err(e) => {
                            self.undone.push(entry);
                            self.journal.push(Step::Undid);
                            return Err(e);
                        }
                    }
                }
                Step::Redid => {
                    let (entry, undo) = self.done.pop().expect("a journalled redo is in the done list");
                    undo(ctx);
                    self.undone.push(entry);
                }
            }
        }
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// Applied edits, oldest first.
    pub fn done(&self) -> impl DoubleEndedIterator<Item = &HistoryEntry> {
        self.done.iter().map(|((_, e), _)| e)
    }

    /// Undone edits in the order redo would apply them.
    pub fn undone(&self) -> impl DoubleEndedIterator<Item = &HistoryEntry> {
        self.undone.iter().rev().map(|(_, e)| e)
    }

    /// The applied edits as invocations: the recipe.
    pub fn applied(&self) -> Vec<Invocation> {
        self.done().map(|e| e.invocation.clone()).collect()
    }
}
