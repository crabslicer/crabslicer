// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Geometry/VoronoiUtilsCgal.cpp.

//! Whether the edges of a diagram cross, which rounding may make them do.

use std::ops::{Add, Mul, Neg, Sub};

use crate::numbers::Big;
use crate::predicates::Spot;
use crate::{Diagram, Edge, NONE};

/// More digits after the point than this do not count.
const MOST_DIGITS: i32 = 300;

trait Number: Copy + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Neg<Output = Self> {}

impl Number for Big {}
impl Number for Rough {}

/// A number that may be wrong by up to `error`.
#[derive(Clone, Copy)]
struct Rough {
    value: f64,
    error: f64,
}

impl Rough {
    fn rounded(value: f64, error: f64) -> Self {
        Self { value, error: error * (1.0 + 4.0 * f64::EPSILON) + value.abs() * f64::EPSILON + f64::MIN_POSITIVE }
    }
}

impl Add for Rough {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self::rounded(self.value + other.value, self.error + other.error)
    }
}

impl Sub for Rough {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self::rounded(self.value - other.value, self.error + other.error)
    }
}

impl Mul for Rough {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        let error = self.value.abs() * other.error + other.value.abs() * self.error + self.error * other.error;
        Self::rounded(self.value * other.value, error)
    }
}

impl Neg for Rough {
    type Output = Self;

    fn neg(self) -> Self {
        Self { value: -self.value, ..self }
    }
}

/// The way in which an edge leaves its vertex.
#[derive(Clone, Copy)]
enum Ray {
    Straight { from: [f64; 2], to: [f64; 2] },
    Curved { from: [f64; 2], focus: [f64; 2], start: [f64; 2], end: [f64; 2], is_focus_left: bool },
}

impl Ray {
    fn direction<N: Number>(self, number: impl Fn(f64) -> N) -> [N; 2] {
        let minus = |a: [f64; 2], b: [f64; 2]| [number(a[0]) - number(b[0]), number(a[1]) - number(b[1])];
        let dot = |a: [N; 2], b: [N; 2]| a[0] * b[0] + a[1] * b[1];

        match self {
            Ray::Straight { from, to } => minus(to, from),
            Ray::Curved { from, focus, start, end, is_focus_left } => {
                let along = minus(end, start);
                let (length, place) = (dot(along, along), dot(along, minus(from, start)));
                let to_focus = minus(focus, start);
                let [x, y] = [0, 1].map(|axis| to_focus[axis] * length - along[axis] * place);

                if is_focus_left { [-y, x] } else { [y, -x] }
            }
        }
    }

    fn numbers(self) -> impl Iterator<Item = f64> {
        let places = match self {
            Ray::Straight { from, to } => [from, to, to, to],
            Ray::Curved { from, focus, start, end, .. } => [from, focus, start, end],
        };

        places.into_iter().flatten()
    }

    /// 1 if `other` leaves to the left of this, -1 if to the right.
    fn turn(self, other: Self) -> i32 {
        let quick = {
            let number = |value| Rough { value, error: 0.0 };
            let ([ax, ay], [bx, by]) = (self.direction(number), other.direction(number));

            ax * by - ay * bx
        };

        if quick.value.abs() > quick.error {
            return if quick.value > 0.0 { 1 } else { -1 };
        }

        let digits = self.numbers().chain(other.numbers()).map(digits).max().unwrap_or(0).min(MOST_DIGITS);
        let number = |value| Big::scaled(value, digits);
        let ([ax, ay], [bx, by]) = (self.direction(number), other.direction(number));
        let exact = ax * by - ay * bx;

        match exact {
            exact if exact.is_zero() => 0,
            exact if exact.is_negative() => -1,
            _ => 1,
        }
    }
}

/// How many binary digits a number has after the point.
fn digits(number: f64) -> i32 {
    if number == 0.0 {
        return 0;
    }

    let bits = number.to_bits();
    let exponent = (bits >> 52 & 0x7ff) as i32;
    let fraction = bits & ((1 << 52) - 1) | if exponent == 0 { 0 } else { 1 << 52 };

    (1075 - exponent.max(1) - fraction.trailing_zeros() as i32).max(0)
}

