// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Writes the test films as QuickTime files, and reads the parts of QuickTime and MP4 files that the suite
//! looks at. From ISO/IEC 14496-12 and Apple's QuickTime File Format.

/// Units a second for everything but sound: every usual frame rate is whole in it.
pub const SCALE: u32 = 90_000;

pub struct VideoTrack {
    pub width: u32,
    pub height: u32,
    pub avcc: Vec<u8>,
    pub colour: Option<[u8; 4]>,
    /// To be shown a quarter turn clockwise.
    pub turned: bool,
    /// When each picture shows, in the order shown, then when the last one ends.
    pub times: Vec<u32>,
    /// In the order of storage: the place in the order shown, whether it is a key picture, its data.
    pub samples: Vec<(usize, bool, Vec<u8>)>,
}

pub struct SoundTrack {
    /// `sowt` is 16-bit little endian.
    pub codec: [u8; 4],
    pub rate: u32,
    pub channels: u16,
    /// Interleaved.
    pub samples: Vec<i16>,
}

fn boxed(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let len = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = (len as u32).to_be_bytes().to_vec();
    out.extend(name);
    parts.iter().for_each(|p| out.extend(*p));
    out
}

fn words(v: impl IntoIterator<Item = u32>) -> Vec<u8> {
    v.into_iter().flat_map(u32::to_be_bytes).collect()
}

/// A count, then the entries, as most tables have it. `flags` is the version and flags in front.
fn table(name: &[u8; 4], entries: &[Vec<u32>]) -> Vec<u8> {
    boxed(name, &[&words([0, entries.len() as u32]), &words(entries.iter().flatten().copied())])
}

const UPRIGHT: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

/// Where each piece of data went, for the tests that damage it.
pub struct Written {
    pub bytes: Vec<u8>,
    /// `(start, length)` of each picture, in the order of storage.
    pub pictures: Vec<(usize, usize)>,
}

/// `index_first` puts the index before the data, so that a file cut short still opens.
pub fn write(video: Option<&VideoTrack>, sound: Option<&SoundTrack>, index_first: bool) -> Written {
    let ftyp = boxed(b"ftyp", &[b"qt  ", &words([0x200]), b"qt  "]);
    // The size of the index does not depend on the offsets in it.
    let layout = Layout::new(video, sound);
    let index = moov(video, sound, &layout, 0).len();
    let start = ftyp.len() + 8 + if index_first { index } else { 0 };
    let moov = moov(video, sound, &layout, start as u32);
    let mdat = boxed(b"mdat", &[&layout.data]);
    let parts = if index_first { [ftyp, moov, mdat] } else { [ftyp, mdat, moov] };
    let pictures = layout.pictures.iter().map(|&(at, len)| (start + at, len)).collect();
    Written { bytes: parts.concat(), pictures }
}

/// The data, with the sound cut into pieces that stand next to their pictures.
struct Layout {
    data: Vec<u8>,
    pictures: Vec<(usize, usize)>,
    /// Start, and samples in it.
    pieces: Vec<(usize, usize)>,
}

impl Layout {
    fn new(video: Option<&VideoTrack>, sound: Option<&SoundTrack>) -> Layout {
        let mut out = Layout { data: vec![], pictures: vec![], pieces: vec![] };
        let frames = sound.map_or(0, |s| s.samples.len() / s.channels as usize);
        let mut done = 0;
        let mut put = |out: &mut Layout, until: usize| {
            let Some(s) = sound else { return };
            let until = until.min(frames);
            if until > done {
                out.pieces.push((out.data.len(), until - done));
                let c = s.channels as usize;
                out.data.extend(s.samples[done * c..until * c].iter().flat_map(|v| v.to_le_bytes()));
                done = until;
            }
        };
        for (i, (_, _, data)) in video.iter().flat_map(|v| &v.samples).enumerate() {
            // A tenth of a second at a time.
            if let (Some(v), Some(s)) = (video, sound) {
                let until = u64::from(v.times[i]) * u64::from(s.rate) / u64::from(SCALE);
                let step = u64::from(s.rate / 10);
                put(&mut out, (until / step * step + step) as usize);
            }
            out.pictures.push((out.data.len(), data.len()));
            out.data.extend(data);
        }
        put(&mut out, usize::MAX);
        out
    }
}

