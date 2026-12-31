// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Just enough H.264 to make test films without an encoder, and to read them back. From ITU-T H.264.
//!
//! Every block is either stored as it is (`I_PCM`), so each decoder has to show the exact same samples, or,
//! in a P picture, copied from the last reference picture (`P_Skip`). So a decoder that starts anywhere but
//! at a key picture shows garbage. Groups run I B P B P: pictures are stored in another order than shown.

/// 8-bit 4:2:0, both sides multiples of 16.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Yuv {
    pub width: usize,
    pub height: usize,
    /// Luma, then Cb and Cr at half the size.
    pub planes: [Vec<u8>; 3],
}

impl Yuv {
    pub fn new(width: usize, height: usize) -> Yuv {
        assert!(width.is_multiple_of(16) && height.is_multiple_of(16), "{width} x {height}");
        Yuv { width, height, planes: [vec![16; width * height], vec![128; width * height / 4], vec![128; width * height / 4]] }
    }

    pub fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let c = y / 2 * (self.width / 2) + x / 2;
        [self.planes[0][y * self.width + x], self.planes[1][c], self.planes[2][c]]
    }

    fn blocks(&self) -> usize {
        self.width / 16 * (self.height / 16)
    }

    /// The rows of block `n`: 16 of luma, then 8 of each colour, as ranges of a plane.
    fn rows(&self, n: usize) -> impl Iterator<Item = (usize, std::ops::Range<usize>)> + use<> {
        let (width, bx, by) = (self.width, n % (self.width / 16), n / (self.width / 16));
        [(0, 16, width), (1, 8, width / 2), (2, 8, width / 2)].into_iter().flat_map(move |(plane, side, stride)| {
            (0..side).map(move |row| {
                let start = (by * side + row) * stride + bx * side;
                (plane, start..start + side)
            })
        })
    }

    /// Fills block `n` with one colour.
    pub fn fill(&mut self, n: usize, colour: [u8; 3]) {
        for (plane, at) in self.rows(n) {
            self.planes[plane][at].fill(colour[plane]);
        }
    }

    fn same_block(&self, o: &Yuv, n: usize) -> bool {
        self.rows(n).all(|(p, at)| self.planes[p][at.clone()] == o.planes[p][at])
    }
}

/// An encoded picture, in the order of storage.
pub struct Coded {
    /// Its place in the order shown.
    pub shown: usize,
    pub key: bool,
    /// NAL units, each after its length in 4 bytes.
    pub data: Vec<u8>,
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    /// Bits used in the last byte; 0 if it is full.
    used: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for i in (0..count).rev() {
            if self.used == 0 {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().expect("pushed above") |= ((value >> i & 1) as u8) << (7 - self.used);
            self.used = (self.used + 1) % 8;
        }
    }

    /// `ue(v)`. `se(v)` is only ever 0 here, which is the same bit.
    fn ue(&mut self, value: u32) {
        let v = value + 1;
        let len = 32 - v.leading_zeros();
        self.put(0, len - 1);
        self.put(v, len);
    }

