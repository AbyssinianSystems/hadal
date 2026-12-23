// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! One device setting for every app (ADR-049): the stub app, and an app on the raster port with
//! that port's fake engine. Both engines have a CPU and a pretend GPU with the same ids.

use abyss_hadal_adapter_stub::StubEngine as StubAdapter;
use abyss_hadal_core::{
    App, AppCommands, Config, Device, DeviceChoice, DocId, DocState, EngineDocs, EngineHealth, EngineState, Invocation, PortEngine, Shell,
    Value,
};
use abyss_hadal_port_raster::{RasterClient, RasterPort};
use abyss_hadal_port_raster_conformance::fake::FakeEngine;
use abyss_hadal_port_stub::Stub;
use abyss_hadal_stub::{EngineLaunch, StubApp};
use port_harness::PortDescriptor;
use port_harness::adapter::Handler;
use port_harness::runtime::SharedRuntime;
use port_harness::supervisor::Launch;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const GPU: &str = "gpu:0000:0000:0";

#[derive(Debug, Default)]
struct RasterEngine {
    running: Option<Running>,
    choice: DeviceChoice,
    told: bool,
}

struct Running {
    rt: SharedRuntime,
    client: RasterClient,
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Running")
    }
}

impl RasterEngine {
    fn running(&mut self) -> Result<&Running, String> {
        if self.running.is_none() {
            let rt = SharedRuntime::get().map_err(|e| e.to_string())?;
            let launch = Launch::InProcess(Arc::new(|| Box::new(FakeEngine::new(None, false)) as Box<dyn Handler<RasterPort>>));
            let client = rt.block_on(RasterClient::start(launch)).map_err(|e| e.to_string())?;
            self.running = Some(Running { rt, client });
            self.told = false;
        }
        let r = self.running.as_ref().unwrap();
        if !self.told {
            r.rt.block_on(r.client.follow_device(&self.choice)).map_err(|e| e.to_string())?;
            self.told = true;
        }
        Ok(r)
    }
}

impl PortEngine for RasterEngine {
    fn port(&self) -> &'static str {
        RasterPort::NAME
    }

    fn sync(&mut self, _: &mut EngineDocs) -> Result<(), String> {
        if self.running.is_some() { self.running().map(drop) } else { Ok(()) }
    }

    fn export(&mut self, _: DocId, _: &Path) -> Result<u64, String> {
        Err("not in this test".into())
    }

    fn has_devices(&self) -> bool {
        true
    }

    fn set_device(&mut self, choice: &DeviceChoice) {
        (self.choice, self.told) = (choice.clone(), false);
    }

    fn devices(&mut self) -> Result<Vec<Device>, String> {
        let r = self.running()?;
        r.rt.block_on(r.client.devices()).map_err(|e| e.to_string())
    }

    fn health(&self) -> EngineHealth {
        let state = if self.running.is_some() { EngineState::Up } else { EngineState::NotStarted };
        EngineHealth { state, device: self.running.as_ref().and_then(|r| r.client.device()), ..EngineHealth::default() }
    }
}

struct RasterApp;

impl App for RasterApp {
    fn id(&self) -> &'static str {
        "layers"
    }
    fn commands(&self, _: &mut AppCommands<'_>) {}
    fn file_types(&self) -> &'static [&'static str] {
        &[]
    }
    fn new_doc(&self, _: &Path) -> Box<dyn DocState> {
        Box::new(())
    }
    fn engines(&mut self) -> Vec<Box<dyn PortEngine>> {
        vec![Box::new(RasterEngine::default())]
    }
}

fn shell(config: Config) -> (Shell, Option<String>) {
    let stub = EngineLaunch::Custom(Arc::new(|| {
        Launch::InProcess(Arc::new(|| Box::new(StubAdapter::new(true, None).with_pretend_gpu()) as Box<dyn Handler<Stub>>))
    }));
    Shell::new(config, vec![Box::new(StubApp::new(stub)), Box::new(RasterApp)])
}

fn settings(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hadal-two-ports-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("settings.toml")
}

