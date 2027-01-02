// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a selection ends, as lines to draw.

use crate::{Depth, SelectionTiles, TILE};

/// Rows of one bit per pixel.
struct Bits {
    /// Words in a row.
    stride: usize,
    size: [u32; 2],
    words: Vec<u64>,
}

impl Bits {
    fn has(&self, x: u32, y: u32) -> bool {
        // One left of or above the canvas wraps around and is off it too.
        x < self.size[0] && y < self.size[1] && self.words[y as usize * self.stride + x as usize / 64] >> (x % 64) & 1 == 1
    }
}

/// Which pixels are at least half selected.
fn inside(size: [u32; 2], depth: Depth, tiles: &SelectionTiles) -> Bits {
    const SIDE: usize = TILE as usize;
    let stride = size[0].div_ceil(TILE) as usize * SIDE / 64;
    let mut bits = Bits { stride, size, words: vec![0; stride * size[1] as usize] };
    let sample = depth.sample_bytes();
    for (&(tx, ty), tile) in tiles {
        for (y, row) in (ty as usize * SIDE..size[1] as usize).zip(tile.chunks_exact(SIDE * sample)) {
            let at = y * stride + tx as usize * SIDE / 64;
            for (word, of) in bits.words[at..][..SIDE / 64].iter_mut().zip(row.chunks_exact(64 * sample)) {
                let bit = |on: bool, n: usize| u64::from(on) << n;
                *word = match depth {
                    // The high bits of eight samples at once, multiplied next to each other.
                    Depth::U8 => of.as_chunks().0.iter().enumerate().fold(0, |w, (n, v)| {
                        let high = u64::from_le_bytes(*v) >> 7 & 0x0101_0101_0101_0101;
                        w | high.wrapping_mul(0x0102_0408_1020_4080) >> 56 << (n * 8)
                    }),
                    Depth::U16 => of.as_chunks().0.iter().enumerate().fold(0, |w, (n, v)| w | bit(u16::from_le_bytes(*v) >= 1 << 15, n)),
                    Depth::F32 => of.as_chunks().0.iter().enumerate().fold(0, |w, (n, v)| w | bit(f32::from_le_bytes(*v) >= 0.5, n)),
                };
            }
        }
    }
    // Nothing is beyond the last column, whatever the tiles say: a loop there would never end.
    let last = size[0] as usize / 64;
    if last < stride {
        for row in bits.words.chunks_exact_mut(stride) {
            row[last] &= (1 << (size[0] % 64)) - 1;
            row[last + 1..].fill(0);
        }
    }
    bits
}

/// The lines between pixels that are at least half selected and the others, as closed loops. Each is its corners
/// in order, in pixels from the top left of the canvas, with what is selected on the right of the way. The edge
/// of the canvas counts as an edge. Pixels that only touch at a corner get loops of their own.
///
/// With more than about `most` corners in all, the smallest loops are left out.
pub fn outline(size: [u32; 2], depth: Depth, tiles: &SelectionTiles, most: usize) -> Vec<Vec<[i32; 2]>> {
    let bits = inside(size, depth, tiles);
    let (mut loops, mut corners) = (vec![], 0);
    // The top edges of pixels that no loop has come along. Each loop has one.
    let mut tops = Bits { stride: bits.stride, size, words: bits.words.clone() };
    for (top, above) in tops.words[bits.stride.min(bits.words.len())..].iter_mut().zip(&bits.words) {
        *top &= !above;
    }
    for at in 0..tops.words.len() {
        while tops.words[at] != 0 {
            let x = (at % bits.stride * 64) as u32 + tops.words[at].trailing_zeros();
            let new = trace(&bits, &mut tops, [x, (at / bits.stride) as u32]);
            corners += new.len();
            loops.push(new);
            // So that noise all over a large canvas takes no more memory than this.
            if corners > most.saturating_mul(4) {
                corners = drop_smallest(&mut loops, most);
            }
        }
    }
    if corners > most {
        drop_smallest(&mut loops, most);
    }
    loops
}

fn drop_smallest(loops: &mut Vec<Vec<[i32; 2]>>, most: usize) -> usize {
    loops.sort_by_key(|l| std::cmp::Reverse(l.len()));
    let mut corners = 0;
    loops.retain(|l| {
        let fits = corners + l.len() <= most;
        corners += if fits { l.len() } else { 0 };
        fits
    });
    corners
}

