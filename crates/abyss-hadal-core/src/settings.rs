// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The user's settings: `settings.toml` in the config folder, and the choices made for one run
//! (ADR-051): the device every engine runs on (ADR-049), and whether the window reads pens.
//!
//! ```toml
//! [device]
//! use     = "cpu"   # auto, cpu, or a device's id
//! threads = 4       # optional, for a CPU
//!
//! [pen]
//! use = false       # true if not set
//! ```

use port_harness::device::{Device, DeviceChoice};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// The device setting as the shell has it.
#[derive(Debug, Default)]
pub struct DeviceSetting {
    path: Option<PathBuf>,
    /// What to use when nothing is saved.
    unset: DeviceChoice,
    saved: Option<DeviceChoice>,
    /// For this run only: a choice that was not saved.
    run: Option<DeviceChoice>,
    /// Counts choices, so making the same one again makes the engines try it again.
    generation: u64,
    /// What each port's engine can run on, once asked.
    lists: BTreeMap<&'static str, Result<Vec<Device>, String>>,
}

impl DeviceSetting {
    /// Reads the saved choice. One that cannot be read is reported and left alone on disk.
    pub(crate) fn load(path: Option<PathBuf>, unset: DeviceChoice) -> (DeviceSetting, Option<String>) {
        let mut setting = DeviceSetting { path, unset, ..DeviceSetting::default() };
        let file = setting.path.as_deref().map_or_else(|| Ok(Table::new()), read_file);
        let problem = match file.and_then(|t| saved_choice(&t)) {
            Ok(saved) => {
                setting.saved = saved;
                None
            }
            Err(e) => Some(format!("{e}; using the default device")),
        };
        (setting, problem)
    }

    /// The choice in force: this run's, else the saved one, else the default.
    pub fn choice(&self) -> &DeviceChoice {
        self.run.as_ref().unwrap_or_else(|| self.saved())
    }

    /// The choice in force when a run makes none.
    pub fn saved(&self) -> &DeviceChoice {
        self.saved.as_ref().unwrap_or(&self.unset)
    }

    /// Whether the choice in force ends with this run.
    pub fn for_this_run(&self) -> bool {
        self.run.is_some()
    }

    /// Every device some engine listed, once, as its engine ordered them.
    pub fn devices(&self) -> Vec<&Device> {
        let mut out: Vec<&Device> = vec![];
        for d in self.lists.values().flatten().flatten() {
            if !out.iter().any(|o| o.id == d.id) {
                out.push(d);
            }
        }
        out
    }

    /// The engines that could not list their devices, and why.
    pub fn list_errors(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.lists.iter().filter_map(|(port, l)| Some((*port, l.as_ref().err()?.as_str())))
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn set_list(&mut self, port: &'static str, list: Result<Vec<Device>, String>) {
        self.lists.insert(port, list);
    }

    /// Sets or ends this run's choice, and returns the one it had.
    pub(crate) fn set_run(&mut self, choice: Option<DeviceChoice>) -> Option<DeviceChoice> {
        self.generation += 1;
        std::mem::replace(&mut self.run, choice)
    }

    /// As [`DeviceSetting::set_run`], but the engines only hear of a real change.
    pub(crate) fn swap_run(&mut self, choice: Option<DeviceChoice>) -> Option<DeviceChoice> {
        if self.run == choice { choice } else { self.set_run(choice) }
    }

    /// Writes the choice to the settings file, keeping everything else in it, then uses it.
    pub(crate) fn save(&mut self, choice: DeviceChoice) -> Result<(), String> {
        let path = self.path.clone().ok_or("no settings file: the shell has no config folder")?;
        let mut file = read_file(&path)?;
        let mut device = Table::new();
        device.insert("use".into(), Value::String(choice.id().into()));
        if let Some(n) = choice.threads() {
            device.insert("threads".into(), Value::Integer(n.into()));
        }
        file.insert("device".into(), Value::Table(device));
        write_file(&path, &file)?;
        self.saved = Some(choice);
        self.set_run(None);
        Ok(())
    }
}

/// Whether the window reads pens itself.
#[derive(Debug)]
pub(crate) struct PenSetting {
    path: Option<PathBuf>,
    on: bool,
}

impl PenSetting {
    /// On unless the file says otherwise. One that cannot be read is reported with the device.
    pub(crate) fn load(path: Option<PathBuf>) -> PenSetting {
        let on = path.as_deref().and_then(|p| saved_pen(&read_file(p).ok()?).ok()).unwrap_or(true);
        PenSetting { path, on }
    }

