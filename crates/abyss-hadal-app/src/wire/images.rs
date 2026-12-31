// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Image files over the connection. Here the app asks and Hadal answers: [`FarImages`] is the app's
//! [`Images`], and [`Desk`] is where Hadal serves them.
//!
//! The pixels of an image that is read come in shared memory that Hadal fills: slots of the app's pool that the
//! app never gets as free ones, so the pictures of its documents cannot use them up. Those of one that is
//! written go in the app's own slots, and only as many as Hadal has asked for, since writing can be slower
//! than drawing.

use super::convert::{self, need};
use super::messages::{self as m, Ask, Say};
use super::serve::Line;
use crate::images::{FILE_TYPES, Fill, ImageData, Images};
use abyss_hadal_port_image::{EncodeSpec, ImageInfo, tiles};
use gpu_canvas::TILE_BYTES;
use port_harness::pool::{Access, HostPool, Lease};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The slots for the pixels of images that are read: 16 MiB.
pub(super) const SLOTS: u32 = 64;

/// The slots that Hadal fills before it says so.
const AT_ONCE: usize = 16;

/// How many tiles of an image that is written may be on their way.
const AHEAD: u32 = 16;

/// How long Hadal waits for the next tile. No other image can be read or written meanwhile.
const TILE_WITHIN: Duration = Duration::from_secs(60);

/// The version of the interface that brought all this.
const SINCE: u32 = 4;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The app's image files, which Hadal reads and writes at the other end.
#[derive(Default)]
pub(crate) struct FarImages(Mutex<Far>);

#[derive(Default)]
struct Far {
    /// `None` before Hadal has answered the hello, and after it is gone.
    line: Option<Arc<Line>>,
    /// Why there is none, if it is not that.
    cannot: Option<String>,
    last: u64,
    waiting: BTreeMap<u64, Sender<Heard>>,
}

enum Heard {
    Image(m::Image),
    Part(Vec<u8>),
    More(u32),
    Done(m::ImageDone),
}

impl FarImages {
    /// `minor` is the version of the interface that Hadal speaks, and `hadal` its own.
    pub(in crate::wire) fn connect(&self, line: &Arc<Line>, minor: u32, hadal: &str) {
        let mut far = lock(&self.0);
        if minor < SINCE {
            far.cannot = Some(format!("Hadal {hadal} is too old to read and write images for this app. Update Hadal"));
            return;
        }
        far.line = Some(line.clone());
    }

    /// Hadal is gone. Whoever waits for it hears that.
    pub fn close(&self) {
        let mut far = lock(&self.0);
        far.line = None;
        far.waiting.clear();
    }

    /// Takes what is about image files, and gives back the rest. Never waits for anything.
    pub fn hear(&self, ask: Ask) -> Option<Ask> {
        let (to, heard) = match ask {
            Ask::Image(i) => (i.ask, Heard::Image(i)),
            Ask::ImagePart(p) => {
                self.part(p);
                return None;
            }
            Ask::MoreTiles(t) => (t.ask, Heard::More(t.tiles)),
            Ask::ImageDone(d) => (d.ask, Heard::Done(d)),
            other => return Some(other),
        };
        self.pass(to, heard);
        None
    }

    fn pass(&self, ask: u64, heard: Heard) {
        let mut far = lock(&self.0);
        let is_last = matches!(heard, Heard::Done(_));
        // Nobody listening any more is fine.
        if let Some(to) = far.waiting.get(&ask) {
            let _ = to.send(heard);
        }
        if is_last {
            far.waiting.remove(&ask);
        }
    }

    /// Copies the pixels out at once, so that Hadal can go on, and gives the slots back whatever happens.
    fn part(&self, p: m::ImagePart) {
        let Some(line) = lock(&self.0).line.clone() else { return };
        for slot in &p.filled {
            let lease = Lease { slot: slot.slot, generation: slot.generation, access: Access::Read };
            match line.pool.pool.read(lease) {
                Ok(bytes) => self.pass(p.ask, Heard::Part(bytes[..bytes.len().min(TILE_BYTES)].to_vec())),
                Err(e) => {
                    let failed = Some(format!("the shared memory of an image cannot be read: {e}"));
                    self.pass(p.ask, Heard::Done(m::ImageDone { ask: p.ask, failed, ..Default::default() }));
                }
            }
        }
        line.say(0, Say::Took(m::Slots { free: p.filled }));
    }