fn use_device(id: &str, save: bool) -> Invocation {
    Invocation::new("device.use").arg("device", Value::Text(id.into())).arg("save", Value::Bool(save))
}

/// The device each engine runs on, and why it is not the chosen one.
fn on(s: &Shell) -> Vec<(&'static str, String, Option<String>)> {
    let status = |e: abyss_hadal_core::EngineStatus| e.health.device.map(|d| (e.port, d.device.id, d.fell_back));
    s.engines().into_iter().filter_map(status).collect()
}

fn both(id: &str) -> Vec<(&'static str, String, Option<String>)> {
    vec![("raster", id.into(), None), ("stub", id.into(), None)]
}

/// As the GUI runs a command: submitted, with the slow part done elsewhere.
fn gui(s: &mut Shell, inv: &Invocation) {
    let (r, mut jobs) = s.submit(inv);
    r.unwrap();
    while let Some(j) = jobs.pop() {
        let (r, more) = s.finish(j.run());
        r.unwrap();
        jobs.extend(more);
    }
}

#[test]
fn both_engines_follow_one_setting_headless() {
    let (mut s, _) = shell(Config::default());
    // One list: the ids agree, so a device is named once.
    let list = s.run(&Invocation::new("device.list")).unwrap();
    assert_eq!((list.matches("cpu:0").count(), list.matches(GPU).count()), (1, 1), "{list}");
    assert_eq!(on(&s), both("cpu:0"), "a headless run starts on the CPU");

    let said = s.run(&use_device(GPU, false)).unwrap();
    assert_eq!(on(&s), both(GPU));
    assert!(said.starts_with(&format!("Device: {GPU} (this run); raster on ")) && said.contains("; stub on "), "{said}");
    s.run(&use_device("saved", false)).unwrap();
    assert_eq!(on(&s), both("cpu:0"));

    // A file's choice ends with the file.
    let path = settings("file").with_file_name("gpu.hcl");
    std::fs::write(&path, "hadal {\n  required_commands {\n    hadal = 2\n  }\n}\ncommand \"device.use\" {\n  device = \"auto\"\n}\n")
        .unwrap();
    let said = s.run_file(&path).unwrap();
    assert!(said[0].contains("(gpu:"), "Automatic takes the GPU: {said:?}");
    assert!(!s.device().for_this_run());
    s.run(&Invocation::new("device.list")).unwrap();
    assert_eq!(on(&s), both("cpu:0"));
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn both_engines_follow_one_setting_in_the_gui_and_at_the_next_start() {
    let path = settings("gui");
    let config = || Config { settings_path: Some(path.clone()), device: DeviceChoice::Auto, ..Config::default() };
    let (mut s, _) = shell(config());
    gui(&mut s, &Invocation::new("settings.open"));
    assert_eq!(s.device().devices().len(), 2);
    assert_eq!(on(&s), both(GPU), "the window starts with Automatic");
    gui(&mut s, &use_device("cpu:0", true));
    assert_eq!(on(&s), both("cpu:0"));

    // Headless too: a saved choice beats the default.
    let (mut s, warning) = shell(Config { settings_path: Some(path.clone()), ..Config::default() });
    assert_eq!((s.device().choice().id(), warning), ("cpu:0", None));
    s.run(&use_device(GPU, true)).unwrap();
    let (mut s, _) = shell(config());
    s.run(&Invocation::new("device.list")).unwrap();
    assert_eq!(on(&s), both(GPU));
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_saved_device_this_machine_lacks_is_kept_and_automatic_used() {
    let path = settings("missing");
    let text = "[device]\nuse = \"gpu:10de:2684:0\"\n";
    std::fs::write(&path, text).unwrap();
    let (mut s, warning) = shell(Config { settings_path: Some(path.clone()), ..Config::default() });
    assert_eq!(warning, None);
    s.run(&Invocation::new("device.list")).unwrap();
    let why = Some("gpu:10de:2684:0 is not on this machine".to_string());
    assert_eq!(on(&s), [("raster", GPU.into(), why.clone()), ("stub", GPU.into(), why)]);
    assert_eq!(s.device().saved().id(), "gpu:10de:2684:0");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
