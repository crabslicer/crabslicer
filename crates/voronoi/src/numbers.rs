// SPDX-License-Identifier: AGPL-3.0-only
// Ported from Boost.Polygon 1.90: detail/voronoi_ctypes.hpp and detail/voronoi_robust_fpt.hpp, by Andrii Sydorchuk
// (Boost Software License 1.0).

//! Numbers that know how far off they may be, and exact ones for when that is too far.

use std::cmp::Ordering;
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, Neg, Sub, SubAssign};

/// How two numbers compare, where those at most `steps` representable numbers apart are equal.
pub fn compare(a: f64, b: f64, steps: u64) -> Ordering {
    const HALF: u64 = 1 << 63;

    let place = |number: f64| {
        let bits = number.to_bits();

        if bits < HALF { HALF - bits } else { bits }
    };

    let (a, b) = (place(a), place(b));

    if a.abs_diff(b) <= steps { Ordering::Equal } else { b.cmp(&a) }
}

/// a1 * b2 - b1 * a2, rounded once.
pub fn cross(a1: i64, b1: i64, a2: i64, b2: i64) -> f64 {
    let left = a1.unsigned_abs().wrapping_mul(b2.unsigned_abs());
    let right = b1.unsigned_abs().wrapping_mul(a2.unsigned_abs());
    let is_left_negative = (a1 < 0) != (b2 < 0);
    let is_right_negative = (a2 < 0) != (b1 < 0);

    match (is_left_negative, is_right_negative) {
        (true, true) if left > right => -((left - right) as f64),
        (true, true) => (right - left) as f64,
        (true, false) => -(left.wrapping_add(right) as f64),
        (false, true) => left.wrapping_add(right) as f64,
        (false, false) if left < right => -((right - left) as f64),
        (false, false) => (left - right) as f64,
    }
}

/// As C++'s std::max, which matters where a number is not one.
fn larger(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}

/// A number, and how many of its last digits may be wrong, counted in the smallest steps it can take.
#[derive(Clone, Copy, Debug, Default)]
pub struct Robust {
    pub value: f64,
    pub error: f64,
}

impl Robust {
    pub const fn exact(value: f64) -> Self {
        Self { value, error: 0.0 }
    }

    pub const fn new(value: f64, error: f64) -> Self {
        Self { value, error }
    }

    pub fn is_negative(self) -> bool {
        self.value < 0.0
    }

    pub fn sqrt(self) -> Self {
        Self::new(self.value.sqrt(), self.error * 0.5 + 1.0)
    }
}

impl Add for Robust {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        let value = self.value + other.value;

        let error = if have_one_sign(self.value, other.value) {
            larger(self.error, other.error)
        } else {
            positive((self.value * self.error - other.value * other.error) / value)
        };

        Self::new(value, error + 1.0)
    }
}

impl Sub for Robust {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        let value = self.value - other.value;

        let error = if have_one_sign(self.value, -other.value) {
            larger(self.error, other.error)
        } else {
            positive((self.value * self.error + other.value * other.error) / value)
        };

        Self::new(value, error + 1.0)
    }
}

/// Zero and what is not a number go with either.
fn have_one_sign(a: f64, b: f64) -> bool {
    let (has_negative, has_positive) = (a < 0.0 || b < 0.0, a > 0.0 || b > 0.0);
    !has_negative || !has_positive
}

fn positive(number: f64) -> f64 {
    if number < 0.0 { -number } else { number }
}

impl Mul for Robust {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        Self::new(self.value * other.value, self.error + other.error + 1.0)
    }
}

impl Div for Robust {
    type Output = Self;

    fn div(self, other: Self) -> Self {
        Self::new(self.value / other.value, self.error + other.error + 1.0)
    }
}

impl Neg for Robust {
    type Output = Self;

    fn neg(self) -> Self {
        Self::new(-self.value, self.error)
    }
}

/// A sum that keeps what was added apart from what was taken away, so that only the last step can lose digits.
#[derive(Clone, Copy, Debug, Default)]
pub struct Balance {
    pub added: Robust,
    pub taken: Robust,
}

impl Balance {
    pub fn total(self) -> Robust {
        self.added - self.taken
    }

    pub fn is_negative(self) -> bool {
        self.added.value < self.taken.value
    }
}

impl AddAssign<Robust> for Balance {
    fn add_assign(&mut self, number: Robust) {
        if number.is_negative() {
            self.taken = self.taken - number;
        } else {
            self.added = self.added + number;
        }
    }
}

impl SubAssign<Robust> for Balance {
    fn sub_assign(&mut self, number: Robust) {
        if number.is_negative() {
            self.added = self.added - number;
        } else {
            self.taken = self.taken + number;
        }
    }
}

