// SPDX-License-Identifier: AGPL-3.0-only

//! Numbers that look random and are the same every time, as OrcaSlicer's C++ library makes them.

const COUNT: usize = 312;

/// The 64-bit Mersenne Twister, `std::mt19937_64`.
pub struct Random {
    state: [u64; COUNT],
    next: usize,
}

impl Random {
    pub fn new(seed: u64) -> Self {
        let mut state = [seed; COUNT];

        for index in 1..COUNT {
            let before = state[index - 1];
            state[index] =
                6_364_136_223_846_793_005u64.wrapping_mul(before ^ (before >> 62)).wrapping_add(index as u64);
        }

        Self { state, next: COUNT }
    }

    pub fn number(&mut self) -> u64 {
        if self.next == COUNT {
            self.renew();
        }

        let mut number = self.state[self.next];
        self.next += 1;
        number ^= (number >> 29) & 0x5555_5555_5555_5555;
        number ^= (number << 17) & 0x71d6_7fff_eda6_0000;
        number ^= (number << 37) & 0xfff7_eee0_0000_0000;

        number ^ (number >> 43)
    }

    fn renew(&mut self) {
        /// How many of the lower bits come from the number after.
        const LOW: u32 = 31;

        for index in 0..COUNT {
            let mask = (1 << LOW) - 1;
            let mixed = (self.state[index] & !mask) | (self.state[(index + 1) % COUNT] & mask);
            let twist = if mixed & 1 == 1 { 0xb502_6f5a_a966_19e9 } else { 0 };
            self.state[index] = self.state[(index + COUNT / 2) % COUNT] ^ (mixed >> 1) ^ twist;
        }

        self.next = 0;
    }

    /// From 0 up to 1.
    pub fn share(&mut self) -> f64 {
        self.number() as f64 / (u64::MAX as f64 + 1.0)
    }

    /// Less than `count`, which is more than 1. The C++ libraries differ in how they do this. This is as on a Mac.
    fn below(&mut self, count: u64) -> u64 {
        let mask = u64::MAX >> (count - 1).leading_zeros();

        loop {
            let number = self.number() & mask;

            if number < count {
                return number;
            }
        }
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in 0..items.len().saturating_sub(1) {
            let other = index + self.below((items.len() - index) as u64) as usize;
            items.swap(index, other);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_those_of_the_standard() {
        // The C++ standard gives this one.
        let mut random = Random::new(5489);

        assert_eq!((0..10_000).map(|_| random.number()).last(), Some(9_981_545_732_273_789_042));
    }

    #[test]
    fn a_shuffle_keeps_everything() {
        let mut items: Vec<usize> = (0..100).collect();
        Random::new(1).shuffle(&mut items);
        let shuffled = items.clone();
        items.sort();

        assert!(items.into_iter().eq(0..100) && !shuffled.is_sorted());
    }
}