    fn ask(&self, say: impl FnOnce(u64) -> Say) -> Result<Question<'_>, String> {
        let mut far = lock(&self.0);
        let line = match (&far.line, &far.cannot) {
            (Some(line), _) => line.clone(),
            (None, Some(why)) => return Err(why.clone()),
            (None, None) => return Err(NO_HADAL.into()),
        };
        far.last += 1;
        let (to, heard) = mpsc::channel();
        let ask = far.last;
        far.waiting.insert(ask, to);
        drop(far);
        let question = Question { of: self, line, ask, heard };
        question.line.say(0, say(ask));
        Ok(question)
    }
}

const NO_HADAL: &str = "there is no Hadal to read and write images";

/// Something the app asked, until the answer has ended or nobody wants it any more.
struct Question<'a> {
    of: &'a FarImages,
    line: Arc<Line>,
    ask: u64,
    heard: Receiver<Heard>,
}

impl Question<'_> {
    fn next(&self) -> Result<Heard, String> {
        self.heard.recv().map_err(|_| NO_HADAL.to_string())
    }

    /// The end of the answer. What comes before it goes to `f`.
    fn end(&self, mut f: impl FnMut(Heard) -> Result<(), String>) -> Result<m::ImageDone, String> {
        loop {
            match self.next()? {
                Heard::Done(m::ImageDone { failed: Some(why), .. }) => return Err(why),
                Heard::Done(d) => return Ok(d),
                other => f(other)?,
            }
        }
    }
}

impl Drop for Question<'_> {
    fn drop(&mut self) {
        lock(&self.of.0).waiting.remove(&self.ask);
    }
}