impl AddAssign for Balance {
    fn add_assign(&mut self, other: Self) {
        self.added = self.added + other.added;
        self.taken = self.taken + other.taken;
    }
}

impl SubAssign for Balance {
    fn sub_assign(&mut self, other: Self) {
        *self += -other;
    }
}

impl Neg for Balance {
    type Output = Self;

    fn neg(self) -> Self {
        Self { added: self.taken, taken: self.added }
    }
}

impl Mul<Robust> for Balance {
    type Output = Self;

    fn mul(self, factor: Robust) -> Self {
        if factor.is_negative() {
            Self { added: -self.taken * factor, taken: -self.added * factor }
        } else {
            Self { added: self.added * factor, taken: self.taken * factor }
        }
    }
}

impl DivAssign<Robust> for Balance {
    fn div_assign(&mut self, divisor: Robust) {
        *self = if divisor.is_negative() {
            Self { added: self.taken / -divisor, taken: self.added / -divisor }
        } else {
            Self { added: self.added / divisor, taken: self.taken / divisor }
        };
    }
}

/// A number with an exponent of its own, so that it can be larger than an `f64`.
#[derive(Clone, Copy, Debug)]
pub struct Wide {
    fraction: f64,
    exponent: i32,
}

impl Wide {
    fn new(value: f64, exponent: i32) -> Self {
        let (fraction, own) = split(value);
        Self { fraction, exponent: own + exponent }
    }

    /// Whether adding the two loses no digits.
    pub fn has_sign_of(self, other: Self) -> bool {
        have_one_sign(self.fraction, other.fraction)
    }

    pub fn sqrt(self) -> Self {
        let is_odd = self.exponent & 1 != 0;

        let (value, exponent) =
            if is_odd { (self.fraction * 2.0, self.exponent - 1) } else { (self.fraction, self.exponent) };

        Self::new(value.sqrt(), exponent >> 1)
    }

    pub fn to_f64(self) -> f64 {
        scaled(self.fraction, self.exponent)
    }
}

impl Add for Wide {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        /// Beyond this the smaller number changes nothing.
        const DIGITS: i32 = 54;

        if self.fraction == 0.0 || other.exponent > self.exponent + DIGITS {
            other
        } else if other.fraction == 0.0 || self.exponent > other.exponent + DIGITS {
            self
        } else if self.exponent >= other.exponent {
            Self::new(scaled(self.fraction, self.exponent - other.exponent) + other.fraction, other.exponent)
        } else {
            Self::new(scaled(other.fraction, other.exponent - self.exponent) + self.fraction, self.exponent)
        }
    }
}

impl Sub for Wide {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        self + Self { fraction: -other.fraction, ..other }
    }
}

impl Mul for Wide {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        Self::new(self.fraction * other.fraction, self.exponent + other.exponent)
    }
}

impl Div for Wide {
    type Output = Self;

    fn div(self, other: Self) -> Self {
        Self::new(self.fraction / other.fraction, self.exponent - other.exponent)
    }
}

/// As C's frexp: a fraction from a half up to one, and an exponent of two.
fn split(value: f64) -> (f64, i32) {
    const EXPONENT: u64 = 0x7ff;

    if value == 0.0 || !value.is_finite() {
        return (value, 0);
    }

    let bits = value.to_bits();
    let exponent = (bits >> 52 & EXPONENT) as i32;

    if exponent == 0 {
        let (fraction, exponent) = split(value * 2f64.powi(64));

        return (fraction, exponent - 64);
    }

    (f64::from_bits(bits & !(EXPONENT << 52) | 1022 << 52), exponent - 1022)
}

/// As C's ldexp: `value` times a power of two.
fn scaled(mut value: f64, mut exponent: i32) -> f64 {
    let power = |exponent: i32| f64::from_bits(((1023 + exponent) as u64) << 52);

    while exponent > 1000 && value.is_finite() && value != 0.0 {
        value *= power(1000);
        exponent -= 1000;
    }

    while exponent < -1000 && value != 0.0 {
        value *= power(-1000);
        exponent += 1000;
    }

    value * power(exponent.clamp(-1000, 1000))
}

/// Enough for what comes of multiplying coordinates of 32 bits.
const LIMBS: usize = 32;

/// A whole number of up to 2048 bits.
#[derive(Clone, Copy)]
pub struct Big {
    /// From the lowest. Only the first `count` are set.
    limbs: [u64; LIMBS],
    count: usize,
    is_negative: bool,
}