fn moov(video: Option<&VideoTrack>, sound: Option<&SoundTrack>, layout: &Layout, start: u32) -> Vec<u8> {
    let video_length = video.and_then(|v| v.times.last().copied());
    let sound_length = sound.map(|s| (s.samples.len() / s.channels as usize) as u32);
    let sound_shown = sound.zip(sound_length).map(|(s, n)| (u64::from(n) * u64::from(SCALE)).div_ceil(s.rate.into()) as u32);
    let length = video_length.max(sound_shown).unwrap_or(0);
    let mvhd = [words([0, 0, 0, SCALE, length, 0x10000]), vec![1, 0], vec![0; 10], words(UPRIGHT), vec![0; 24], words([3])].concat();
    let video = video.map(|v| video_trak(v, layout, start)).unwrap_or_default();
    let sound = sound.map(|s| sound_trak(s, layout, start, sound_shown.unwrap_or(0))).unwrap_or_default();
    boxed(b"moov", &[&boxed(b"mvhd", &[&mvhd]), &video, &sound])
}

struct Trak {
    id: u32,
    matrix: [u32; 9],
    size: (u32, u32),
    /// In the movie's units, and where in the track it starts.
    shown: (u32, u32),
    scale: u32,
    /// In the track's units.
    length: u32,
    handler: [u8; 4],
    header: Vec<u8>,
    stbl: Vec<u8>,
}

fn trak(t: Trak) -> Vec<u8> {
    let volume = if t.handler == *b"soun" { 0x0100_0000 } else { 0 };
    let tkhd = words([7, 0, 0, t.id, 0, t.shown.0, 0, 0, 0, volume].into_iter().chain(t.matrix).chain([t.size.0 << 16, t.size.1 << 16]));
    let elst = table(b"elst", &[vec![t.shown.0, t.shown.1, 0x10000]]);
    let mdhd = words([0, 0, 0, t.scale, t.length, 0x7FFF_0000]);
    let hdlr = |kind: &[u8; 4], of: &[u8; 4]| boxed(b"hdlr", &[&words([0]), kind, of, &[0; 12], &[0]]);
    // The data is in this file.
    let dinf = boxed(b"dinf", &[&boxed(b"dref", &[&words([0, 1]), &boxed(b"url ", &[&words([1])])])]);
    let minf = boxed(b"minf", &[&t.header, &hdlr(b"dhlr", b"url "), &dinf, &t.stbl]);
    let mdia = boxed(b"mdia", &[&boxed(b"mdhd", &[&mdhd]), &hdlr(b"mhlr", &t.handler), &minf]);
    boxed(b"trak", &[&boxed(b"tkhd", &[&tkhd]), &boxed(b"edts", &[&elst]), &mdia])
}

fn video_trak(v: &VideoTrack, layout: &Layout, start: u32) -> Vec<u8> {
    let count = v.samples.len();
    let length = v.times[count];
    // Pictures are decoded at the times of the order shown, and shown late enough that each has been
    // decoded by then. The edit list takes that delay out again.
    let late = v.samples.iter().enumerate().map(|(i, s)| v.times[i].saturating_sub(v.times[s.0])).max().unwrap_or(0);
    let stts: Vec<_> = (0..count).map(|i| vec![1, v.times[i + 1] - v.times[i]]).collect();
    let ctts: Vec<_> = v.samples.iter().enumerate().map(|(i, s)| vec![1, v.times[s.0] + late - v.times[i]]).collect();
    let stss: Vec<_> = v.samples.iter().enumerate().filter(|(_, s)| s.1).map(|(i, _)| vec![i as u32 + 1]).collect();
    let stsz = boxed(b"stsz", &[&words([0, 0, count as u32]), &words(layout.pictures.iter().map(|p| p.1 as u32))]);
    let stco: Vec<_> = layout.pictures.iter().map(|p| vec![start + p.0 as u32]).collect();
    let colr = v.colour.map(|[p, t, m, full]| boxed(b"colr", &[b"nclx", &[0, p, 0, t, 0, m, full << 7]])).unwrap_or_default();
    let size = [(v.width as u16).to_be_bytes(), (v.height as u16).to_be_bytes()].concat();
    let entry = boxed(
        b"avc1",
        &[
            &[0, 0, 0, 0, 0, 0, 0, 1],
            &[0; 16],
            &size,
            &words([0x48_0000, 0x48_0000, 0]),
            &[0, 1],
            &[0; 32],
            &[0, 24, 0xFF, 0xFF],
            &boxed(b"avcC", &[&v.avcc]),
            &colr,
        ],
    );
    let stbl = boxed(
        b"stbl",
        &[
            &boxed(b"stsd", &[&words([0, 1]), &entry]),
            &table(b"stts", &stts),
            &table(b"ctts", &ctts),
            &table(b"stss", &stss),
            &table(b"stsc", &[vec![1, 1, 1]]),
            &stsz,
            &table(b"stco", &stco),
        ],
    );
    let clockwise = [0, 0x10000, 0, 0xFFFF_0000, 0, 0, v.height << 16, 0, 0x4000_0000];
    trak(Trak {
        id: 1,
        matrix: if v.turned { clockwise } else { UPRIGHT },
        size: (v.width, v.height),
        shown: (length, late),
        scale: SCALE,
        length,
        handler: *b"vide",
        header: boxed(b"vmhd", &[&words([1, 0, 0])]),
        stbl,
    })
}

