// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host side of a port whose engine can change device: which device it runs on, and when to
//! give up on a GPU. The same for every port (ADR-049).
//!
//! - An adapter forgets its documents when it restarts or changes device. An [`Epoch`] names a
//!   stretch of time without either: a document sent in the current one is still there.
//! - The work moves from a GPU to the CPU when the GPU is lost, does not come back after a restart,
//!   or takes the adapter down twice. [`DeviceClient::status`] says so, and it stays on the CPU
//!   until the next choice.

use crate::device::{Device, DeviceChoice, DeviceReply, DeviceRequest, DeviceStatus};
use crate::supervisor::{AdapterState, CallOptions, Client};
use crate::{BoxFuture, PortDescriptor, PortError};
use std::sync::{Arc, Mutex, MutexGuard};

/// A port that carries the device messages in its own.
pub trait DevicePort: PortDescriptor {
    fn device_request(req: DeviceRequest) -> Self::Request;
    /// The device message in `reply`, if it is one.
    fn device_reply(reply: &Self::Reply) -> Option<&DeviceReply>;
}

pub type PendingReply<P> = BoxFuture<'static, Result<<P as PortDescriptor>::Reply, PortError>>;

/// A stretch of time in which the adapter forgets no document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Epoch {
    restarts: u32,
    /// Counts `DeviceRequest::Use` requests.
    device: u32,
}

/// The adapter's device, as far as the host knows.
#[derive(Debug)]
struct Selection {
    /// What the engine was asked to run on.
    choice: DeviceChoice,
    /// Counts `DeviceRequest::Use` requests.
    generation: u32,
    /// The device in use, and the adapter's restart count when it was set.
    using: Option<(Device, u32)>,
    /// A `DeviceRequest::Use` was sent and its answer is not in, or never came: the adapter may run on
    /// either device.
    in_doubt: bool,
    /// Why the device in use no longer works.
    lost: Option<String>,
    /// How often the adapter went down on this GPU since it was chosen.
    crashes: u32,
    fell_back: Option<String>,
    /// Why `choice` is not what [`DeviceClient::follow`] was given.
    replaced: Option<String>,
}

type SharedSelection = Arc<Mutex<Selection>>;

/// Crashes on one GPU before the host stops trusting it.
const MAX_GPU_CRASHES: u32 = 2;

fn lock(s: &SharedSelection) -> MutexGuard<'_, Selection> {
    // Fields are assigned whole, so a poisoned lock is still usable.
    s.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct DeviceClient<P: DevicePort> {
    client: Client<P>,
    selection: SharedSelection,
    /// Held while a device is being set, so documents wait for it.
    selecting: tokio::sync::Mutex<()>,
}

impl<P: DevicePort> DeviceClient<P> {
    pub fn new(client: Client<P>) -> DeviceClient<P> {
        let selection = Selection {
            choice: DeviceChoice::CPU,
            generation: 0,
            using: None,
            in_doubt: false,
            lost: None,
            crashes: 0,
            fell_back: None,
            replaced: None,
        };
        DeviceClient { client, selection: Arc::new(Mutex::new(selection)), selecting: tokio::sync::Mutex::default() }
    }

    /// What the engine can run on, for the user to choose from.
    pub async fn devices(&self) -> Result<Vec<Device>, PortError> {
        match self.device_call(DeviceRequest::List).await? {
            DeviceReply::Devices { devices } => Ok(devices),
            other => Err(unexpected(&other)),
        }
    }

    /// Runs on another device and returns it. If the choice is refused, the old one stays.
    pub async fn use_device(&self, choice: DeviceChoice) -> Result<Device, PortError> {
        let _selecting = self.selecting.lock().await;
        self.choose(choice, None).await
    }

    /// Runs on the device the user's setting names, or the next best if the engine refuses it: what
    /// Automatic picks if this machine has no such device, the CPU if the device does not work.
    /// [`DeviceClient::status`] then says why.
    pub async fn follow(&self, choice: &DeviceChoice) -> Result<Device, PortError> {
        let _selecting = self.selecting.lock().await;
        let (instead, why) = match self.choose(choice.clone(), None).await {
            Err(PortError::InvalidRequest(_)) if *choice != DeviceChoice::Auto => {
                (DeviceChoice::Auto, format!("{} is not on this machine", choice.id()))
            }
            Err(e @ (PortError::EngineError(_) | PortError::Unsupported(_))) if !matches!(choice, DeviceChoice::Cpu { .. }) => {
                (DeviceChoice::CPU, e.to_string())
            }
            other => return other,
        };
        tracing::warn!(port = P::NAME, "cannot use the chosen device: {why}");
        match self.choose(instead.clone(), Some(why.clone())).await {
            Err(PortError::EngineError(_) | PortError::Unsupported(_)) if instead == DeviceChoice::Auto => {
                self.choose(DeviceChoice::CPU, Some(why)).await
            }
            other => other,
        }
    }

    /// The caller holds `selecting`.
    async fn choose(&self, choice: DeviceChoice, replaced: Option<String>) -> Result<Device, PortError> {
        let device = self.select(choice.clone()).await?;
        let mut s = lock(&self.selection);
        (s.choice, s.crashes, s.fell_back, s.replaced) = (choice, 0, None, replaced);
        Ok(device)
    }

    /// The device in use. `None` before the first call to [`DeviceClient::ready`] or choice.
    pub fn status(&self) -> Option<DeviceStatus> {
        let s = lock(&self.selection);
        let why = s.fell_back.as_ref().or(s.replaced.as_ref());
        s.using.as_ref().map(|(device, _)| DeviceStatus { device: device.clone(), fell_back: why.cloned() })
    }