    pub(crate) fn on(&self) -> bool {
        self.on
    }

    /// Without a settings file it holds until the shell closes.
    pub(crate) fn set(&mut self, on: bool) -> Result<(), String> {
        if let Some(path) = &self.path {
            let mut file = read_file(path)?;
            file.insert("pen".into(), Value::Table([("use".to_string(), Value::Boolean(on))].into_iter().collect()));
            write_file(path, &file)?;
        }
        self.on = on;
        Ok(())
    }
}

/// An error names the file. A missing one is empty.
fn read_file(path: &Path) -> Result<Table, String> {
    let file: Table = match std::fs::read_to_string(path) {
        Ok(s) => s.parse().map_err(|e| format!("{}: {e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Table::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let checked = saved_choice(&file).and(saved_pen(&file));
    checked.map(|_| file).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_file(path: &Path, file: &Table) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    atomic_file::write(path, file.to_string().as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

fn saved_pen(file: &Table) -> Result<bool, String> {
    let Some(pen) = file.get("pen") else { return Ok(true) };
    pen.get("use").and_then(Value::as_bool).ok_or_else(|| "[pen] needs `use`, true or false".into())
}

fn saved_choice(file: &Table) -> Result<Option<DeviceChoice>, String> {
    let Some(device) = file.get("device") else { return Ok(None) };
    let id = device.get("use").and_then(Value::as_str).ok_or("[device] needs `use`, a text")?;
    let threads = match device.get("threads") {
        None => None,
        Some(n) => Some(n.as_integer().and_then(|n| u32::try_from(n).ok()).ok_or("[device] `threads` is not a count")?),
    };
    DeviceChoice::parse(id, threads).map(Some).map_err(|e| format!("[device]: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hadal-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("settings.toml")
    }

    #[test]
    fn saving_keeps_what_else_is_in_the_file() {
        let path = at("keep");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[later]\nx = 1\n[device]\nuse = \"cpu\"\nthreads = 3\n").unwrap();
        let (mut s, problem) = DeviceSetting::load(Some(path.clone()), DeviceChoice::Auto);
        assert_eq!((s.choice().id(), s.choice().threads(), problem), ("cpu", Some(3), None));
        s.save(DeviceChoice::Auto).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[later]\nx = 1") && text.contains("use = \"auto\"") && !text.contains("threads"), "{text}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_pen_is_on_until_it_is_switched_off_for_good() {
        let path = at("pen");
        let (mut device, _) = DeviceSetting::load(Some(path.clone()), DeviceChoice::Auto);
        device.save(DeviceChoice::CPU).unwrap();
        let mut pen = PenSetting::load(Some(path.clone()));
        assert!(pen.on());
        pen.set(false).unwrap();
        assert!(!pen.on() && !PenSetting::load(Some(path.clone())).on());
        // Neither setting loses the other's.
        assert_eq!(DeviceSetting::load(Some(path.clone()), DeviceChoice::Auto).0.choice().id(), "cpu");
        device.save(DeviceChoice::Auto).unwrap();
        assert!(!PenSetting::load(Some(path.clone())).on());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());

        let mut unsaved = PenSetting::load(None);
        unsaved.set(false).unwrap();
        assert!(!unsaved.on());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_reported_and_never_overwritten() {
        let path = at("broken");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in
            ["[device", "[device]\n", "device = 1", "[device]\nuse = \"tpu\"", "[device]\nuse = \"cpu\"\nthreads = -1", "[pen]\nuse = 1"]
        {
            std::fs::write(&path, bad).unwrap();
            let (mut s, problem) = DeviceSetting::load(Some(path.clone()), DeviceChoice::Auto);
            assert_eq!(s.choice(), &DeviceChoice::Auto);
            assert!(problem.is_some_and(|p| p.contains("settings.toml")), "{bad}");
            assert!(s.save(DeviceChoice::CPU).is_err());
            let mut pen = PenSetting::load(Some(path.clone()));
            assert!(pen.on() && pen.set(false).is_err() && pen.on(), "{bad}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