fn sound_trak(s: &SoundTrack, layout: &Layout, start: u32, shown: u32) -> Vec<u8> {
    let count = (s.samples.len() / s.channels as usize) as u32;
    let stsc: Vec<_> = layout.pieces.iter().enumerate().map(|(i, p)| vec![i as u32 + 1, p.1 as u32, 1]).collect();
    let stco: Vec<_> = layout.pieces.iter().map(|p| vec![start + p.0 as u32]).collect();
    let shape = [s.channels.to_be_bytes(), 16u16.to_be_bytes(), [0; 2], [0; 2]].concat();
    let entry = boxed(&s.codec, &[&[0, 0, 0, 0, 0, 0, 0, 1], &[0; 8], &shape, &words([s.rate << 16])]);
    let stbl = boxed(
        b"stbl",
        &[
            &boxed(b"stsd", &[&words([0, 1]), &entry]),
            &table(b"stts", &[vec![count, 1]]),
            &table(b"stsc", &stsc),
            &boxed(b"stsz", &[&words([0, u32::from(s.channels) * 2, count])]),
            &table(b"stco", &stco),
        ],
    );
    trak(Trak {
        id: 2,
        matrix: UPRIGHT,
        size: (0, 0),
        shown: (shown, 0),
        scale: s.rate,
        length: count,
        handler: *b"soun",
        header: boxed(b"smhd", &[&words([0, 0])]),
        stbl,
    })
}

/// A track of a file, as its index describes it.
#[derive(Debug, Default)]
pub struct TrackIndex {
    /// `vide`, `soun` or something else.
    pub kind: [u8; 4],
    pub codec: [u8; 4],
    pub scale: u32,
    /// Where its first moment is, in its own units.
    pub skip: i64,
    pub turned: bool,
    /// Pictures only.
    pub size: (u32, u32),
    pub colour: Option<[u8; 4]>,
    /// Sound only.
    pub channels: u16,
    pub samples: Vec<Sample>,
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub at: u64,
    pub len: u32,
    /// When it is decoded and shown, in the track's units, and for how long.
    pub decode: i64,
    pub show: i64,
    pub lasts: u32,
    pub key: bool,
}

type Res<T> = Result<T, String>;

fn u32_at(b: &[u8], at: usize) -> Res<u32> {
    b.get(at..).and_then(|b| b.first_chunk()).map(|b| u32::from_be_bytes(*b)).ok_or_else(|| "the index ends early".into())
}

fn u16_at(b: &[u8], at: usize) -> Res<u16> {
    b.get(at..).and_then(|b| b.first_chunk()).map(|b| u16::from_be_bytes(*b)).ok_or_else(|| "the index ends early".into())
}

/// The boxes in `b`. The last one may reach past its end, as in a file cut short.
fn boxes(b: &[u8]) -> Res<Vec<([u8; 4], &[u8])>> {
    let (mut out, mut at) = (vec![], 0);
    while at + 8 <= b.len() {
        let name = *b[at + 4..].first_chunk().ok_or("the file ends early")?;
        let (head, len) = match u32_at(b, at)? {
            0 => (8, b.len() - at),
            1 => (16, (u64::from(u32_at(b, at + 8)?) << 32 | u64::from(u32_at(b, at + 12)?)) as usize),
            n => (8, n as usize),
        };
        if len < head {
            return Err("this is not a QuickTime or MP4 file".into());
        }
        let end = at.saturating_add(len);
        out.push((name, b.get(at + head..end.min(b.len())).unwrap_or(&[])));
        at = end;
    }
    Ok(out)
}

fn child<'a>(b: &'a [u8], path: &[&[u8; 4]]) -> Res<Option<&'a [u8]>> {
    let mut b = b;
    for name in path {
        match boxes(b)?.into_iter().find(|(n, _)| n == *name) {
            Some((_, inner)) => b = inner,
            None => return Ok(None),
        }
    }
    Ok(Some(b))
}

/// Rows of `width` numbers after a count.
fn rows(b: Option<&[u8]>, width: usize) -> Res<Vec<Vec<u32>>> {
    let Some(b) = b else { return Ok(vec![]) };
    let count = u32_at(b, 4)? as usize;
    if b.len() < 8 + count.saturating_mul(width * 4) {
        return Err("the index ends early".into());
    }
    (0..count).map(|i| (0..width).map(|k| u32_at(b, 8 + (i * width + k) * 4)).collect()).collect()
}