    /// Sends a request. Every one that a lost device can answer must go through here, so that the
    /// loss is noted.
    pub fn start_call(&self, req: P::Request, opts: CallOptions<P>) -> PendingReply<P> {
        let selection = self.selection.clone();
        let generation = lock(&selection).generation;
        let reply = self.client.start_call(req, opts).1;
        Box::pin(async move {
            let reply = reply.await?;
            if let Some(DeviceReply::Lost { reason }) = P::device_reply(&reply) {
                let mut s = lock(&selection);
                // Not if another device has been set meanwhile.
                if s.generation == generation {
                    s.lost = Some(reason.clone());
                }
                return Err(PortError::EngineError(format!("the device was lost: {reason}")));
            }
            Ok(reply)
        })
    }

    async fn device_call(&self, req: DeviceRequest) -> Result<DeviceReply, PortError> {
        let reply = self.start_call(P::device_request(req), CallOptions::default()).await?;
        P::device_reply(&reply)
            .cloned()
            .ok_or_else(|| PortError::EngineError("the adapter answered a device request with something else".into()))
    }

    /// The restart count, once no restart is under way. A loss is reported to its calls before it
    /// is counted, and one restart can take several attempts, each counted.
    async fn restarts(&self) -> u32 {
        let mut state = self.client.state();
        // Fails only once the supervisor has ended; calls then say why.
        let _ = state
            .wait_for(|s| matches!(s, AdapterState::Ready | AdapterState::Busy | AdapterState::Unavailable | AdapterState::Stopped))
            .await;
        self.client.restarts()
    }

    /// Sends `DeviceRequest::Use`. The caller holds `selecting`.
    async fn select(&self, choice: DeviceChoice) -> Result<Device, PortError> {
        let restarts = self.restarts().await;
        // Counted before it is sent: from here on, a document may be gone.
        {
            let mut s = lock(&self.selection);
            s.generation += 1;
            s.in_doubt = true;
        }
        let reply = self.device_call(DeviceRequest::Use { choice }).await;
        let mut s = lock(&self.selection);
        // A refusal keeps the old device. After any other error `ready` sets it again.
        s.in_doubt = !matches!(reply, Ok(_) | Err(PortError::InvalidRequest(_) | PortError::EngineError(_) | PortError::Unsupported(_)));
        match reply? {
            DeviceReply::Using { device } => {
                s.using = Some((device.clone(), restarts));
                s.lost = None;
                Ok(device)
            }
            other => Err(unexpected(&other)),
        }
    }

    /// Makes sure the adapter runs on a device that works: the chosen one, or the CPU if that is a
    /// GPU that failed. Call it before anything about a document.
    pub async fn ready(&self) -> Result<Epoch, PortError> {
        let _selecting = self.selecting.lock().await;
        let restarts = self.restarts().await;
        let choice = {
            let mut s = lock(&self.selection);
            let restarted = match &s.using {
                Some((_, at)) if *at == restarts && s.lost.is_none() && !s.in_doubt => return Ok(Epoch { restarts, device: s.generation }),
                Some((device, at)) => *at != restarts && device.kind.is_gpu(),
                None => false,
            };
            if restarted {
                s.crashes += 1;
            }
            let on_cpu_already = s.fell_back.is_some();
            if s.crashes >= MAX_GPU_CRASHES && s.fell_back.is_none() {
                s.fell_back = Some(format!("the engine went down {} times on it", s.crashes));
            }
            if let Some(reason) = s.lost.clone() {
                s.fell_back = Some(reason);
            }
            if let Some(why) = &s.fell_back {
                if !on_cpu_already {
                    tracing::warn!(port = P::NAME, "moving to the CPU: {why}");
                }
                DeviceChoice::CPU
            } else {
                s.choice.clone()
            }
        };
        match self.select(choice.clone()).await {
            Ok(_) => {}
            // The GPU did not come back after a restart.
            Err(e) if !matches!(choice, DeviceChoice::Cpu { .. }) && !matches!(e, PortError::AdapterLost(_)) => {
                tracing::warn!(port = P::NAME, "moving to the CPU: {e}");
                lock(&self.selection).fell_back = Some(e.to_string());
                self.select(DeviceChoice::CPU).await?;
            }
            Err(e) => return Err(e),
        }
        Ok(Epoch { restarts, device: lock(&self.selection).generation })
    }

    /// Whether `e` can come from the adapter having forgotten the document since `epoch`.
    pub fn lost(&self, epoch: Epoch, e: &PortError) -> bool {
        matches!(e, PortError::AdapterLost(_)) || !self.still(epoch)
    }

    pub fn still(&self, epoch: Epoch) -> bool {
        let s = lock(&self.selection);
        s.lost.is_none() && epoch == Epoch { restarts: self.client.restarts(), device: s.generation }
    }

    /// Counts a loss, and says whether the call may be tried again. One is forgiven, and a second
    /// on a GPU, because the CPU comes next.
    pub fn may_repeat(&self, losses: &mut u32) -> bool {
        *losses += 1;
        let on_gpu = lock(&self.selection).using.as_ref().is_some_and(|(d, _)| d.kind.is_gpu());
        *losses <= if on_gpu { MAX_GPU_CRASHES } else { 1 }
    }
}

fn unexpected(reply: &DeviceReply) -> PortError {
    PortError::EngineError(format!("the adapter sent the wrong kind of reply: {reply:?}"))
}
