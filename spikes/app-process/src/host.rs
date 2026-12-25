//! Hadal's side: an app inside this process or in its own, behind one interface.

use crate::link::{self, Format};
use crate::messages::{Drag, Pause, Slot, ToApp, ToAppKind, ToHost, ToHostKind, Welcome};
use crate::session::{self, Change, Tile, beside};
use gpu_canvas::{Pyramid, TILE_BYTES};
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Stream, prelude::*};
use port_harness::pool::{Access, HostPool, Lease};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// Two pictures of a 4K canvas.
const SLOTS: u32 = 300;

#[derive(Debug)]
pub enum Event {
    Opened {
        size: (u32, u32),
        engine: u32,
    },
    Picture {
        seq: u64,
        change: Change,
    },
    Failed(String),
    /// Its process or its link is gone.
    Gone,
}

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} tiles", self.tiles().len())
    }
}

pub enum App {
    Linked { drags: Sender<(u64, [f32; 3])>, events: Receiver<Event> },
    Separate(Box<Separate>),
}

pub struct Separate {
    child: Child,
    tx: Arc<Stream>,
    format: Format,
    messages: Receiver<Result<ToHost, String>>,
    pool: HostPool,
    /// Slots to hand back with the next drag.
    free: Vec<Slot>,
    /// Messages from the app that could not be read.
    pub unreadable: Vec<String>,
    /// From the start of its program to its first message.
    pub started_in: Duration,
    /// Spent copying tiles out of the shared memory.
    pub copying: Duration,
}

impl App {
    /// Inside this process, on a thread of its own as the shell does it (ADR-012).
    pub fn linked(kind: &str) -> App {
        let (kind, (drags, rx), (tx, events)) = (kind.to_string(), channel::<(u64, [f32; 3])>(), channel());
        std::thread::spawn(move || {
            let answer = |seq, c: Result<Change, String>| tx.send(c.map_or_else(Event::Failed, |change| Event::Picture { seq, change }));
            let mut s = match session::open(&kind) {
                Ok(s) => s,
                Err(e) => return drop(tx.send(Event::Failed(e))),
            };
            let _ = tx.send(Event::Opened { size: s.size(), engine: s.engine().unwrap_or(0) });
            let _ = answer(0, s.all());
            for (seq, [x, y, pressure]) in rx {
                if answer(seq, s.drag(x, y, pressure)).is_err() {
                    return;
                }
            }
        });
        App::Linked { drags, events }
    }

    /// `program` is `app-new` or `app-old`.
    pub fn separate(program: &str, kind: &str, format: Format) -> Result<App, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("app-process-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let ns = name.as_str().to_ns_name::<GenericNamespaced>().map_err(|e| e.to_string())?;
        let listener = ListenerOptions::new().name(ns).create_sync().map_err(|e| e.to_string())?;
        let start = Instant::now();
        let child = Command::new(beside(&format!("{program}{}", std::env::consts::EXE_SUFFIX)))
            .args([kind, &name, format.name()])
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        let tx = Arc::new(listener.accept().map_err(|e| e.to_string())?);
        let rx = tx.clone();
        let (to, messages) = channel();
        std::thread::spawn(move || {
            while let Ok(m) = link::recv(&mut &*rx, format) {
                if to.send(m).is_err() {
                    return;
                }
            }
        });
        let pool = HostPool::create("spike", SLOTS, TILE_BYTES as u64).map_err(|e| e.to_string())?;
        let mut s = Separate {
            child,
            tx,
            format,
            messages,
            pool,
            free: vec![],
            unreadable: vec![],
            started_in: Duration::ZERO,
            copying: Duration::ZERO,
        };
        match s.messages.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(ToHost { kind: Some(ToHostKind::Hello(_)) })) => {}
            Ok(Ok(other)) => return Err(format!("it said {other:?} instead of hello")),
            Ok(Err(e)) => {
                s.kill();
                return Err(format!("cannot read its hello: {e}"));
            }
            Err(_) => return Err("it did not say hello".into()),
        }
        s.started_in = start.elapsed();
        let free = (0..SLOTS).map(|_| s.pool.alloc_write().map(|l| Slot { slot: l.slot, generation: l.generation }));
        let free = free.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        let spec = s.pool.spec();
        s.send(ToAppKind::Welcome(Welcome { pool: spec.id, slot_bytes: spec.slot_bytes, slots: spec.slots, free }));
        Ok(App::Separate(Box::new(s)))
    }

    pub fn drag(&mut self, seq: u64, at: [f32; 3]) {
        match self {
            // An error means it is gone, which the next `event` says.
            App::Linked { drags, .. } => drop(drags.send((seq, at))),
            App::Separate(s) => {
                let free = std::mem::take(&mut s.free);
                s.send(ToAppKind::Drag(Drag { seq, x: at[0], y: at[1], pressure: Some(at[2]), free }));
            }
        }
    }

    /// The next event, or `None` after `wait`.
    pub fn event(&mut self, wait: Duration) -> Option<Event> {
        match self {
            App::Linked { events, .. } => match events.recv_timeout(wait) {
                Ok(e) => Some(e),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => Some(Event::Gone),
            },
            App::Separate(s) => s.event(wait),
        }
    }

    pub fn pid(&self) -> Option<u32> {
        match self {
            App::Linked { .. } => None,
            App::Separate(s) => Some(s.child.id()),
        }
    }
}

