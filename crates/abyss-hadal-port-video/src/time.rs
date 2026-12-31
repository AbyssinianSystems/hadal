// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Exact time. Frame rates such as 30000/1001 have no exact decimal, and a cut that is off by a
//! rounding error shows the wrong picture.

use port_harness::PortError;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::ops::{Add, Sub};

/// The largest number either side of a [`Rate`]. With [`MAX_TIME`] it keeps the sums in [`Seconds`]
/// far from the end of `i128`.
pub const MAX_RATE: u32 = 1 << 24;

/// The largest [`Time::value`], either way.
pub const MAX_TIME: i64 = 1 << 40;

/// So many per second: `num / den`. NTSC video is 30000/1001.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Rate {
    pub const fn new(num: u32, den: u32) -> Rate {
        Rate { num, den }
    }

    pub fn validate(self) -> Result<(), PortError> {
        let fits = |v: u32| (1..=MAX_RATE).contains(&v);
        if fits(self.num) && fits(self.den) {
            return Ok(());
        }
        Err(PortError::InvalidRequest(format!("the rate {}/{} is not made of numbers from 1 to {MAX_RATE}", self.num, self.den)))
    }
}

/// `value / rate` seconds, as OpenTimelineIO's `RationalTime` has it. A file's own time base makes any
/// position in it exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Time {
    pub value: i64,
    pub rate: Rate,
}

impl Time {
    pub const ZERO: Time = Time::new(0, Rate::new(1, 1));

    pub const fn new(value: i64, rate: Rate) -> Time {
        Time { value, rate }
    }

    pub fn validate(self) -> Result<(), PortError> {
        self.rate.validate()?;
        if self.value.abs_diff(0) > MAX_TIME as u64 {
            return Err(PortError::InvalidRequest(format!("the time {} is past {MAX_TIME}", self.value)));
        }
        Ok(())
    }

    pub fn seconds(self) -> Seconds {
        Seconds { num: i128::from(self.value) * i128::from(self.rate.den), den: i128::from(self.rate.num) }
    }
}

/// An exact number of seconds, for sums and comparisons. Not on the wire. Good for the sum of a valid
/// [`Time`] and a position on a timeline, compared with any time stamp of a file whose time base fits
/// `u32`; it is not a general fraction.
#[derive(Clone, Copy, Debug)]
pub struct Seconds {
    num: i128,
    /// Above 0.
    den: i128,
}

impl Seconds {
    /// `count` steps of `1 / rate`.
    pub fn of(count: i64, rate: Rate) -> Seconds {
        Seconds { num: i128::from(count) * i128::from(rate.den), den: i128::from(rate.num) }
    }

    /// The number of steps of `1 / per_second` up to this time: rounded down, and up.
    pub fn steps(self, per_second: u32) -> (i64, i64) {
        let n = self.num * i128::from(per_second);
        let down = n.div_euclid(self.den);
        let up = if n.rem_euclid(self.den) == 0 { down } else { down + 1 };
        (down as i64, up as i64)
    }

    pub fn as_f64(self) -> f64 {
        // Whole seconds apart, so that late positions keep their precision.
        self.num.div_euclid(self.den) as f64 + self.num.rem_euclid(self.den) as f64 / self.den as f64
    }
}

impl Add for Seconds {
    type Output = Seconds;
    fn add(self, o: Seconds) -> Seconds {
        if self.den == o.den {
            return Seconds { num: self.num + o.num, den: self.den };
        }
        Seconds { num: self.num * o.den + o.num * self.den, den: self.den * o.den }
    }
}

impl Sub for Seconds {
    type Output = Seconds;
    fn sub(self, o: Seconds) -> Seconds {
        self + Seconds { num: -o.num, den: o.den }
    }
}

impl PartialEq for Seconds {
    fn eq(&self, o: &Seconds) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}

impl Eq for Seconds {}

impl PartialOrd for Seconds {
    fn partial_cmp(&self, o: &Seconds) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Seconds {
    fn cmp(&self, o: &Seconds) -> Ordering {
        (self.num * o.den).cmp(&(o.num * self.den))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NTSC: Rate = Rate::new(30_000, 1001);

    #[test]
    fn sums_are_exact() {
        // A third of a second three times is one second, in any base.
        let third = Time::new(1, Rate::new(3, 1)).seconds();
        assert_eq!(third + third + third, Seconds::of(48_000, Rate::new(48_000, 1)));
        assert_eq!(Seconds::of(30_000, NTSC), Seconds::of(1001, Rate::new(1, 1)));
        assert!(Seconds::of(1, NTSC) > Seconds::of(1, Rate::new(30, 1)));
        assert_eq!((third - third).as_f64(), 0.0);
    }

    #[test]
    fn steps_round_both_ways() {
        assert_eq!(Seconds::of(1, NTSC).steps(48_000), (1601, 1602));
        assert_eq!(Seconds::of(5, NTSC).steps(48_000), (8008, 8008));
        assert_eq!(Seconds::of(-1, NTSC).steps(48_000), (-1602, -1601));
    }

    #[test]
    fn the_largest_values_do_not_overflow() {
        let odd = Rate::new(MAX_RATE - 1, MAX_RATE);
        let from = Time::new(-MAX_TIME, odd);
        from.validate().unwrap();
        let sum = from.seconds() + Seconds::of(crate::MAX_FRAMES as i64, Rate::new(MAX_RATE, MAX_RATE - 3));
        assert!(sum < Seconds::of(i64::MAX, Rate::new(u32::MAX, 1)));
        assert!(sum > Seconds::of(i64::MIN, Rate::new(1, 1)));
        assert!(Time::new(MAX_TIME + 1, odd).validate().is_err());
        assert!(Time::new(i64::MIN, odd).validate().is_err());
        assert!(Rate::new(0, 1).validate().is_err() && Rate::new(1, 0).validate().is_err());
    }
}