    /// A NAL unit: the stop bit, and a 3 wherever the bytes would look like a start code.
    fn nal(mut self, header: u8) -> Vec<u8> {
        self.put(1, 1);
        let mut out = vec![header];
        let mut zeros = 0;
        for b in self.bytes {
            if zeros == 2 && b <= 3 {
                out.push(3);
                zeros = 0;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            out.push(b);
        }
        out
    }
}

/// The parameter sets as an `avcC` box holds them. `colour` is primaries, transfer function, matrix and
/// full range flag; `None` leaves it unspecified.
pub fn avcc(width: usize, height: usize, colour: Option<[u8; 4]>) -> Vec<u8> {
    let mut b = Bits::default();
    // Main profile, level 3.
    [77, 0, 30].into_iter().for_each(|v| b.put(v, 8));
    // Set 0, 4 bits of frame number, order of display as 8 bits, 2 reference pictures.
    [0, 0, 0, 4, 2].into_iter().for_each(|v| b.ue(v));
    b.put(0, 1);
    b.ue(width as u32 / 16 - 1);
    b.ue(height as u32 / 16 - 1);
    // Whole frames, 8 x 8 inference, no cropping, and extra data follows.
    b.put(0b1101, 4);
    // No shape of pixels, no overscan.
    b.put(0, 2);
    b.put(colour.is_some().into(), 1);
    if let Some([primaries, transfer, matrix, full]) = colour {
        b.put(5, 3);
        b.put(full.into(), 1);
        b.put(1, 1);
        [primaries, transfer, matrix].into_iter().for_each(|v| b.put(v.into(), 8));
    }
    // No place of colour samples, timing, buffer models or picture structure, but limits on reordering.
    b.put(0b000001, 6);
    b.put(1, 1);
    // One picture may wait for another, two are kept.
    [0, 0, 10, 10, 1, 2].into_iter().for_each(|v| b.ue(v));
    let sps = b.nal(0x67);

    let mut b = Bits::default();
    b.ue(0);
    b.ue(0);
    b.put(0, 2);
    // One slice group, one reference picture each way.
    [0, 0, 0].into_iter().for_each(|v| b.ue(v));
    // No weights; the three quantisers are 0.
    b.put(0, 3);
    [0, 0, 0].into_iter().for_each(|v| b.ue(v));
    // The deblocking filter can be turned off per slice.
    b.put(0b100, 3);
    let pps = b.nal(0x68);

    let mut out = vec![1, 77, 0, 30, 0xFF, 0xE1];
    for (i, set) in [sps, pps].into_iter().enumerate() {
        if i == 1 {
            out.push(1);
        }
        out.extend((set.len() as u16).to_be_bytes());
        out.extend(set);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    I,
    P,
    B,
}

/// `film` is in the order shown, with a key picture every `group` pictures.
pub fn encode(film: &[Yuv], group: usize) -> Vec<Coded> {
    let mut out = vec![];
    for (g, pictures) in film.chunks(group).enumerate() {
        let mut order = vec![(0, Kind::I)];
        for pair in (1..pictures.len()).collect::<Vec<_>>().chunks(2) {
            match *pair {
                [b, p] => order.extend([(p, Kind::P), (b, Kind::B)]),
                [p] => order.push((p, Kind::P)),
                _ => {}
            }
        }
        // Reference pictures so far in the group, and the last of them.
        let (mut refs, mut last) = (0, None);
        for (i, kind) in order {
            let data = slice(&pictures[i], kind, g, refs, i, last);
            out.push(Coded { shown: g * group + i, key: kind == Kind::I, data });
            if kind != Kind::B {
                refs += 1;
                last = Some(&pictures[i]);
            }
        }
    }
    out
}

fn slice(picture: &Yuv, kind: Kind, group: usize, refs: u32, shown: usize, last: Option<&Yuv>) -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0);
    b.ue(match kind {
        Kind::P => 5,
        Kind::B => 6,
        Kind::I => 7,
    });
    b.ue(0);
    b.put(refs % 16, 4);
    if kind == Kind::I {
        b.ue(group as u32 % 2);
    }
    b.put(shown as u32 * 2 % 256, 8);
    match kind {
        // References as they come, one of them.
        Kind::P => b.put(0, 2),
        // Spatial prediction, and the same for both directions.
        Kind::B => b.put(0b1000, 4),
        Kind::I => {}
    }
    match kind {
        Kind::I => b.put(0, 2),
        Kind::P => b.put(0, 1),
        Kind::B => {}
    }
    b.ue(0);
    // No deblocking filter.
    b.ue(1);
    let mut skipped = 0;
    for n in 0..picture.blocks() {
        if kind == Kind::P && last.is_some_and(|l| l.same_block(picture, n)) {
            skipped += 1;
            continue;
        }
        if kind != Kind::I {
            b.ue(skipped);
            skipped = 0;
        }
        b.ue(match kind {
            Kind::I => 25,
            Kind::P => 5 + 25,
            Kind::B => 23 + 25,
        });
        b.used = 0;
        for (plane, at) in picture.rows(n) {
            b.bytes.extend(&picture.planes[plane][at]);
        }
    }
    if skipped > 0 {
        b.ue(skipped);
    }
    let nal = b.nal(match kind {
        Kind::I => 0x65,
        Kind::P => 0x61,
        Kind::B => 0x01,
    });
    let mut out = (nal.len() as u32).to_be_bytes().to_vec();
    out.extend(nal);
    out
}

/// Reads films made by [`encode`] and nothing else.
pub struct Decoder {
    last: Yuv,
}

struct Reader {
    bytes: Vec<u8>,
    at: usize,
}

type Res<T> = Result<T, String>;