impl Separate {
    fn send(&mut self, m: ToAppKind) {
        let _ = link::send(&mut &*self.tx, self.format, &ToApp { kind: Some(m) });
    }

    pub fn pause(&mut self, paused: bool) {
        self.send(ToAppKind::Pause(Pause { paused }));
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(session::folder(self.child.id()));
    }

    fn event(&mut self, wait: Duration) -> Option<Event> {
        let until = Instant::now() + wait;
        loop {
            let m = match self.messages.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Ok(m)) => m,
                Ok(Err(e)) => {
                    self.unreadable.push(e);
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => return Some(Event::Gone),
            };
            return Some(match m.kind {
                Some(ToHostKind::Opened(o)) => Event::Opened { size: (o.width, o.height), engine: o.engine },
                Some(ToHostKind::Picture(p)) => {
                    let start = Instant::now();
                    let tiles = p.tiles.iter().map(|t| Ok(((t.x, t.y), self.take(t.at.ok_or("a tile without a slot")?)?)));
                    let tiles = tiles.collect::<Result<Vec<Tile>, String>>();
                    self.copying += start.elapsed();
                    match tiles {
                        Ok(tiles) => {
                            for t in p.tiles {
                                self.give_back(t.at.expect("taken"));
                            }
                            Event::Picture { seq: p.seq, change: Change::Tiles(tiles) }
                        }
                        Err(e) => Event::Failed(e),
                    }
                }
                Some(ToHostKind::Failed(f)) => Event::Failed(f.why),
                Some(ToHostKind::Hello(_)) | None => continue,
            });
        }
    }

    /// Copies a tile out of the shared memory, which the app could still write to.
    fn take(&self, at: Slot) -> Result<Arc<[u8]>, String> {
        let lease = Lease { slot: at.slot, generation: at.generation, access: Access::Write };
        let sealed = self.pool.seal(lease).map_err(|e| e.to_string())?;
        let mut px: Arc<[u8]> = std::iter::repeat_n(0, TILE_BYTES).collect();
        self.pool.read_into(sealed, Arc::get_mut(&mut px).expect("not shared yet")).map_err(|e| e.to_string())?;
        Ok(px)
    }

    fn give_back(&mut self, at: Slot) {
        let _ = self.pool.release(Lease { slot: at.slot, generation: at.generation, access: Access::Read });
        if let Ok(l) = self.pool.alloc_write() {
            self.free.push(Slot { slot: l.slot, generation: l.generation });
        }
    }
}

impl Drop for Separate {
    fn drop(&mut self) {
        self.kill();
    }
}

/// What hadal shows of an app: stays when the app is gone.
#[derive(Default)]
pub struct Shown(pub Option<Arc<Pyramid>>);

impl Shown {
    pub fn apply(&mut self, size: (u32, u32), change: Change) {
        match change {
            Change::Picture(p, _) => self.0 = Some(p),
            Change::Tiles(tiles) => {
                let new = match self.0.take() {
                    // The first picture has every tile, row by row.
                    None => Pyramid::from_shared_tiles(size.0, size.1, tiles.into_iter().map(|(_, px)| px)),
                    Some(p) => {
                        // What is on screen may still be read.
                        let mut p = Arc::try_unwrap(p).unwrap_or_else(|p| p.snapshot());
                        p.replace_tiles(tiles);
                        p
                    }
                };
                self.0 = Some(Arc::new(new));
            }
        }
    }
}
