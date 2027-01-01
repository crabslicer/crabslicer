// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: KDTreeIndirect.hpp.

//! Finds which of many places are close to another.

use std::ops::{Add, Mul, Sub};

/// What a coordinate may be.
pub trait Coordinate: Copy + PartialOrd + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> {
    const ZERO: Self;
    const MAX: Self;
    /// Added to the square of a distance, so that nothing just as far is missed.
    const MARGIN: Self;
}

impl Coordinate for f32 {
    const ZERO: Self = 0.0;
    const MAX: Self = f32::MAX;
    const MARGIN: Self = 1e-4;
}

impl Coordinate for f64 {
    const ZERO: Self = 0.0;
    const MAX: Self = f64::MAX;
    const MARGIN: Self = 1e-4;
}

/// Places halved by their first coordinate, each half by the next, and so on. The children of node `n` are `2n + 1` and
/// `2n + 2`. Which of several equally close places comes first depends on every step here.
pub struct PointTree<T, const D: usize> {
    nodes: Vec<Option<usize>>,
    places: Vec<[T; D]>,
}

impl<T: Coordinate, const D: usize> PointTree<T, D> {
    pub fn new(places: &[[T; D]]) -> Self {
        let nodes = vec![None; (places.len() + 1).next_power_of_two()];
        let mut tree = Self { nodes, places: places.to_vec() };
        let mut order: Vec<usize> = (0..places.len()).collect();
        tree.build(&mut order, 0, 0);

        tree
    }

    fn build(&mut self, part: &mut [usize], node: usize, axis: usize) {
        if part.is_empty() {
            return;
        }

        let middle = (part.len() - 1) / 2;
        partition(&self.places, part, axis, middle);
        self.nodes[node] = Some(part[middle]);

        let (low, high) = part.split_at_mut(middle);
        self.build(low, 2 * node + 1, (axis + 1) % D);
        self.build(&mut high[1..], 2 * node + 2, (axis + 1) % D);
    }

    /// The number of the closest wanted place.
    pub fn closest(&self, place: [T; D], is_wanted: impl Fn(usize) -> bool) -> Option<usize> {
        let mut best = (None, T::MAX);

        self.visit(place, 0, 0, &mut |index, distance| {
            // Of equals, the last one met.
            if is_wanted(index) && distance <= best.1 {
                best = (Some(index), distance);
            }

            best.1
        });

        best.0
    }

    /// The numbers of the places less than `distance` away, in no useful order.
    pub fn within(&self, place: [T; D], distance: T) -> Vec<usize> {
        let limit = distance * distance;
        let mut found = Vec::new();

        self.visit(place, 0, 0, &mut |index, distance| {
            if distance < limit {
                found.push(index);
            }

            limit
        });

        found
    }

    /// Calls `see` with each place that may matter and the square of its distance. It gives how far still matters.
    fn visit(&self, place: [T; D], node: usize, axis: usize, see: &mut impl FnMut(usize, T) -> T) {
        let Some(&Some(index)) = self.nodes.get(node) else {
            return;
        };

        let other = &self.places[index];

        let distance = (0..D).fold(T::ZERO, |sum, axis| {
            let offset = place[axis] - other[axis];

            sum + offset * offset
        });

        let limit = see(index, distance);

        let offset = place[axis] - other[axis];
        let is_near = offset * offset < limit + T::MARGIN;

        if is_near || offset <= T::ZERO {
            self.visit(place, 2 * node + 1, (axis + 1) % D, see);
        }

        if is_near || offset > T::ZERO {
            self.visit(place, 2 * node + 2, (axis + 1) % D, see);
        }
    }
}

/// Puts the item that belongs at `wanted` there, lower ones before it and higher ones after it (quickselect).
pub fn partition<T: Coordinate, const D: usize>(places: &[[T; D]], part: &mut [usize], axis: usize, wanted: usize) {
    let (mut left, mut right) = (0, part.len() - 1);
    let value = |index: usize| places[index][axis];

    while left < right {
        let center = (left + right) / 2;

        for (low, high) in [(left, center), (left, right), (center, right)] {
            if value(part[low]) > value(part[high]) {
                part.swap(low, high);
            }
        }

        if right <= left + 2 {
            return;
        }

        let pivot = value(part[center]);
        let (mut low, mut high) = (left, right - 1);
        part.swap(center, high);

        loop {
            low += 1;

            while value(part[low]) < pivot {
                low += 1;
            }

            high -= 1;

            while value(part[high]) > pivot && low < high {
                high -= 1;
            }

            if low >= high {
                break;
            }

            part.swap(low, high);
        }

        part.swap(low, right - 1);

        if wanted == low {
            return;
        }

        if wanted < low {
            right = low - 1;
        } else {
            left = low + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_a_search_of_everything_finds() {
        let places: Vec<[f32; 3]> = (0..200).map(|n| [(n * 37 % 101) as f32, (n * 53 % 89) as f32, 0.0]).collect();
        let tree = PointTree::new(&places);
        let distance = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2);

        for n in 0..50 {
            let place = [(n * 17 % 97) as f32 + 0.3, (n * 29 % 83) as f32 + 0.6, 1.0];
            let is_even = |index: usize| index.is_multiple_of(2);
            let closest = tree.closest(place, is_even).unwrap();
            let least = (0..200).filter(|&index| is_even(index)).map(|index| distance(place, places[index]));

            assert_eq!(distance(place, places[closest]), least.fold(f32::MAX, f32::min));

            let mut within = tree.within(place, 9.0);
            within.sort_unstable();

            assert!(within.into_iter().eq((0..200).filter(|&index| distance(place, places[index]) < 81.0)));
        }

        assert_eq!(PointTree::<f32, 3>::new(&[]).closest([0.0; 3], |_| true), None);
    }
}
