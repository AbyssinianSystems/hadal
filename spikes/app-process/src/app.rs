//! The app's own program: connects to hadal, opens its document, and answers each pointer move with
//! the tiles it changed. Built twice, with the messages as they are now and as they were.

use super::messages::{self, ToApp, ToHost};
use app_process::link::{self, Do, Format, Say, SlotRef};
use app_process::session::{self, Change};
use interprocess::local_socket::{GenericNamespaced, Stream, prelude::*};
use port_harness::pool::{Access, AdapterPool, Lease, PoolSpec};
use std::collections::VecDeque;
use std::io;

/// `KIND SOCKET FORMAT`
pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [kind, socket, format] = args.as_slice() else { panic!("hadal starts this program") };
    let format = Format::from_name(format).expect("a known format");
    let stream = Stream::connect(socket.as_str().to_ns_name::<GenericNamespaced>().expect("socket name")).expect("hadal listens");
    let mut app = App { stream: &stream, format, pool: None, free: VecDeque::new() };
    app.say(Say::Hello { app: kind.clone() }).expect("hadal listens");
    // The engine's process ends with this one, however it ends.
    if let Err(e) = app.run(kind) {
        eprintln!("{kind} ({} messages): hadal is gone: {e}", messages::NAME);
    }
}

struct App<'a> {
    stream: &'a Stream,
    format: Format,
    pool: Option<AdapterPool>,
    free: VecDeque<SlotRef>,
}

impl App<'_> {
    fn say(&mut self, s: Say) -> io::Result<()> {
        link::send(&mut self.stream, self.format, &ToHost::from(s))
    }

    fn run(&mut self, kind: &str) -> io::Result<()> {
        let mut session = None;
        let mut paused = false;
        loop {
            let m = match link::recv::<ToApp>(&mut self.stream, self.format)? {
                Ok(m) => Do::from(m),
                Err(e) => {
                    eprintln!("{kind} ({} messages): skipped a message: {e}", messages::NAME);
                    continue;
                }
            };
            match m {
                Do::Welcome { pool, slot_bytes, slots, free } => {
                    self.free.extend(free);
                    let opened = AdapterPool::open(&PoolSpec { id: pool, slot_bytes, slots }).map_err(|e| e.to_string());
                    match opened.and_then(|pool| Ok((pool, session::open(kind)?))) {
                        Ok((pool, mut s)) => {
                            self.pool = Some(pool);
                            let (width, height) = s.size();
                            self.say(Say::Opened { width, height, engine: s.engine().unwrap_or(0) })?;
                            self.answer(0, s.all())?;
                            session = Some(s);
                        }
                        Err(why) => self.say(Say::Failed(why))?,
                    }
                }
                Do::Drag { seq, x, y, pressure, free } => {
                    self.free.extend(free);
                    if let Some(s) = session.as_mut().filter(|_| !paused) {
                        let done = s.drag(x, y, pressure);
                        self.answer(seq, done)?;
                    }
                }
                Do::Pause(p) => paused = p,
                Do::Unknown => eprintln!("{kind} ({} messages): skipped a message it does not know", messages::NAME),
            }
        }
    }

    fn answer(&mut self, seq: u64, change: Result<Change, String>) -> io::Result<()> {
        let change = match change {
            Ok(c) => c,
            Err(why) => return self.say(Say::Failed(why)),
        };
        // Hadal gives as many slots as the largest picture has tiles.
        let pool = self.pool.as_ref().expect("open");
        let mut sent = vec![];
        for ((x, y), px) in change.tiles() {
            let Some((slot, generation)) = self.free.pop_front() else {
                return self.say(Say::Failed("out of slots".into()));
            };
            let lease = Lease { slot, generation, access: Access::Write };
            pool.write(lease).map_err(io::Error::other)?[..px.len()].copy_from_slice(px);
            sent.push((x, y, (slot, generation)));
        }
        self.say(Say::Picture { seq, tiles: sent })
    }
}
