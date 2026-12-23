// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an engine runs on: each GPU, and each processor. Shared by all ports, so one choice of the
//! user's fits every engine (ADR-049).
//!
//! A port whose engines can use more than one device carries [`DeviceRequest`] and [`DeviceReply`]
//! in its own messages. Its host side goes through [`crate::device_client::DeviceClient`].

use crate::PortError;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum DeviceKind {
    Cpu,
    DiscreteGpu,
    IntegratedGpu,
    /// Virtual, software or unknown.
    OtherGpu,
}

impl DeviceKind {
    pub const fn is_gpu(self) -> bool {
        !matches!(self, DeviceKind::Cpu)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Device {
    /// From [`Device::cpu_id`] or [`Device::gpu_id`], so every engine names a device the same way.
    /// Unique in the list.
    pub id: String,
    /// For the user.
    pub name: String,
    pub kind: DeviceKind,
    /// For the user: the GPU's driver and its version. Empty for a CPU.
    pub driver: String,
    /// Hardware threads of a CPU. 0 for a GPU.
    pub threads: u32,
}

impl Device {
    /// `nth` processor (socket) of the machine, from 0.
    pub fn cpu_id(nth: u32) -> String {
        format!("cpu:{nth}")
    }

    /// `vendor` and `device` are the PCI ids that every graphics API reports, or 0 where there are
    /// none (Apple's GPUs). `nth` counts from 0 through the GPUs with the same two ids, in the
    /// order of their PCI addresses, or the system's order without them.
    pub fn gpu_id(vendor: u32, device: u32, nth: u32) -> String {
        format!("gpu:{vendor:04x}:{device:04x}:{nth}")
    }

    /// Whether the id has the form its kind asks for.
    pub fn has_valid_id(&self) -> bool {
        id_is_gpu(&self.id) == Some(self.kind.is_gpu())
    }
}

/// Whether `id` names a GPU or a CPU. `None` if it has neither form.
fn id_is_gpu(id: &str) -> Option<bool> {
    let hex = |s: &str| u32::from_str_radix(s, 16).ok();
    let (gpu, canonical) = match id.split(':').collect::<Vec<_>>().as_slice() {
        ["cpu", nth] => (false, Device::cpu_id(nth.parse().ok()?)),
        ["gpu", vendor, device, nth] => (true, Device::gpu_id(hex(vendor)?, hex(device)?, nth.parse().ok()?)),
        _ => return None,
    };
    (id == canonical).then_some(gpu)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum DeviceChoice {
    /// The fastest GPU that passes the adapter's start-up check, else the CPU.
    Auto,
    Gpu {
        id: String,
    },
    /// `id: None`: any processor. `threads`: use at most this many, at least 1; `None`: the
    /// adapter decides.
    Cpu {
        id: Option<String>,
        threads: Option<u32>,
    },
}

impl DeviceChoice {
    /// The whole CPU: what an adapter uses until it is told otherwise.
    pub const CPU: DeviceChoice = DeviceChoice::Cpu { id: None, threads: None };

    /// Reads a choice as commands and the settings file write it: `auto`, `cpu`, or a device's id.
    /// The inverse of [`DeviceChoice::id`] and [`DeviceChoice::threads`].
    pub fn parse(id: &str, threads: Option<u32>) -> Result<DeviceChoice, String> {
        let choice = match (id, id_is_gpu(id)) {
            ("auto", _) => DeviceChoice::Auto,
            ("cpu", _) => DeviceChoice::Cpu { id: None, threads },
            (_, Some(false)) => DeviceChoice::Cpu { id: Some(id.into()), threads },
            (_, Some(true)) => DeviceChoice::Gpu { id: id.into() },
            _ => return Err(format!("`{id}` is no device: use auto, cpu, or an id such as cpu:0 or gpu:10de:2684:0")),
        };
        match threads {
            Some(0) => Err("a CPU needs at least one thread".into()),
            Some(_) if choice.threads().is_none() => Err(format!("a thread count needs a CPU, not {id}")),
            _ => Ok(choice),
        }
    }

    pub fn id(&self) -> &str {
        match self {
            DeviceChoice::Auto => "auto",
            DeviceChoice::Gpu { id } | DeviceChoice::Cpu { id: Some(id), .. } => id,
            DeviceChoice::Cpu { id: None, .. } => "cpu",
        }
    }

    /// The limit on CPU threads, if there is one.
    pub fn threads(&self) -> Option<u32> {
        match self {
            DeviceChoice::Cpu { threads, .. } => *threads,
            _ => None,
        }
    }

    /// Finds the device a choice names, or the first CPU if it names none. `None` for `Auto`,
    /// which only the adapter can answer.
    pub fn find<'a>(&self, devices: &'a [Device]) -> Result<Option<&'a Device>, PortError> {
        let (gpu, id) = match self {
            DeviceChoice::Auto => return Ok(None),
            DeviceChoice::Cpu { threads: Some(0), .. } => return Err(PortError::InvalidRequest("a CPU needs at least one thread".into())),
            DeviceChoice::Gpu { id } => (true, Some(id)),
            DeviceChoice::Cpu { id, .. } => (false, id.as_ref()),
        };
        let found = devices.iter().find(|d| d.kind.is_gpu() == gpu && id.is_none_or(|id| *id == d.id));
        found.map(Some).ok_or_else(|| PortError::InvalidRequest(format!("no device fits {self:?}")))
    }
}

impl Default for DeviceChoice {
    fn default() -> DeviceChoice {
        DeviceChoice::CPU
    }
}

/// Host to adapter. An adapter starts on the CPU.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum DeviceRequest {
    /// Lists what the engine can run on, each GPU once, and at least one CPU. Answers `Devices`.
    List,
    /// Runs on another device from now on. The adapter forgets every document, whose data may
    /// only exist on the old device: the host sends them again. Answers `Using`.
    ///
    /// A device that is not in the list is `InvalidRequest`. A GPU that fails its start-up check
    /// is `EngineError`, but `Auto` moves on to the next device. Refused, the old one stays.
    Use { choice: DeviceChoice },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum DeviceReply {
    Devices {
        devices: Vec<Device>,
    },
    /// The device now in use, as `List` gives it.
    Using {
        device: Device,
    },
    /// The GPU in use is gone (unplugged, its driver reset, out of its memory for good). Answers
    /// any of the port's requests that needed it, and all later ones about a document until the
    /// next `Use`. The adapter never moves to another device by itself: the user has to be told.
    Lost {
        reason: String,
    },
}

/// The device in use, for the status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceStatus {
    pub device: Device,
    /// Why this is not the chosen device, if it is not.
    pub fell_back: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_have_one_form() {
        let valid = |id: &str, kind| Device { id: id.into(), name: String::new(), kind, driver: String::new(), threads: 0 }.has_valid_id();
        assert_eq!(Device::gpu_id(0x10de, 0x2684, 1), "gpu:10de:2684:1");
        assert!(valid(&Device::gpu_id(0x10de, 0x2684, 1), DeviceKind::DiscreteGpu));
        assert!(valid(&Device::gpu_id(0, 0, 0), DeviceKind::IntegratedGpu));
        assert!(valid(&Device::cpu_id(0), DeviceKind::Cpu));
        assert!(!valid(&Device::cpu_id(0), DeviceKind::OtherGpu), "an id says what kind it is");
        for id in ["", "cpu", "cpu:x", "cpu:00", "cpu:0:0"] {
            assert!(!valid(id, DeviceKind::Cpu), "{id}");
        }
        for id in ["gpu:0", "gpu:10DE:2684:0", "gpu:10de:2684", "gpu:10de:2684:x", "gpu:1:2:0"] {
            assert!(!valid(id, DeviceKind::DiscreteGpu), "{id}");
        }
    }