impl Big {
    pub const ZERO: Self = Self { limbs: [0; LIMBS], count: 0, is_negative: false };

    fn limbs(&self) -> &[u64] {
        &self.limbs[..self.count]
    }

    pub fn is_zero(&self) -> bool {
        self.count == 0
    }

    pub fn is_negative(&self) -> bool {
        self.is_negative && self.count > 0
    }

    /// `number` times two to the `power`, without the fraction.
    pub fn scaled(number: f64, power: i32) -> Self {
        let bits = number.abs().to_bits();
        let exponent = (bits >> 52) as i32;
        let fraction = bits & ((1 << 52) - 1);
        let (fraction, shift) = if exponent == 0 { (fraction, -1074) } else { (fraction | 1 << 52, exponent - 1075) };
        let shift = shift + power;

        if shift <= 0 {
            let whole = fraction.checked_shr(shift.unsigned_abs()).unwrap_or(0);

            return Self { is_negative: number < 0.0, ..Self::from(whole as i64) };
        }

        let (limb, shift) = (shift as usize / 64, shift % 64);
        let wide = u128::from(fraction) << shift;
        let mut result = Self { is_negative: number < 0.0, ..Self::ZERO };

        for (index, part) in [(limb, wide as u64), (limb + 1, (wide >> 64) as u64)] {
            if part != 0 && index < LIMBS {
                result.limbs[index] = part;
                result.count = index + 1;
            }
        }

        result
    }

    /// The number as a fraction and a power of two. Only the highest three halves of limbs count.
    fn parts(&self) -> (f64, i32) {
        const HALF: f64 = 4_294_967_296.0;

        let half = |index: usize| (self.limbs[index / 2] >> (index % 2 * 32)) as u32;

        let Some(top) = self.count.checked_sub(1) else {
            return (0.0, 0);
        };

        let count = 2 * top + if half(2 * top + 1) != 0 { 2 } else { 1 };

        let value =
            (count.saturating_sub(3)..count).rev().fold(0.0, |value, index| value * HALF + f64::from(half(index)));

        (if self.is_negative { -value } else { value }, 32 * count.saturating_sub(3) as i32)
    }

    pub fn to_f64(self) -> f64 {
        let (value, exponent) = self.parts();
        scaled(value, exponent)
    }

    pub fn to_wide(self) -> Wide {
        let (value, exponent) = self.parts();
        Wide::new(value, exponent)
    }

    /// The sum of two numbers as if both were positive.
    fn sum(&self, other: &Self) -> Self {
        let (long, short) = if self.count < other.count { (other, self) } else { (self, other) };
        let mut result = Self { count: long.count, ..Self::ZERO };
        let mut has_carried = false;

        for (index, &limb) in long.limbs().iter().enumerate() {
            let (value, first) = limb.overflowing_add(short.limbs().get(index).copied().unwrap_or(0));
            let (value, second) = value.overflowing_add(has_carried.into());
            result.limbs[index] = value;
            has_carried = first || second;
        }

        if has_carried && result.count < LIMBS {
            result.limbs[result.count] = 1;
            result.count += 1;
        }

        result
    }

    /// The difference of two numbers as if both were positive.
    fn difference(&self, other: &Self) -> Self {
        let order =
            self.count.cmp(&other.count).then_with(|| self.limbs().iter().rev().cmp(other.limbs().iter().rev()));

        let (large, small) = match order {
            Ordering::Equal => return Self::ZERO,
            Ordering::Less => (other, self),
            Ordering::Greater => (self, other),
        };

        let mut result = Self { is_negative: order == Ordering::Less, ..Self::ZERO };
        let mut has_borrowed = false;

        for (index, &limb) in large.limbs().iter().enumerate() {
            let (value, first) = limb.overflowing_sub(small.limbs().get(index).copied().unwrap_or(0));
            let (value, second) = value.overflowing_sub(has_borrowed.into());
            result.limbs[index] = value;
            has_borrowed = first || second;

            if value != 0 {
                result.count = index + 1;
            }
        }

        result
    }
}

impl From<i64> for Big {
    fn from(number: i64) -> Self {
        let size = number.unsigned_abs();
        let mut result = Self { is_negative: number < 0, ..Self::ZERO };
        result.limbs[0] = size;
        result.count = usize::from(size != 0);

        result
    }
}

impl Neg for Big {
    type Output = Self;

    fn neg(self) -> Self {
        Self { is_negative: !self.is_negative, ..self }
    }
}

impl Add for Big {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        if self.is_negative == other.is_negative {
            Self { is_negative: self.is_negative, ..self.sum(&other) }
        } else {
            let result = self.difference(&other);

            Self { is_negative: result.is_negative != self.is_negative, ..result }
        }
    }
}

