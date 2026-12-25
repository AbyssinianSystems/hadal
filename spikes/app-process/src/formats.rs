//! Which message formats let hadal and an app differ in version.

use crate::host::{App, Event};
use crate::link::{Format, Message};
use crate::messages::{Drag, Picture, Slot, Tile, ToApp, ToAppKind, ToHost, ToHostKind};
use serde::{Deserialize, Serialize};
use std::hint::black_box;
use std::time::{Duration, Instant};

/// What one side was built with. `Plain` is the old one.
macro_rules! shape {
    ($name:ident { $($(#[$meta:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
        #[serde(default)]
        struct $name { $($(#[$meta])* $field: $ty),* }
    };
}

shape!(Plain {
    #[prost(uint32, tag = "1")]
    x: u32,
    #[prost(uint32, tag = "2")]
    y: u32
});
shape!(AddedLast {
    #[prost(uint32, tag = "1")]
    x: u32,
    #[prost(uint32, tag = "2")]
    y: u32,
    #[prost(uint32, tag = "3")]
    extra: u32
});
shape!(AddedBetween {
    #[prost(uint32, tag = "1")]
    x: u32,
    #[prost(uint32, tag = "3")]
    extra: u32,
    #[prost(uint32, tag = "2")]
    y: u32
});
shape!(Wider {
    #[prost(uint64, tag = "1")]
    x: u64,
    #[prost(uint32, tag = "2")]
    y: u32
});
shape!(Renamed {
    #[prost(uint32, tag = "1")]
    left: u32,
    #[prost(uint32, tag = "2")]
    y: u32
});

#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
struct OldKinds {
    #[prost(oneof = "OldKind", tags = "1")]
    kind: Option<OldKind>,
}
#[derive(Clone, PartialEq, prost::Oneof, Serialize, Deserialize)]
enum OldKind {
    #[prost(message, tag = "1")]
    Move(Plain),
}
#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
struct NewKinds {
    #[prost(oneof = "NewKind", tags = "1, 2")]
    kind: Option<NewKind>,
}
#[derive(Clone, PartialEq, prost::Oneof, Serialize, Deserialize)]
enum NewKind {
    #[prost(message, tag = "1")]
    Move(Plain),
    #[prost(message, tag = "2")]
    Pause(Plain),
}

/// Sends `sent` to a side that knows `R`, and says whether it got what it should.
fn cross<S: Message, R: Message + PartialEq>(f: Format, sent: &S, want: &R) -> &'static str {
    match f.decode::<R>(&f.encode(sent)) {
        Ok(got) if got == *want => "works",
        Ok(_) => "WRONG VALUES",
        Err(_) => "refused",
    }
}

fn table() -> Vec<(&'static str, [&'static str; 4])> {
    let plain = Plain { x: 700, y: 9 };
    let row = |name, f: &dyn Fn(Format) -> &'static str| (name, Format::ALL.map(f));
    vec![
        row("New field at the end, old side reads", &|f| cross(f, &AddedLast { x: 700, y: 9, extra: 5 }, &plain)),
        row("New field at the end, new side reads", &|f| cross(f, &plain, &AddedLast { x: 700, y: 9, extra: 0 })),
        row("New field in between, old side reads", &|f| cross(f, &AddedBetween { x: 700, y: 9, extra: 5 }, &plain)),
        row("New field in between, new side reads", &|f| cross(f, &plain, &AddedBetween { x: 700, y: 9, extra: 0 })),
        row("New kind of message, old side reads", &|f| {
            cross(f, &NewKinds { kind: Some(NewKind::Pause(plain.clone())) }, &OldKinds { kind: None })
        }),
        row("Wider number (32 to 64 bits), new side reads", &|f| cross(f, &plain, &Wider { x: 700, y: 9 })),
        row("Renamed field, new side reads", &|f| cross(f, &plain, &Renamed { left: 700, y: 9 })),
    ]
}

/// Runs the old program of Tyrian under this, the new, hadal.
fn old_app(f: Format) -> Result<String, String> {
    let mut app = App::separate("app-old", "tyrian", f)?;
    let mut pictures = 0;
    let mut sent = 0;
    loop {
        match app.event(Duration::from_secs(20)) {
            Some(Event::Opened { size, .. }) if size == crate::session::CANVAS => {}
            Some(Event::Picture { seq, .. }) if seq == sent => {
                pictures += 1;
                let App::Separate(s) = &mut app else { unreachable!() };
                if sent == 10 {
                    return if s.unreadable.is_empty() { Ok(format!("{pictures} of 11 pictures")) } else { Err(s.unreadable.join("; ")) };
                }
                // It does not know this one.
                s.pause(false);
                sent += 1;
                app.drag(sent, [sent as f32 / 10.0, 0.5, 0.8]);
            }
            Some(other) => return Err(format!("{other:?}")),
            None => return Err("no answer in 20 s".into()),
        }
    }
}

fn cost(f: Format, m: &(impl Message + PartialEq)) -> (usize, f64) {
    const TIMES: u32 = 20_000;
    let bytes = f.encode(m).len();
    let start = Instant::now();
    for _ in 0..TIMES {
        let sent = f.encode(black_box(m));
        black_box(decode_like(f, &sent, m));
    }
    (bytes, start.elapsed().as_secs_f64() * 1e6 / f64::from(TIMES))
}

fn decode_like<M: Message>(f: Format, b: &[u8], _: &M) -> M {
    f.decode(b).expect("its own message")
}

/// Fails if a format that promises to cope did not.
pub fn run() -> bool {
    let line = |cells: Vec<String>| println!("| {} |", cells.join(" | "));
    let head = |first: &str| {
        line(std::iter::once(first).chain(Format::ALL.map(Format::name)).map(String::from).collect());
        println!("|{}", " --- |".repeat(5));
    };
    println!("## Messages from another version\n");
    head("Change");
    for (name, cells) in table() {
        line(std::iter::once(name).chain(cells).map(String::from).collect());
    }

    println!("\n## An old Tyrian under a new hadal\n");
    println!("Its program has no `pressure`, `needs` or `note`, and does not know `Pause`.\n");
    println!("| Format | Result |\n| --- | --- |");
    let mut ok = true;
    for f in Format::ALL {
        let r = old_app(f);
        ok &= f == Format::Postcard || r.is_ok();
        println!("| {} | {} |", f.name(), r.map_or_else(|e| format!("does not work: {e}"), |r| format!("works, {r}")));
    }

    let slot = |i| Slot { slot: i, generation: 1000 + i };
    let drag = Drag { seq: 5000, x: 0.61, y: 0.37, pressure: Some(0.8), free: (0..4).map(slot).collect() };
    let drag = ToApp { kind: Some(ToAppKind::Drag(drag)) };
    let tiles = (0..135).map(|i| Tile { x: i % 15, y: i / 15, at: Some(slot(i)) }).collect();
    let picture = ToHost { kind: Some(ToHostKind::Picture(Picture { seq: 5000, tiles, note: "drawn".into() })) };
    println!("\n## Cost of a message, written and read\n");
    println!("| Format | Pointer move | Picture of 135 tiles (the pixels go apart) |\n| --- | --- | --- |");
    for f in Format::ALL {
        let ((a, at), (b, bt)) = (cost(f, &drag), cost(f, &picture));
        println!("| {} | {a} bytes, {at:.2} µs | {b} bytes, {bt:.1} µs |", f.name());
    }
    ok
}