    #[test]
    fn choices_name_one_device_of_their_kind() {
        let device = |id: &str, kind| Device { id: id.into(), name: id.into(), kind, driver: String::new(), threads: 0 };
        let all = [device("g", DeviceKind::DiscreteGpu), device("c0", DeviceKind::Cpu), device("c1", DeviceKind::Cpu)];
        let find = |choice: DeviceChoice| choice.find(&all).map(|d| d.map(|d| d.id.clone()));
        let cpu = |id: &str| DeviceChoice::Cpu { id: Some(id.into()), threads: None };
        assert_eq!(find(DeviceChoice::Auto), Ok(None));
        assert_eq!(find(DeviceChoice::CPU), Ok(Some("c0".into())));
        assert_eq!(find(cpu("c1")), Ok(Some("c1".into())));
        assert_eq!(find(DeviceChoice::Gpu { id: "g".into() }), Ok(Some("g".into())));
        assert!(find(cpu("g")).is_err(), "a GPU is no CPU");
        assert!(find(DeviceChoice::Gpu { id: "c0".into() }).is_err());
        assert!(find(DeviceChoice::Cpu { id: None, threads: Some(0) }).is_err());
    }

    #[test]
    fn choices_read_back_as_written() {
        for (id, threads) in [("auto", None), ("cpu", None), ("cpu", Some(4)), ("cpu:1", Some(1)), ("gpu:10de:2684:0", None)] {
            let c = DeviceChoice::parse(id, threads).unwrap();
            assert_eq!((c.id(), c.threads()), (id, threads));
        }
        for (id, threads) in [("", None), ("gpu", None), ("CPU", None), ("cpu", Some(0)), ("auto", Some(2)), ("gpu:10de:2684:0", Some(2))] {
            assert!(DeviceChoice::parse(id, threads).is_err(), "{id} {threads:?}");
        }
    }
}