impl Reader {
    fn bits(&mut self, count: u32) -> Res<u32> {
        let mut v = 0;
        for _ in 0..count {
            let byte = self.bytes.get(self.at / 8).ok_or("the picture ends early")?;
            v = v << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Ok(v)
    }

    fn ue(&mut self) -> Res<u32> {
        let mut zeros = 0;
        while self.bits(1)? == 0 {
            zeros += 1;
            if zeros > 20 {
                return Err("a number is too long".into());
            }
        }
        Ok((1 << zeros) - 1 + self.bits(zeros)?)
    }

    fn take(&mut self, count: usize) -> Res<&[u8]> {
        let start = self.at.div_ceil(8);
        self.at = (start + count) * 8;
        self.bytes.get(start..start + count).ok_or_else(|| "the picture ends early".into())
    }

    /// Whether only the stop bit is left.
    fn at_end(&self) -> bool {
        let last = self.bytes.len() * 8;
        let stop = self.bytes.last().map_or(0, |b| b.trailing_zeros() as usize + 1);
        self.at + stop >= last
    }
}

impl Decoder {
    /// A decoder that has seen no key picture yet.
    pub fn new(width: usize, height: usize) -> Decoder {
        Decoder { last: Yuv::new(width, height) }
    }

    pub fn decode(&mut self, data: &[u8]) -> Res<Yuv> {
        let (len, nal) = data.split_first_chunk::<4>().ok_or("no picture")?;
        if u32::from_be_bytes(*len) as usize != nal.len() || nal.is_empty() {
            return Err("the length of the picture is wrong".into());
        }
        let kind = match nal[0] {
            0x65 => Kind::I,
            0x61 => Kind::P,
            0x01 => Kind::B,
            other => return Err(format!("unknown unit {other:#x}")),
        };
        let mut bytes = Vec::with_capacity(nal.len());
        let mut zeros = 0;
        for &b in &nal[1..] {
            if zeros == 2 && b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            bytes.push(b);
        }
        let mut r = Reader { bytes, at: 0 };
        if (r.ue()?, r.ue()?, r.ue()?)
            != (
                0,
                if kind == Kind::I {
                    7
                } else if kind == Kind::P {
                    5
                } else {
                    6
                },
                0,
            )
        {
            return Err("not a slice of a test film".into());
        }
        r.bits(4)?;
        if kind == Kind::I {
            r.ue()?;
        }
        r.bits(match kind {
            Kind::I => 8 + 2,
            Kind::P => 8 + 2 + 1,
            Kind::B => 8 + 4,
        })?;
        r.ue()?;
        r.ue()?;
        let mut picture = self.last.clone();
        let mut n = 0;
        while n < picture.blocks() {
            if kind != Kind::I {
                n += r.ue()? as usize;
                if r.at_end() {
                    break;
                }
            }
            let want = match kind {
                Kind::I => 25,
                Kind::P => 30,
                Kind::B => 48,
            };
            if n >= picture.blocks() || r.ue()? != want {
                return Err("a block is damaged".into());
            }
            for (plane, at) in picture.rows(n) {
                let row = r.take(at.len())?;
                picture.planes[plane][at].copy_from_slice(row);
            }
            n += 1;
        }
        if n != picture.blocks() {
            return Err("blocks are missing".into());
        }
        if kind != Kind::B {
            self.last = picture.clone();
        }
        Ok(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn films_come_back_in_the_order_stored() {
        let film: Vec<Yuv> = (0..11)
            .map(|n| {
                let mut p = Yuv::new(48, 32);
                // Zeros, so that the bytes that look like start codes are tried too.
                p.fill(0, [0, 0, 0]);
                p.fill(1 + n % 5, [n as u8 * 20, 1, 255]);
                p
            })
            .collect();
        let coded = encode(&film, 6);
        assert_eq!(coded.iter().map(|c| c.shown).collect::<Vec<_>>(), [0, 2, 1, 4, 3, 5, 6, 8, 7, 10, 9]);
        assert_eq!(coded.iter().filter(|c| c.key).map(|c| c.shown).collect::<Vec<_>>(), [0, 6]);
        let mut d = Decoder::new(48, 32);
        for c in &coded {
            assert_eq!(d.decode(&c.data).unwrap(), film[c.shown], "picture {}", c.shown);
        }
        let from_the_middle = Decoder::new(48, 32).decode(&coded[3].data).unwrap();
        assert_ne!(from_the_middle, film[4], "it needs the pictures before it");
        for cut in [0, 3, 5, 100] {
            assert!(d.decode(&coded[0].data[..cut]).is_err());
        }
        assert!(d.decode(&vec![0xA5; 5000]).is_err());
    }
}