impl Sub for Big {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        self + -other
    }
}

impl Mul for Big {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        let mut result = Self { is_negative: self.is_negative != other.is_negative, ..Self::ZERO };

        if self.is_zero() || other.is_zero() {
            return Self::ZERO;
        }

        for (first, &a) in self.limbs().iter().enumerate() {
            let mut carry = 0u128;

            for (limb, &b) in result.limbs[first..].iter_mut().zip(other.limbs().iter().chain(&[0])) {
                carry += u128::from(*limb) + u128::from(a) * u128::from(b);
                *limb = carry as u64;
                carry >>= 64;
            }
        }

        let most = (self.count + other.count).min(LIMBS);
        result.count = if result.limbs[most - 1] == 0 { most - 1 } else { most };

        result
    }
}

impl Mul<i64> for Big {
    type Output = Self;

    fn mul(self, other: i64) -> Self {
        self * Self::from(other)
    }
}

/// a * sqrt(b) for each pair, summed with few digits lost.
pub fn sum_of_roots(a: &[Big], b: &[Big]) -> Wide {
    let root = |index: usize| a[index].to_wide() * b[index].to_wide().sqrt();
    let square = |index: usize| a[index] * a[index] * b[index];
    let one = Big::from(1);

    match a.len() {
        1 => root(0),
        2 => {
            let (first, second) = (root(0), root(1));

            if first.has_sign_of(second) {
                return first + second;
            }

            (square(0) - square(1)).to_wide() / (first - second)
        }
        3 => {
            let (first, second) = (sum_of_roots(&a[..2], &b[..2]), root(2));

            if first.has_sign_of(second) {
                return first + second;
            }

            let numbers = [square(0) + square(1) - square(2), a[0] * a[1] * 2];

            sum_of_roots(&numbers, &[one, b[0] * b[1]]) / (first - second)
        }
        _ => {
            let (first, second) = (sum_of_roots(&a[..2], &b[..2]), sum_of_roots(&a[2..], &b[2..]));

            if first.has_sign_of(second) {
                return first + second;
            }

            let numbers = [square(0) + square(1) - square(2) - square(3), a[0] * a[1] * 2, a[2] * a[3] * -2];

            sum_of_roots(&numbers, &[one, b[0] * b[1], b[2] * b[3]]) / (first - second)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NUMBERS: [i64; 9] = [0, 1, -1, 7, -90_000, 1 << 31, -(1 << 33) - 5, i64::MAX, -i64::MAX];

    #[test]
    fn big_numbers_count_as_small_ones_do() {
        for a in NUMBERS {
            for b in NUMBERS {
                let (big_a, big_b) = (Big::from(a), Big::from(b));
                let (wide_a, wide_b) = (i128::from(a), i128::from(b));

                for (big, wide) in [
                    (big_a + big_b, wide_a + wide_b),
                    (big_a - big_b, wide_a - wide_b),
                    (big_a * big_b, wide_a * wide_b),
                ] {
                    assert!((big.to_f64() - wide as f64).abs() <= wide.abs() as f64 * 1e-15, "{a} {b}");
                    assert_eq!((big.is_zero(), big.is_negative()), (wide == 0, wide < 0), "{a} {b}");
                }
            }
        }
    }

    #[test]
    fn splitting_a_number_and_scaling_it_gives_it_back() {
        for value in [1.0, -0.75, 1e300, -3e-310, 0.1] {
            let (fraction, exponent) = split(value);

            assert!((0.5..1.0).contains(&fraction.abs()));
            assert_eq!(scaled(fraction, exponent), value);
        }
    }

    #[test]
    fn a_sum_of_roots_that_cancel_keeps_its_digits() {
        // sqrt(10^12 + 1) - 10^6
        let sum = sum_of_roots(&[Big::from(1), Big::from(-1_000_000)], &[Big::from(1_000_000_000_001), Big::from(1)]);

        assert!((sum.to_f64() / 4.999_999_999_998_75e-7 - 1.0).abs() < 1e-15);
    }

    #[test]
    fn numbers_a_few_steps_apart_are_equal() {
        let next = |value: f64, steps: u64| f64::from_bits(value.to_bits() + steps);

        assert_eq!(compare(1.0, next(1.0, 4), 4), Ordering::Equal);
        assert_eq!(compare(1.0, next(1.0, 5), 4), Ordering::Less);
        assert_eq!(compare(-1.0, 1.0, 4), Ordering::Less);
        assert_eq!(compare(0.0, -0.0, 4), Ordering::Equal);
    }
}
