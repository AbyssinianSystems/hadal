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
    /// The adapter's restart count up to which `crashes` has them. It can be ahead of the count in
    /// `using`, which only moves when a device is set.
    counted: u32,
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
    /// Held while a device is being set, so documents wait for it. Holds the reply to a
    /// `DeviceRequest::Use` whose caller stopped waiting: the adapter runs requests side by side, so
    /// another `Use` sent before that reply could be overtaken by the abandoned one.
    selecting: tokio::sync::Mutex<Option<PendingReply<P>>>,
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
            counted: 0,
            fell_back: None,
            replaced: None,
        };
        DeviceClient { client, selection: Arc::new(Mutex::new(selection)), selecting: tokio::sync::Mutex::default() }
    }

    /// What the engine can run on, for the user to choose from.
    pub async fn devices(&self) -> Result<Vec<Device>, PortError> {
        let reply = self.start_call(P::device_request(DeviceRequest::List), CallOptions::default()).await?;
        match device_reply::<P>(&reply)? {
            DeviceReply::Devices { devices } => Ok(devices),
            other => Err(unexpected(&other)),
        }
    }

    /// Waits for its turn to set the device, and for the reply to an abandoned `DeviceRequest::Use`.
    /// The wait always ends: the liveness rule of that request bounds it, once more after a restart if
    /// the port calls the request idempotent.
    async fn selecting(&self) -> tokio::sync::MutexGuard<'_, Option<PendingReply<P>>> {
        let mut sent = self.selecting.lock().await;
        if let Some(reply) = sent.as_mut() {
            // Whatever it says, `in_doubt` stays set until a later `Use` succeeds.
            let _ = reply.await;
            *sent = None;
        }
        sent
    }

    /// Runs on another device and returns it. If the choice is refused, the old one stays.
    pub async fn use_device(&self, choice: DeviceChoice) -> Result<Device, PortError> {
        let mut sent = self.selecting().await;
        self.choose(&mut sent, choice, None).await
    }

    /// Runs on the device the user's setting names, or the next best if the engine refuses it: what
    /// Automatic picks if this machine has no such device, the CPU if the device does not work.
    /// [`DeviceClient::status`] then says why.
    pub async fn follow(&self, choice: &DeviceChoice) -> Result<Device, PortError> {
        let mut sent = self.selecting().await;
        let (instead, why) = match self.choose(&mut sent, choice.clone(), None).await {
            Err(PortError::InvalidRequest(_)) if *choice != DeviceChoice::Auto => {
                (DeviceChoice::Auto, format!("{} is not on this machine", choice.id()))
            }
            Err(e @ (PortError::EngineError(_) | PortError::Unsupported(_))) if !matches!(choice, DeviceChoice::Cpu { .. }) => {
                (DeviceChoice::CPU, e.to_string())
            }
            other => return other,
        };
        tracing::warn!(port = P::NAME, "cannot use the chosen device: {why}");
        match self.choose(&mut sent, instead.clone(), Some(why.clone())).await {
            Err(PortError::EngineError(_) | PortError::Unsupported(_)) if instead == DeviceChoice::Auto => {
                self.choose(&mut sent, DeviceChoice::CPU, Some(why)).await
            }
            other => other,
        }
    }

    /// `sent` is what [`DeviceClient::selecting`] gave the caller.
    async fn choose(
        &self,
        sent: &mut Option<PendingReply<P>>,
        choice: DeviceChoice,
        replaced: Option<String>,
    ) -> Result<Device, PortError> {
        let device = self.select(sent, choice.clone()).await?;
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

    /// Sends `DeviceRequest::Use`. `sent` is what [`DeviceClient::selecting`] gave the caller, and
    /// keeps the reply if this is dropped before it comes.
    async fn select(&self, sent: &mut Option<PendingReply<P>>, choice: DeviceChoice) -> Result<Device, PortError> {
        let restarts = self.restarts().await;
        // Counted before it is sent: from here on, a document may be gone.
        let was_in_doubt = {
            let mut s = lock(&self.selection);
            s.generation += 1;
            std::mem::replace(&mut s.in_doubt, true)
        };
        let reply = sent.insert(self.start_call(P::device_request(DeviceRequest::Use { choice }), CallOptions::default())).await;
        *sent = None;
        let reply = reply.and_then(|r| device_reply::<P>(&r));
        let mut s = lock(&self.selection);
        s.in_doubt = match reply {
            Ok(_) => false,
            // A refusal keeps the old device, whichever that is.
            Err(PortError::InvalidRequest(_) | PortError::EngineError(_) | PortError::Unsupported(_)) => was_in_doubt,
            // `ready` sets it again.
            Err(_) => true,
        };
        match reply? {
            DeviceReply::Using { device } => {
                s.using = Some((device.clone(), restarts));
                s.counted = restarts;
                s.lost = None;
                Ok(device)
            }
            other => Err(unexpected(&other)),
        }
    }

    /// Makes sure the adapter runs on a device that works: the chosen one, or the CPU if that is a
    /// GPU that failed. Call it before anything about a document.
    pub async fn ready(&self) -> Result<Epoch, PortError> {
        let mut sent = self.selecting().await;
        let restarts = self.restarts().await;
        let choice = {
            let mut s = lock(&self.selection);
            let restarted = match &s.using {
                Some((_, at)) if *at == restarts && s.lost.is_none() && !s.in_doubt => return Ok(Epoch { restarts, device: s.generation }),
                Some((device, _)) => s.counted != restarts && device.kind.is_gpu(),
                None => false,
            };
            // Once for each restart: this call may be dropped before the device is set again.
            s.counted = restarts;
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
        match self.select(&mut sent, choice.clone()).await {
            Ok(_) => {}
            // The GPU did not come back after a restart.
            Err(e) if !matches!(choice, DeviceChoice::Cpu { .. }) && !matches!(e, PortError::AdapterLost(_)) => {
                tracing::warn!(port = P::NAME, "moving to the CPU: {e}");
                lock(&self.selection).fell_back = Some(e.to_string());
                self.select(&mut sent, DeviceChoice::CPU).await?;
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

fn device_reply<P: DevicePort>(reply: &P::Reply) -> Result<DeviceReply, PortError> {
    P::device_reply(reply)
        .cloned()
        .ok_or_else(|| PortError::EngineError("the adapter answered a device request with something else".into()))
}

fn unexpected(reply: &DeviceReply) -> PortError {
    PortError::EngineError(format!("the adapter sent the wrong kind of reply: {reply:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{Handler, RequestCtx};
    use crate::descriptor::{Lane, Liveness, Version};
    use crate::device::DeviceKind;
    use crate::supervisor::{HealthConfig, Launch, RestartPolicy, Supervisor};
    use crate::wire::{Hello, WIRE_VERSION};
    use std::sync::mpsc;
    use std::time::Duration;
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

    /// A port with nothing but the device messages.
    struct T;

    impl PortDescriptor for T {
        const NAME: &'static str = "test";
        const RESOURCE_PREFIX: &'static str = "test";
        const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
        const WIRE_CONSTS: &'static [u64] = &[];
        type Request = DeviceRequest;
        type Reply = DeviceReply;
        type Event = ();

        fn lane(_: &DeviceRequest) -> Lane {
            Lane::Interactive
        }
        fn liveness(_: &DeviceRequest) -> Liveness {
            Liveness::Deadline(Duration::from_secs(2))
        }
        fn idempotent(_: &DeviceRequest) -> bool {
            false
        }
        fn coalesce_key(_: &DeviceRequest) -> Option<u64> {
            None
        }
    }

    impl DevicePort for T {
        fn device_request(req: DeviceRequest) -> DeviceRequest {
            req
        }
        fn device_reply(reply: &DeviceReply) -> Option<&DeviceReply> {
            Some(reply)
        }
    }

    fn device(kind: DeviceKind) -> Device {
        let id = if kind.is_gpu() { Device::gpu_id(1, 2, 0) } else { Device::cpu_id(0) };
        Device { id, name: String::new(), kind, driver: String::new(), threads: 0 }
    }

    /// Two workers. `Auto` is the GPU, and waits for `go` before it takes effect. A GPU chosen by id is
    /// refused. `List` answers only the device in use.
    struct SlowGpu {
        using: Mutex<Device>,
        started: UnboundedSender<DeviceChoice>,
        go: Arc<Mutex<mpsc::Receiver<()>>>,
    }

    impl Handler<T> for SlowGpu {
        fn hello(&self) -> Hello {
            Hello {
                wire_version: WIRE_VERSION,
                port: T::NAME.into(),
                port_version: T::VERSION,
                adapter: "slow-gpu".into(),
                adapter_version: "0".into(),
                engine: "none".into(),
                engine_version: "0".into(),
                engine_licence: "GPL-3.0-or-later".into(),
                capabilities: vec![],
                max_concurrency: 2,
                manifest_id: String::new(),
                manifest_hash: 0,
                pid: 0,
            }
        }

        fn handle(&self, req: DeviceRequest, _: &RequestCtx<'_, T>) -> Result<DeviceReply, PortError> {
            let DeviceRequest::Use { choice } = req else {
                return Ok(DeviceReply::Devices { devices: vec![self.using.lock().unwrap().clone()] });
            };
            let _ = self.started.send(choice.clone());
            if let DeviceChoice::Gpu { id } = choice {
                return Err(PortError::InvalidRequest(format!("no device {id}")));
            }
            let device = if choice == DeviceChoice::Auto {
                let _ = self.go.lock().unwrap().recv();
                device(DeviceKind::DiscreteGpu)
            } else {
                device(DeviceKind::Cpu)
            };
            *self.using.lock().unwrap() = device.clone();
            Ok(DeviceReply::Using { device })
        }
    }

    /// A client with no device set, the choices its adapter was sent, and what lets `Auto` go on.
    async fn slow_gpu() -> (DeviceClient<T>, UnboundedReceiver<DeviceChoice>, mpsc::Sender<()>) {
        let (started, uses) = unbounded_channel();
        let (go, wait) = mpsc::channel();
        let wait = Arc::new(Mutex::new(wait));
        let make = move || -> Box<dyn Handler<T>> {
            Box::new(SlowGpu { using: Mutex::new(device(DeviceKind::Cpu)), started: started.clone(), go: wait.clone() })
        };
        let launch = Launch::InProcess(Arc::new(make));
        let client = Supervisor::start(launch, None, RestartPolicy::default(), HealthConfig::default(), None).await.unwrap();
        (DeviceClient::new(client), uses, go)
    }

    /// A client on the CPU whose choice of the GPU was abandoned while the adapter works on it.
    async fn abandoned() -> (DeviceClient<T>, UnboundedReceiver<DeviceChoice>, mpsc::Sender<()>) {
        let (dc, mut uses, go) = slow_gpu().await;
        dc.use_device(DeviceChoice::CPU).await.unwrap();
        assert_eq!(uses.recv().await, Some(DeviceChoice::CPU));
        tokio::select! {
            r = dc.use_device(DeviceChoice::Auto) => panic!("it was answered: {r:?}"),
            u = uses.recv() => assert_eq!(u, Some(DeviceChoice::Auto)),
        }
        (dc, uses, go)
    }

    #[tokio::test]
    async fn no_device_is_set_before_an_abandoned_choice_is_answered() {
        let (dc, mut uses, go) = abandoned().await;
        // Giving up on the wait must not forget the abandoned choice either.
        let wait = Duration::from_millis(100);
        assert!(tokio::time::timeout(wait, dc.ready()).await.is_err());
        assert!(tokio::time::timeout(wait, dc.use_device(DeviceChoice::CPU)).await.is_err());
        assert!(uses.try_recv().is_err(), "sent while the adapter still works on the abandoned one");
        go.send(()).unwrap();
        dc.ready().await.unwrap();
        assert_eq!(uses.try_recv(), Ok(DeviceChoice::CPU));
        assert_eq!(dc.devices().await.unwrap(), [device(DeviceKind::Cpu)]);
        assert_eq!(dc.status().unwrap().device, device(DeviceKind::Cpu));
    }

    #[tokio::test]
    async fn a_refused_choice_does_not_settle_an_abandoned_one() {
        let (dc, _uses, go) = abandoned().await;
        go.send(()).unwrap();
        let refused = dc.use_device(DeviceChoice::Gpu { id: "none".into() }).await;
        assert!(matches!(refused, Err(PortError::InvalidRequest(_))), "{refused:?}");
        assert_eq!(dc.devices().await.unwrap(), [device(DeviceKind::DiscreteGpu)], "the abandoned one took effect");
        dc.ready().await.unwrap();
        assert_eq!(dc.devices().await.unwrap(), [device(DeviceKind::Cpu)]);
        assert_eq!(dc.status().unwrap().device, device(DeviceKind::Cpu));
    }

    #[tokio::test]
    async fn an_abandoned_choice_that_hangs_ends_with_its_deadline() {
        let (dc, _uses, _go) = abandoned().await;
        let epoch = dc.ready().await.unwrap();
        assert!(dc.still(epoch));
        assert_eq!(dc.client.restarts(), 1);
        assert_eq!(dc.devices().await.unwrap(), [device(DeviceKind::Cpu)]);
        assert_eq!(dc.status().unwrap().fell_back, None);
    }

    #[tokio::test]
    async fn a_crash_is_counted_once_if_the_wait_for_ready_is_abandoned() {
        let (dc, mut uses, go) = slow_gpu().await;
        go.send(()).unwrap();
        assert_eq!(dc.use_device(DeviceChoice::Auto).await.unwrap(), device(DeviceKind::DiscreteGpu));
        assert_eq!(uses.recv().await, Some(DeviceChoice::Auto));

        // One loss: a choice that runs past its deadline.
        assert!(dc.use_device(DeviceChoice::Auto).await.is_err());
        assert_eq!(uses.recv().await, Some(DeviceChoice::Auto));
        tokio::select! {
            r = dc.ready() => panic!("it was answered: {r:?}"),
            u = uses.recv() => assert_eq!(u, Some(DeviceChoice::Auto)),
        }
        // For the handler that hung, the abandoned choice, and the one `ready` sends after it.
        for _ in 0..3 {
            go.send(()).unwrap();
        }
        let epoch = dc.ready().await.unwrap();
        assert!(dc.still(epoch));
        assert_eq!(dc.client.restarts(), 1);
        assert_eq!(dc.status().unwrap(), DeviceStatus { device: device(DeviceKind::DiscreteGpu), fell_back: None });
        assert_eq!(dc.devices().await.unwrap(), [device(DeviceKind::DiscreteGpu)]);
    }

    #[tokio::test]
    async fn a_second_crash_on_a_gpu_moves_to_the_cpu() {
        let (dc, _uses, go) = slow_gpu().await;
        go.send(()).unwrap();
        dc.use_device(DeviceChoice::Auto).await.unwrap();

        assert!(dc.use_device(DeviceChoice::Auto).await.is_err());
        // For the handler that hung, and the choice `ready` sends.
        go.send(()).unwrap();
        go.send(()).unwrap();
        dc.ready().await.unwrap();
        assert_eq!(dc.status().unwrap(), DeviceStatus { device: device(DeviceKind::DiscreteGpu), fell_back: None });

        assert!(dc.use_device(DeviceChoice::Auto).await.is_err());
        dc.ready().await.unwrap();
        assert_eq!(dc.client.restarts(), 2);
        let fell_back = Some("the engine went down 2 times on it".to_string());
        assert_eq!(dc.status().unwrap(), DeviceStatus { device: device(DeviceKind::Cpu), fell_back });
    }
}