/// The loop that goes right from `start`, the top left corner of a pixel whose top edge is one.
fn trace(bits: &Bits, tops: &mut Bits, start: [u32; 2]) -> Vec<[i32; 2]> {
    // Right, down, left and up: the way, and the pixels ahead on the right and on the left of it.
    const WAYS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
    const RIGHT: [[u32; 2]; 4] = [[0, 0], [1, 0], [1, 1], [0, 1]];
    let [mut x, mut y] = start;
    let mut way = 0;
    let mut out = vec![[x as i32, y as i32]];
    loop {
        if way == 0 {
            tops.words[y as usize * bits.stride + x as usize / 64] &= !(1 << (x % 64));
        }
        (x, y) = (x.wrapping_add_signed(WAYS[way][0]), y.wrapping_add_signed(WAYS[way][1]));
        let ahead = |[left, up]: [u32; 2]| bits.has(x.wrapping_sub(left), y.wrapping_sub(up));
        let turned = match (ahead(RIGHT[way]), ahead(RIGHT[(way + 3) % 4])) {
            (false, _) => (way + 1) % 4,
            (true, true) => (way + 3) % 4,
            (true, false) => way,
        };
        if turned != way {
            way = turned;
            // The start is a corner: nothing that comes from its left is still to be traced.
            if [x, y] == start && way == 0 {
                return out;
            }
            out.push([x as i32, y as i32]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: u32 = TILE;

    fn tiles(size: [u32; 2], bytes: impl Fn(u32, u32) -> Vec<u8>) -> SelectionTiles {
        let at = (0..size[1].div_ceil(SIDE)).flat_map(|ty| (0..size[0].div_ceil(SIDE)).map(move |tx| (tx, ty)));
        at.map(|(tx, ty)| ((tx, ty), (0..SIDE * SIDE).flat_map(|i| bytes(tx * SIDE + i % SIDE, ty * SIDE + i / SIDE)).collect())).collect()
    }

    fn of(size: [u32; 2], on: impl Fn(u32, u32) -> bool) -> Vec<Vec<[i32; 2]>> {
        outline(size, Depth::U8, &tiles(size, |x, y| vec![if on(x, y) { 128 } else { 127 }]), usize::MAX)
    }

    #[test]
    fn loops_go_round_what_is_selected_at_every_depth() {
        let size = [300, 270];
        let ring = |x, y| (250..260).contains(&x) && (3..265).contains(&y) && !((254..258).contains(&x) && (255..258).contains(&y));
        let want = vec![vec![[250, 3], [260, 3], [260, 265], [250, 265]], vec![[254, 258], [258, 258], [258, 255], [254, 255]]];
        assert_eq!(of(size, ring), want);
        let u16 = tiles(size, |x, y| (if ring(x, y) { 1u16 << 15 } else { (1 << 15) - 1 }).to_le_bytes().into());
        assert_eq!(outline(size, Depth::U16, &u16, 100), want);
        let f32 = tiles(size, |x, y| (if ring(x, y) { 0.5f32 } else { 0.49 }).to_le_bytes().into());
        assert_eq!(outline(size, Depth::F32, &f32, 100), want);
        assert_eq!(outline(size, Depth::F32, &f32, 4), want[..1]);
        assert_eq!(outline(size, Depth::U8, &SelectionTiles::new(), 100), [[[0; 2]; 0]; 0]);
    }

    #[test]
    fn the_canvas_edge_is_an_edge_and_corners_do_not_join() {
        assert_eq!(of([300, 2], |_, _| true), [[[0, 0], [300, 0], [300, 2], [0, 2]]]);
        assert_eq!(of([3, 2], |x, y| x == y), [[[0, 0], [1, 0], [1, 1], [0, 1]], [[1, 1], [2, 1], [2, 2], [1, 2]]]);
        let l = vec![vec![[0, 0], [1, 0], [1, 1], [3, 1], [3, 2], [0, 2]]];
        assert_eq!(of([3, 2], |x, y| x == 0 || y == 1), l);
    }

    /// Filling the loops again gives the pixels they came from.
    #[test]
    fn any_shape_can_be_made_again_from_its_loops() {
        let size = [290, 40];
        let on = |x: u32, y: u32| (x / 2 * 7919 + y * 104_729 + x * y % 13) % 7 < 3;
        let mut edges = std::collections::BTreeMap::new();
        for l in of(size, on) {
            for (a, b) in l.iter().zip(l.iter().cycle().skip(1)) {
                for y in a[1].min(b[1])..a[1].max(b[1]) {
                    *edges.entry((y, a[0])).or_insert(0) += (a[1] - b[1]).signum();
                }
            }
        }
        for y in 0..size[1] {
            let mut inside = 0;
            for x in 0..size[0] {
                inside += edges.get(&(y as i32, x as i32)).unwrap_or(&0);
                assert_eq!(inside, i32::from(on(x, y)), "{x}, {y}");
            }
        }
    }

    #[test]
    #[ignore = "measures the speed, with --release"]
    fn how_long_24_megapixels_take() {
        let size = [6000, 4000];
        let circle = |x: u32, y: u32| (x as f32 - 3000.0).hypot(y as f32 - 2000.0) < 1900.0;
        let noise = |x: u32, y: u32| (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(2_246_822_519) >> 31 == 1;
        for (name, t) in [
            ("circle", tiles(size, |x, y| vec![if circle(x, y) { 255 } else { 0 }])),
            ("noise", tiles(size, |x, y| vec![if noise(x, y) { 255 } else { 0 }])),
        ] {
            let now = std::time::Instant::now();
            let loops = outline(size, Depth::U8, &t, 1 << 18);
            println!("{name}: {:?}, {} loops, {} corners", now.elapsed(), loops.len(), loops.iter().map(Vec::len).sum::<usize>());
        }
    }
}