impl Images for FarImages {
    fn file_types(&self) -> &'static [&'static str] {
        FILE_TYPES
    }

    fn read(&self, path: &Path) -> Result<ImageData, String> {
        let q = self.ask(|ask| Say::ReadImage(m::ReadImage { ask, path: convert::path(path) }))?;
        let (mut image, mut all, mut tile) = (None, vec![], vec![]);
        q.end(|heard| {
            match heard {
                Heard::Image(i) => image = Some(convert::image_info(i)?),
                Heard::Part(p) => {
                    let whole = image.as_ref().map(|i: &ImageInfo| i.depth.tile_bytes()).ok_or("an image has pixels and no size")?;
                    tile.extend_from_slice(&p);
                    if tile.len() >= whole {
                        all.push(Arc::from(&tile[..]));
                        tile.clear();
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
        let info = need(image, "the size of an image")?;
        if !tile.is_empty() || tiles(info.width, info.height).count() != all.len() {
            return Err("a part of the image is missing".into());
        }
        Ok(ImageData::new(info, all))
    }

    fn size(&self, path: &Path) -> Result<(u32, u32), String> {
        let q = self.ask(|ask| Say::ImageSize(m::ImageSize { ask, path: convert::path(path) }))?;
        let mut size = None;
        q.end(|heard| {
            if let Heard::Image(i) = heard {
                size = Some((i.width, i.height));
            }
            Ok(())
        })?;
        need(size, "the size of an image")
    }

    fn write(&self, path: &Path, spec: EncodeSpec, fill: &mut Fill<'_>) -> Result<u64, String> {
        let mut left = tiles(spec.width, spec.height);
        let mut tile = vec![0; spec.depth.tile_bytes()];
        let q = self.ask(|ask| Say::WriteImage(convert::write_image(ask, path, &spec)))?;
        let done = q.end(|heard| {
            let Heard::More(n) = heard else { return Ok(()) };
            for (tx, ty) in left.by_ref().take(n as usize) {
                tile.fill(0);
                if let Err(why) = fill(tx, ty, &mut tile) {
                    q.line.say(0, Say::StopImage(m::StopImage { ask: q.ask, why }));
                    // No more of them. The answer says why, as it does for any failure.
                    left.by_ref().for_each(drop);
                    return Ok(());
                }
                q.line.pool.share(tile.chunks(TILE_BYTES).map(|part| ((), Some(part))), |parts, slots| {
                    if !parts.is_empty() {
                        q.line.fill(0, slots, Say::ImageTiles(m::ImageTiles { ask: q.ask }));
                    }
                })?;
            }
            Ok(())
        })?;
        Ok(done.bytes)
    }

    fn version(&self) -> Result<String, String> {
        let q = self.ask(|ask| Say::ImagesVersion(m::ImagesVersion { ask }))?;
        q.end(|_| Ok(())).map(|d| d.version)
    }
}

/// Where Hadal serves the image files of one app.
pub(super) struct Desk {
    images: Option<Arc<dyn Images>>,
    pool: Arc<HostPool>,
    open: Mutex<Open>,
    more: Condvar,
}

struct Open {
    /// How many slots can be filled now. `None`: the app is gone.
    slots: Option<u32>,
    /// The images that are written: where their tiles go, or why there will be no more.
    writes: BTreeMap<u64, Sender<Result<Vec<u8>, String>>>,
    /// How many sizes are being looked up.
    sizes: u32,
}

const GONE: &str = "the app stopped working";

/// Says something to the app.
type ToApp = dyn Fn(Ask) + Send + Sync;

impl Desk {
    pub fn new(images: Option<Arc<dyn Images>>, pool: Arc<HostPool>) -> Desk {
        let open = Open { slots: Some(SLOTS), writes: BTreeMap::new(), sizes: 0 };
        Desk { images, pool, open: Mutex::new(open), more: Condvar::new() }
    }

    /// The app is gone, and what is under way for it ends.
    pub fn close(&self) {
        let mut open = lock(&self.open);
        open.slots = None;
        open.writes.clear();
        self.more.notify_all();
    }

    /// Whether Hadal itself is looking something up that the app may need for its answer.
    pub fn owes(&self) -> bool {
        lock(&self.open).sizes > 0
    }

    /// Takes what is about image files, and gives back the rest. `slots` are the message's. Never waits for
    /// anything. An error means that the shared memory is no longer sure.
    pub fn hear(self: &Arc<Desk>, slots: &[Lease], say: Option<Say>, to_app: &Arc<ToApp>) -> Result<Option<Say>, String> {
        let desk = self.clone();
        match say {
            Some(Say::ReadImage(r)) => desk.serve(r.ask, to_app, move |desk, to_app| desk.read(r.ask, &r.path, to_app)),
            Some(Say::ImageSize(r)) => {
                lock(&self.open).sizes += 1;
                let looked_up = Counted(self.clone());
                desk.serve(r.ask, to_app, move |desk, to_app| {
                    let _until_the_end = looked_up;
                    let (width, height) = desk.images()?.size(Path::new(&r.path))?;
                    to_app(Ask::Image(m::Image { ask: r.ask, width, height, ..Default::default() }));
                    Ok(m::ImageDone::default())
                });
            }
            Some(Say::ImagesVersion(r)) => desk.serve(r.ask, to_app, |desk, _| {
                let version = desk.images()?.version()?;
                Ok(m::ImageDone { version, ..Default::default() })
            }),
            Some(Say::WriteImage(w)) => {
                let (to, pixels) = mpsc::channel();
                // Before anything else is read, which may be its tiles.
                lock(&self.open).writes.insert(w.ask, to);
                desk.serve(w.ask, to_app, move |desk, to_app| {
                    let ask = w.ask;
                    let done = desk.write(w, &pixels, to_app);
                    lock(&desk.open).writes.remove(&ask);
                    done
                });
            }
            Some(Say::ImageTiles(t)) => {
                let to = lock(&self.open).writes.get(&t.ask).cloned();
                // One that has failed by now.
                let Some(to) = to else { return Ok(None) };
                for slot in slots {
                    let mut part = vec![0; TILE_BYTES];
                    let read = self.pool.read_into(*slot, &mut part).map(|_| part).map_err(|e| e.to_string());
                    let _ = to.send(read);
                }
            }
            Some(Say::StopImage(s)) => {
                if let Some(to) = lock(&self.open).writes.remove(&s.ask) {
                    let _ = to.send(Err(s.why));
                }
            }
            Some(Say::Took(slots)) => {
                for s in &slots.free {
                    let lease = Lease { slot: s.slot, generation: s.generation, access: Access::Read };
                    self.pool.release(lease).map_err(|e| e.to_string())?;
                }
                if let Some(free) = &mut lock(&self.open).slots {
                    *free += slots.free.len() as u32;
                }
                self.more.notify_all();
            }
            other => return Ok(other),
        }
        Ok(None)
    }

    fn images(&self) -> Result<&dyn Images, String> {
        self.images.as_deref().ok_or_else(|| "this Hadal reads and writes no images".into())
    }

    /// Runs `f` on a thread of its own and tells the app how it ended.
    fn serve(
        self: Arc<Desk>,
        ask: u64,
        to_app: &Arc<ToApp>,
        f: impl FnOnce(&Desk, &ToApp) -> Result<m::ImageDone, String> + Send + 'static,
    ) {
        let done = move |to_app: &ToApp, end: Result<m::ImageDone, String>| {
            let end = end.unwrap_or_else(|why| m::ImageDone { failed: Some(why), ..Default::default() });
            to_app(Ask::ImageDone(m::ImageDone { ask, ..end }));
        };
        let to = to_app.clone();
        let work = move || {
            // The app would wait for ever for an answer that a bug here has cost.
            let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&self, &*to)));
            done(&*to, end.unwrap_or_else(|_| Err("Hadal failed at this image, which is a bug".into())));
        };
        if let Err(e) = std::thread::Builder::new().name("hadal-image".into()).spawn(work) {
            done(&**to_app, Err(format!("cannot start a thread: {e}")));
        }
    }

    fn read(&self, ask: u64, path: &str, to_app: &ToApp) -> Result<m::ImageDone, String> {
        let ImageData { info, tiles, .. } = self.images()?.read(Path::new(path))?;
        to_app(Ask::Image(convert::image(ask, info)));
        let mut filled = Filled { desk: self, slots: vec![] };
        for tile in tiles {
            for part in tile.chunks(TILE_BYTES) {
                if !self.take_now() {
                    // The app can only give back what it was told of.
                    filled.pass(ask, to_app);
                    self.take()?;
                }
                filled.add(part)?;
                if filled.slots.len() == AT_ONCE {
                    filled.pass(ask, to_app);
                }
            }
        }
        filled.pass(ask, to_app);
        Ok(m::ImageDone::default())
    }

    fn take_now(&self) -> bool {
        match &mut lock(&self.open).slots {
            Some(free) if *free > 0 => {
                *free -= 1;
                true
            }
            _ => false,
        }
    }

    fn take(&self) -> Result<(), String> {
        let mut open = lock(&self.open);
        loop {
            match &mut open.slots {
                None => return Err(GONE.into()),
                Some(0) => {}
                Some(free) => {
                    *free -= 1;
                    return Ok(());
                }
            }
            open = self.more.wait(open).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn write(&self, w: m::WriteImage, pixels: &Receiver<Result<Vec<u8>, String>>, to_app: &ToApp) -> Result<m::ImageDone, String> {
        let (ask, path) = (w.ask, PathBuf::from(&w.path));
        let spec = convert::encode_spec(w)?;
        let more = |tiles| to_app(Ask::MoreTiles(m::MoreTiles { ask, tiles }));
        more(AHEAD);
        let mut taken = 0;
        let bytes = self.images()?.write(&path, spec, &mut |_, _, tile| {
            for part in tile.chunks_mut(TILE_BYTES) {
                let next = pixels.recv_timeout(TILE_WITHIN).map_err(|_| "the app did not supply the picture")??;
                part.copy_from_slice(&next[..part.len()]);
            }
            taken += 1;
            if taken % (AHEAD / 2) == 0 {
                more(AHEAD / 2);
            }
            Ok(())
        })?;
        Ok(m::ImageDone { bytes, ..Default::default() })
    }
}

/// Slots with pixels that the app was not told of yet.
struct Filled<'a> {
    desk: &'a Desk,
    slots: Vec<Lease>,
}

impl Filled<'_> {
    /// Fills a slot, which was counted as taken.
    fn add(&mut self, bytes: &[u8]) -> Result<(), String> {
        let pool = &self.desk.pool;
        let slot = pool.alloc_write().map_err(|e| e.to_string())?;
        let filled = pool.write(slot).and_then(|to| {
            to[..bytes.len()].copy_from_slice(bytes);
            pool.seal(slot)
        });
        self.slots.push(filled.map_err(|e| e.to_string())?);
        Ok(())
    }

    fn pass(&mut self, ask: u64, to_app: &ToApp) {
        if !self.slots.is_empty() {
            let filled = self.slots.drain(..).map(|s| m::Slot { slot: s.slot, generation: s.generation }).collect();
            to_app(Ask::ImagePart(m::ImagePart { ask, filled }));
        }
    }
}

/// A size that is being looked up.
struct Counted(Arc<Desk>);

impl Drop for Counted {
    fn drop(&mut self) {
        lock(&self.0.open).sizes -= 1;
    }
}
