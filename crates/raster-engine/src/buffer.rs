// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lists of numbers whose memory is used again.
//!
//! A tile takes hundreds of short-lived lists. Asking the system for each costs little on some
//! systems and a multiple of the arithmetic on others: one that hands memory back at once has to
//! clear every page of it again. So each thread keeps what it is done with.

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};

/// What a thread keeps at most, in numbers: 8 MiB, about eight tiles.
const KEPT: usize = 2 << 20;

thread_local! {
    static SPARE: RefCell<Spare> = const { RefCell::new(Spare { lists: vec![], kept: 0 }) };
}

struct Spare {
    lists: Vec<Vec<f32>>,
    /// Their capacity, all together.
    kept: usize,
}

/// A `Vec<f32>` that goes back to its thread's spare ones.
#[derive(Debug)]
pub struct Buffer(Vec<f32>);

impl Buffer {
    /// An empty one with room for `len` numbers.
    pub fn with_room(len: usize) -> Buffer {
        let mut out = Buffer::spare(len);
        out.clear();
        out
    }

    /// One with room for `len` numbers, and for less than twice as many, with whatever is in it.
    fn spare(len: usize) -> Buffer {
        let spare = SPARE.try_with(|spare| {
            let spare = &mut *spare.borrow_mut();
            // The last one in is the likeliest to be in the processor's cache.
            let at = spare.lists.iter().rposition(|l| (len..2 * len.max(1)).contains(&l.capacity()))?;
            let list = spare.lists.remove(at);
            spare.kept -= list.capacity();
            Some(list)
        });
        Buffer(spare.ok().flatten().unwrap_or_else(|| Vec::with_capacity(len)))
    }

    /// `len` numbers of any value, for a caller that writes them all. Saves clearing them.
    pub fn of_any(len: usize) -> Buffer {
        let mut out = Buffer::spare(len);
        out.resize(len, 0.0);
        out
    }

    pub fn filled(len: usize, value: f32) -> Buffer {
        let mut out = Buffer::with_room(len);
        out.resize(len, value);
        out
    }

    pub fn copy_of(values: &[f32]) -> Buffer {
        let mut out = Buffer::with_room(values.len());
        out.extend_from_slice(values);
        out
    }

    /// The memory it takes, used or not.
    pub fn bytes(&self) -> usize {
        self.0.capacity() * size_of::<f32>()
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        let list = std::mem::take(&mut self.0);
        // Fails only while the thread ends, and then the list is just freed.
        let _ = SPARE.try_with(|spare| {
            let spare = &mut *spare.borrow_mut();
            if list.capacity() > 0 && spare.kept + list.capacity() <= KEPT {
                spare.kept += list.capacity();
                spare.lists.push(list);
            }
        });
    }
}

impl Clone for Buffer {
    fn clone(&self) -> Buffer {
        Buffer::copy_of(self)
    }
}

impl Deref for Buffer {
    type Target = Vec<f32>;
    fn deref(&self) -> &Vec<f32> {
        &self.0
    }
}

impl DerefMut for Buffer {
    fn deref_mut(&mut self) -> &mut Vec<f32> {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept() -> usize {
        SPARE.with(|s| {
            let s = s.borrow();
            assert_eq!(s.kept, s.lists.iter().map(Vec::capacity).sum::<usize>());
            s.kept
        })
    }

    #[test]
    fn memory_is_used_again_and_nothing_of_what_was_in_it() {
        let first = Buffer::filled(1000, 7.0);
        let at = first.as_ptr();
        drop(first);
        let again = Buffer::filled(600, 0.0);
        assert_eq!((again.as_ptr(), again.len(), kept()), (at, 600, 0));
        assert!(again.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn a_much_larger_one_is_not_wasted_on_a_few_numbers() {
        drop(Buffer::filled(1000, 0.0));
        let small = Buffer::filled(10, 0.0);
        assert!(small.bytes() < 1000 && kept() >= 1000);
    }

    #[test]
    fn a_thread_keeps_a_limited_amount() {
        drop((0..20).map(|_| Buffer::with_room(KEPT / 8)).collect::<Vec<_>>());
        assert!(kept() <= KEPT);
        drop(Buffer::with_room(KEPT + 1));
        assert!(kept() <= KEPT);
    }
}
