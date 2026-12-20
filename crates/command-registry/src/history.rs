// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Undo and redo through commands. Redo runs the recorded invocation again rather than keeping
//! state, so history holds commands, not snapshots.

use crate::{CommandError, CommandSpec, Invocation, Kind, Registry, Undo};

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub invocation: Invocation,
    pub title: String,
}

pub struct History<C> {
    done: Vec<(HistoryEntry, Undo<C>)>,
    undone: Vec<HistoryEntry>,
    /// What changed since [`History::mark`], oldest first, so [`History::rollback`] can take it back.
    journal: Vec<Step>,
}

/// One change to a history.
enum Step {
    /// An edit ran; it cleared these undone entries (in stack order).
    Ran(Vec<HistoryEntry>),
    Undid,
    Redid,
}

impl<C> Default for History<C> {
    fn default() -> Self {
        History { done: vec![], undone: vec![], journal: vec![] }
    }
}

impl<C> History<C> {
    /// Runs a command and records it if it is an edit. A new edit clears the redo list.
    pub fn execute<'r>(&mut self, reg: &'r Registry<C>, ctx: &mut C, inv: &Invocation) -> Result<&'r CommandSpec, CommandError> {
        let ex = reg.execute(ctx, inv)?;
        if let Some(undo) = ex.undo {
            debug_assert_eq!(ex.spec.kind, Kind::Edit);
            self.journal.push(Step::Ran(std::mem::take(&mut self.undone)));
            self.done.push((HistoryEntry { invocation: ex.invocation, title: ex.spec.title.into() }, undo));
        }
        Ok(ex.spec)
    }

    pub fn undo(&mut self, ctx: &mut C) -> Result<HistoryEntry, CommandError> {
        let (entry, undo) = self.done.pop().ok_or(CommandError::Nothing("undo"))?;
        undo(ctx);
        self.undone.push(entry.clone());
        self.journal.push(Step::Undid);
        Ok(entry)
    }

    pub fn redo(&mut self, reg: &Registry<C>, ctx: &mut C) -> Result<HistoryEntry, CommandError> {
        let entry = self.undone.pop().ok_or(CommandError::Nothing("redo"))?;
        match reg.execute(ctx, &entry.invocation) {
            Ok(ex) => {
                let undo = ex.undo.expect("recorded entries are edits");
                self.done.push((entry.clone(), undo));
                self.journal.push(Step::Redid);
                Ok(entry)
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

    /// Takes back everything since the last [`History::mark`], newest first: edits are undone
    /// and leave no trace (the redo list they cleared comes back), an undo is run again, a redo
    /// is undone. The history then reads as it did at the mark. Fails only if running an undone
    /// edit again fails; the steps before that one are then still in place.
    pub fn rollback(&mut self, reg: &Registry<C>, ctx: &mut C) -> Result<(), CommandError> {
        while let Some(step) = self.journal.pop() {
            match step {
                Step::Ran(cleared) => {
                    let (_, undo) = self.done.pop().expect("a journalled edit is in the done list");
                    undo(ctx);
                    self.undone = cleared;
                }
                Step::Undid => {
                    let entry = self.undone.pop().expect("a journalled undo left its entry");
                    match reg.execute(ctx, &entry.invocation) {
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
        self.done.iter().map(|(e, _)| e)
    }

    /// Undone edits in the order redo would apply them.
    pub fn undone(&self) -> impl DoubleEndedIterator<Item = &HistoryEntry> {
        self.undone.iter().rev()
    }

    /// The applied edits as invocations: the recipe.
    pub fn applied(&self) -> Vec<Invocation> {
        self.done().map(|e| e.invocation.clone()).collect()
    }
}