/// The tracks of a file.
pub fn read(file: &[u8]) -> Res<Vec<TrackIndex>> {
    let moov = child(file, &[b"moov"])?.ok_or("the file has no index")?;
    boxes(moov)?.into_iter().filter(|(n, _)| n == b"trak").map(|(_, t)| read_track(t)).collect()
}

fn read_track(trak: &[u8]) -> Res<TrackIndex> {
    let need = |path: &[&[u8; 4]]| child(trak, path)?.ok_or_else(|| format!("the index has no {path:?}"));
    let hdlr = need(&[b"mdia", b"hdlr"])?;
    let mdhd = need(&[b"mdia", b"mdhd"])?;
    let mut t = TrackIndex {
        kind: *hdlr.get(8..).and_then(|h| h.first_chunk()).ok_or("the index ends early")?,
        scale: u32_at(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 })?,
        ..TrackIndex::default()
    };
    let tkhd = need(&[b"tkhd"])?;
    t.turned = u32_at(tkhd, if tkhd.first() == Some(&1) { 52 } else { 40 } + 4)? == 0x10000;
    if let Some(elst) = child(trak, &[b"edts", b"elst"])? {
        let long = elst.first() == Some(&1);
        // An empty edit in front would have -1.
        t.skip = i64::from(if long { u32_at(elst, 8 + 12)? } else { u32_at(elst, 8 + 4)? } as i32).max(0);
    }
    let table = |name: &[u8; 4]| child(trak, &[b"mdia", b"minf", b"stbl", name]);
    let stsd = table(b"stsd")?.ok_or("the index has no codec")?;
    let (codec, entry) = *boxes(stsd.get(8..).unwrap_or(&[]))?.first().ok_or("the index has no codec")?;
    t.codec = codec;
    if t.kind == *b"vide" {
        t.size = (u16_at(entry, 24)?.into(), u16_at(entry, 26)?.into());
        if let Some(colr) = child(entry.get(78..).unwrap_or(&[]), &[b"colr"])?.filter(|c| c.starts_with(b"ncl")) {
            let full = if colr.starts_with(b"nclx") { colr.get(10).map_or(0, |b| b >> 7) } else { 0 };
            t.colour = Some([u16_at(colr, 4)? as u8, u16_at(colr, 6)? as u8, u16_at(colr, 8)? as u8, full]);
        }
    } else if t.kind == *b"soun" {
        t.channels = u16_at(entry, 16)?;
    }

    let stsz = table(b"stsz")?.ok_or("the index has no sizes")?;
    let (each, count) = (u32_at(stsz, 4)?, u32_at(stsz, 8)?);
    if count > 1 << 24 {
        return Err("the index has too many samples".into());
    }
    let sizes: Vec<u32> = (0..count as usize).map(|i| if each > 0 { Ok(each) } else { u32_at(stsz, 12 + i * 4) }).collect::<Res<_>>()?;
    let mut chunks: Vec<u64> = rows(table(b"stco")?, 1)?.iter().map(|r| r[0].into()).collect();
    chunks.extend(rows(table(b"co64")?, 2)?.iter().map(|r| u64::from(r[0]) << 32 | u64::from(r[1])));
    let runs = rows(table(b"stsc")?, 3)?;
    let mut sizes = sizes.into_iter();
    for (i, &start) in chunks.iter().enumerate() {
        let per = runs.iter().rev().find(|r| r[0] as usize <= i + 1).map_or(0, |r| r[1]);
        let mut at = start;
        for len in sizes.by_ref().take(per as usize) {
            t.samples.push(Sample { at, len, decode: 0, show: 0, lasts: 0, key: true });
            at += u64::from(len);
        }
    }
    let spread = |rows: Vec<Vec<u32>>| rows.into_iter().flat_map(|r| std::iter::repeat_n(r[1], r[0].min(1 << 24) as usize));
    let mut decode = 0;
    for (s, lasts) in t.samples.iter_mut().zip(spread(rows(table(b"stts")?, 2)?)) {
        (s.decode, s.show, s.lasts) = (decode, decode - t.skip, lasts);
        decode += i64::from(lasts);
    }
    for (s, offset) in t.samples.iter_mut().zip(spread(rows(table(b"ctts")?, 2)?)) {
        // Signed in newer files.
        s.show += i64::from(offset as i32);
    }
    let keys = table(b"stss")?;
    if keys.is_some() {
        let keys: std::collections::HashSet<_> = rows(keys, 1)?.into_iter().map(|r| r[0] as usize).collect();
        t.samples.iter_mut().enumerate().for_each(|(i, s)| s.key = keys.contains(&(i + 1)));
    }
    Ok(t)
}