impl Diagram {
    /// Whether the edges at each vertex still leave it counterclockwise. `segments` are what the diagram was made of.
    pub fn is_planar(&self, segments: &[(Spot, Spot)]) -> bool {
        let mut rays = Vec::new();

        self.vertices.iter().all(|vertex| {
            rays.clear();
            let mut edge = vertex.edge;

            loop {
                if self.is_finite(edge) {
                    rays.push(self.ray(&self.edges[edge], self.end(edge), segments));
                }

                edge = self.around(edge);

                if edge == vertex.edge {
                    break;
                }
            }

            let count = rays.len();

            count <= 2
                || (0..count).all(|index| {
                    is_counterclockwise(rays[(index + count - 1) % count], rays[index], rays[(index + 1) % count])
                })
        })
    }

    /// Whether an edge has both its ends, at places that are numbers.
    fn is_finite(&self, edge: usize) -> bool {
        [self.edges[edge].start, self.end(edge)]
            .into_iter()
            .all(|vertex| vertex != NONE && self.vertices[vertex].x.is_finite() && self.vertices[vertex].y.is_finite())
    }

    fn ray(&self, edge: &Edge, end: usize, segments: &[(Spot, Spot)]) -> Ray {
        let place = |vertex: usize| [self.vertices[vertex].x, self.vertices[vertex].y];
        let (from, to) = (place(edge.start), place(end));

        if edge.is_straight {
            return Ray::Straight { from, to };
        }

        let (left, right) = (self.cells[edge.cell], self.cells[self.edges[edge.twin].cell]);
        let (point, segment) = if left.is_of_point() { (left, right) } else { (right, left) };
        let spot = |spot: Spot| spot.map(f64::from);

        let ends = segments[point.segment];
        let focus = spot(if point.source == crate::Source::Start { ends.0 } else { ends.1 });
        let (start, end) = segments[segment.segment];
        let to_focus = Ray::Straight { from, to: focus };
        let is_focus_left = Ray::Straight { from, to }.turn(to_focus) < 0;

        Ray::Curved { from, focus, start: spot(start), end: spot(end), is_focus_left }
    }
}

fn is_counterclockwise(first: Ray, second: Ray, third: Ray) -> bool {
    match first.turn(second) {
        0 => first.turn(third) < 0,
        1 => first.turn(third) <= 0 || second.turn(third) >= 0,
        _ => first.turn(third) < 0 || second.turn(third) > 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: [(Spot, Spot); 4] =
        [([0, 0], [100, 0]), ([100, 0], [100, 100]), ([100, 100], [0, 100]), ([0, 100], [0, 0])];

    #[test]
    fn a_diagram_is_planar() {
        let hook = [([0, 0], [1000, 0]), ([1000, 0], [300, 200]), ([300, 200], [0, 900]), ([0, 900], [0, 0])];

        for segments in [SQUARE, hook] {
            assert!(Diagram::new(segments).is_planar(&segments));
        }
    }

    #[test]
    fn rays_out_of_order_are_found() {
        let ray = |to| Ray::Straight { from: [5.0, 5.0], to };
        let (right, up, left, between) = (ray([9.0, 5.0]), ray([5.0, 9.0]), ray([1.0, 5.0]), ray([9.0, 9.0]));

        assert!(is_counterclockwise(right, between, up));
        assert!(is_counterclockwise(right, up, left));
        assert!(!is_counterclockwise(right, up, between));
    }

    #[test]
    fn turns_too_small_for_ordinary_numbers_are_told_apart() {
        let ray = |to| Ray::Straight { from: [0.1, 0.1], to };
        let along = ray([12.3, 12.3]);

        assert_eq!(along.turn(ray([45.6, 45.6])), 0);
        assert_eq!(along.turn(ray([45.6, 45.6_f64.next_up()])), 1);
        assert_eq!(along.turn(ray([45.6, 45.6_f64.next_down()])), -1);
    }

    #[test]
    fn numbers_are_scaled_exactly() {
        for number in [1.0, -0.375, 123_456.789, 2e9, -7.0e-9] {
            assert_eq!(Big::scaled(number, 200).to_f64(), number * 2f64.powi(200));
        }

        assert!(Big::scaled(0.0, 5).is_zero());
        assert_eq!(Big::scaled(-2.75, 0).to_f64(), -2.0);
    }
}
