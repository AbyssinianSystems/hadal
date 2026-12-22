// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Command sets: the commands one owner registers, under one version, with the steps that bring
//! commands written for an older version up to the current one.

use crate::{Args, Check, CommandError, CommandSpec, Effect, Handler, Invocation, Registry};
use std::collections::BTreeMap;

/// The version of each command set a file was written for, by set name.
pub type Pins = BTreeMap<String, u32>;

type Upgrade = Box<dyn Fn(Invocation) -> Result<Invocation, String> + Send + Sync>;

/// A command set's name and the versions a file may pin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetInfo {
    pub name: &'static str,
    /// The current version, which every registered command has.
    pub version: u32,
    /// The oldest version the upgrade steps still read.
    pub oldest: u32,
}

pub(crate) struct Set {
    info: SetInfo,
    /// By the version a step leaves and the command id at that version.
    steps: BTreeMap<(u32, &'static str), Upgrade>,
}

/// Registers one owner's commands and upgrade steps. From [`Registry::command_set`].
pub struct CommandSet<'r, C> {
    registry: &'r mut Registry<C>,
    set: usize,
}

impl<C> CommandSet<'_, C> {
    /// Panics on a duplicate id or shortcut: both are bugs in the code that registers them.
    pub fn register(&mut self, spec: CommandSpec, handler: impl Fn(&mut C, &Args) -> Result<Effect<C>, String> + Send + Sync + 'static) {
        self.add(spec, None, Box::new(handler));
    }

    /// As [`CommandSet::register`], for a command that can only run when `check` passes. The
    /// check sees the context alone, never the arguments, so it can answer before a dialog asks
    /// for them.
    pub fn register_when(
        &mut self,
        spec: CommandSpec,
        check: impl Fn(&C) -> Result<(), CommandError> + Send + Sync + 'static,
        handler: impl Fn(&mut C, &Args) -> Result<Effect<C>, String> + Send + Sync + 'static,
    ) {
        self.add(spec, Some(Box::new(check)), Box::new(handler));
    }

    fn add(&mut self, spec: CommandSpec, check: Option<Check<C>>, handler: Handler<C>) {
        self.registry.add(self.set, spec, check, handler);
    }

    /// Registers the step that takes command `id`, as version `from` had it, to version
    /// `from + 1`. It may rename the command within the set, rewrite, add or drop arguments, or
    /// fail with the reason the command has no replacement. Commands without a step pass
    /// unchanged. A default that changes needs a step too: files may leave the argument out.
    ///
    /// Panics if `from` is not an older version the set reads, or already has a step for `id`.
    pub fn upgrade(
        &mut self,
        from: u32,
        id: &'static str,
        step: impl Fn(Invocation) -> Result<Invocation, String> + Send + Sync + 'static,
    ) {
        let Set { info, steps } = &mut self.registry.sets[self.set];
        assert!(
            (info.oldest..info.version).contains(&from),
            "`{id}`: no upgrade from version {from}: `{}` is at {} and reads from {}",
            info.name,
            info.version,
            info.oldest
        );
        assert!(steps.insert((from, id), Box::new(step)).is_none(), "two upgrades of `{id}` from version {from}");
    }

    /// Refuses files pinned below `version`. Without this, every version from 1 is read. Call it
    /// before [`CommandSet::upgrade`].
    pub fn oldest(&mut self, version: u32) {
        let Set { info, steps } = &mut self.registry.sets[self.set];
        assert!((1..=info.version).contains(&version), "`{}` has no version {version}", info.name);
        assert!(steps.is_empty(), "`{}`: set the oldest version before its upgrades", info.name);
        info.oldest = version;
    }
}

impl<C> Registry<C> {
    /// Adds the command set `name` at `version` and returns it, to register its commands. Panics
    /// on a duplicate name or version 0.
    pub fn command_set(&mut self, name: &'static str, version: u32) -> CommandSet<'_, C> {
        assert!(self.sets().all(|s| s.name != name), "duplicate command set `{name}`");
        assert!(version > 0, "command set `{name}`: versions start at 1");
        self.sets.push(Set { info: SetInfo { name, version, oldest: 1 }, steps: BTreeMap::new() });
        let set = self.sets.len() - 1;
        CommandSet { registry: self, set }
    }

    pub fn sets(&self) -> impl Iterator<Item = &SetInfo> {
        self.sets.iter().map(|s| &s.info)
    }

    /// The set that owns `id`: a registered command, or one an older version had.
    fn owner(&self, id: &str) -> Option<&Set> {
        match self.entry(id) {
            Some(e) => self.sets.get(e.set),
            None => self.sets.iter().find(|s| s.steps.keys().any(|(_, old)| *old == id)),
        }
    }

    /// The set command `id` is in, or was in at an older version.
    pub fn set_of(&self, id: &str) -> Option<&SetInfo> {
        self.owner(id).map(|s| &s.info)
    }

    /// Pins for a file that holds `commands` as they are now: each set they use, at its current
    /// version.
    pub fn pins_for(&self, commands: &[Invocation]) -> Pins {
        commands.iter().filter_map(|c| self.set_of(&c.id)).map(|s| (s.name.to_string(), s.version)).collect()
    }

    /// Everything wrong with a file's pins: sets this build does not have, versions it does not
    /// read, and sets `commands` uses without a pin (once per set).
    pub fn check_pins(&self, pins: &Pins, commands: &[Invocation]) -> Vec<CommandError> {
        let mut out = vec![];
        for (name, &found) in pins {
            match self.sets().find(|s| s.name == name) {
                None => out.push(CommandError::UnknownSet(name.clone())),
                Some(s) => out.extend(readable(s, found).err()),
            }
        }
        let mut missing = vec![];
        for c in commands {
            if let Some(s) = self.set_of(&c.id)
                && !pins.contains_key(s.name)
                && !missing.contains(&s.name)
            {
                missing.push(s.name);
                out.push(CommandError::Unpinned { id: c.id.clone(), set: s.name, current: s.version });
            }
        }
        out
    }

    /// `inv`, written for the version `pins` gives its set, as the current version has it. Does
    /// not check arguments: [`Registry::validate`] does, on the result. A command no set knows
    /// passes unchanged, for `validate` to refuse.
    pub fn upgrade(&self, pins: &Pins, inv: &Invocation) -> Result<Invocation, CommandError> {
        let Some(set) = self.owner(&inv.id) else { return Ok(inv.clone()) };
        let info = &set.info;
        let Some(&pin) = pins.get(info.name) else {
            return Err(CommandError::Unpinned { id: inv.id.clone(), set: info.name, current: info.version });
        };
        readable(info, pin)?;
        let mut out = inv.clone();
        for from in pin..info.version {
            let id = out.id.clone();
            let Some(step) = set.steps.get(&(from, id.as_str())) else { continue };
            let failed = |reason| CommandError::Upgrade { id: inv.id.clone(), set: info.name, from, reason };
            out = step(out).map_err(failed)?;
            if self.set_of(&out.id) != Some(info) {
                return Err(failed(format!("bug: it became `{}`, which is not in the set", out.id)));
            }
        }
        Ok(out)
    }
}

fn readable(set: &SetInfo, found: u32) -> Result<(), CommandError> {
    if (set.oldest..=set.version).contains(&found) {
        return Ok(());
    }
    Err(CommandError::SetVersion { set: set.name, found, oldest: set.oldest, current: set.version })
}
