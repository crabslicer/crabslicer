// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: clipper.core.h in deps_src/clipper2, which is Angus Johnson's Clipper2 2.0.1
// (https://www.angusj.com, Boost Software License 1.0), and ClipperUtils.cpp.

//! What points, sides and rings have to do with each other.

use crabslicer_geometry::{Point, Polygon};

use crate::engine::{Mark, Spot};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    On,
    Inside,
    Outside,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Rectangle {
    min: (i64, i64),
    max: (i64, i64),
}

impl Rectangle {
    pub(crate) fn of<P: Copy + Into<Point>>(points: &[P]) -> Self {
        let none = Self { min: (i64::MAX, i64::MAX), max: (i64::MIN, i64::MIN) };

        points.iter().fold(none, |Self { min, max }, &point| {
            let Point { x, y } = point.into();

            Self { min: (min.0.min(x), min.1.min(y)), max: (max.0.max(x), max.1.max(y)) }
        })
    }

    pub(crate) fn is_empty(self) -> bool {
        self.max.0 <= self.min.0 || self.max.1 <= self.min.1
    }

    pub(crate) fn contains(self, other: Self) -> bool {
        other.min.0 >= self.min.0 && other.min.1 >= self.min.1 && other.max.0 <= self.max.0 && other.max.1 <= self.max.1
    }

    /// As [`Self::contains`], without touching.
    pub(crate) fn surrounds(self, other: Self) -> bool {
        other.min.0 > self.min.0 && other.min.1 > self.min.1 && other.max.0 < self.max.0 && other.max.1 < self.max.1
    }

    pub(crate) fn grown(self, by: i64) -> Self {
        Self { min: (self.min.0 - by, self.min.1 - by), max: (self.max.0 + by, self.max.1 + by) }
    }

    fn middle(self) -> (i64, i64) {
        ((self.min.0 + self.max.0) / 2, (self.min.1 + self.max.1) / 2)
    }
}

/// Which way the path from `a` over `b` to `c` turns, exactly: 1, -1, or 0 when it does not.
pub(crate) fn cross<M>(a: Spot<M>, b: Spot<M>, c: Spot<M>) -> i32 {
    let left = i128::from(b.x - a.x) * i128::from(c.y - b.y);
    let right = i128::from(b.y - a.y) * i128::from(c.x - b.x);

    left.cmp(&right) as i32
}

/// Whether the path from `a` over `b` to `c` goes back more than on.
pub(crate) fn turns_back<M>(a: Spot<M>, b: Spot<M>, c: Spot<M>) -> bool {
    let on = (b.x - a.x) as f64 * (c.x - b.x) as f64 + (b.y - a.y) as f64 * (c.y - b.y) as f64;

    on < 0.0
}

/// Twice the area.
pub(crate) fn area_of_triangle<M>(a: Spot<M>, b: Spot<M>, c: Spot<M>) -> f64 {
    (c.y + a.y) as f64 * (c.x - a.x) as f64
        + (a.y + b.y) as f64 * (a.x - b.x) as f64
        + (b.y + c.y) as f64 * (b.x - c.x) as f64
}

pub(crate) fn area(points: &[Point]) -> f64 {
    let Some(&last) = points.last().filter(|_| points.len() >= 3) else {
        return 0.0;
    };

    let mut sum = 0.0;
    let mut before = last;

    for &point in points {
        sum += (before.y + point.y) as f64 * (before.x - point.x) as f64;
        before = point;
    }

    sum * 0.5
}

/// The squared distance from `point` to the endless line through `a` and `b`.
pub(crate) fn distance_to_line<M>(point: Spot<M>, a: Spot<M>, b: Spot<M>) -> f64 {
    let (x, y) = ((point.x - a.x) as f64, (point.y - a.y) as f64);
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);

    if dx == 0.0 && dy == 0.0 {
        return 0.0;
    }

    let product = x * dy - dx * y;

    product * product / (dx * dx + dy * dy)
}

/// Where the lines cross, but not beyond the first one's ends. `None` if they are parallel.
pub(crate) fn cross_to<M: Mark>([a, b]: [Spot<M>; 2], [c, d]: [Spot<M>; 2]) -> Option<Spot<M>> {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let (other_dx, other_dy) = ((d.x - c.x) as f64, (d.y - c.y) as f64);
    let determinant = dy * other_dx - other_dy * dx;

    if determinant == 0.0 {
        return None;
    }

    let share = ((a.x - c.x) as f64 * other_dy - (a.y - c.y) as f64 * other_dx) / determinant;

    Some(if share <= 0.0 {
        a
    } else if share >= 1.0 {
        b
    } else {
        Spot::new((a.x as f64 + share * dx) as i64, (a.y as f64 + share * dy) as i64)
    })
}

/// Whether two sides cross, other than at an end.
pub(crate) fn do_cross<M>([a, b]: [Spot<M>; 2], [c, d]: [Spot<M>; 2]) -> bool {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let (other_dx, other_dy) = ((d.x - c.x) as f64, (d.y - c.y) as f64);
    let product = dy * other_dx - other_dy * dx;
    let (x, y) = ((a.x - c.x) as f64, (a.y - c.y) as f64);

    let is_between = |share: f64| {
        if share > 0.0 { product > 0.0 && share < product } else { share < 0.0 && product < 0.0 && share > product }
    };

    product != 0.0 && is_between(x * other_dy - y * other_dx) && is_between(x * dy - y * dx)
}

/// The place on the side from `a` to `b` closest to `point`.
pub(crate) fn closest_on<M: Mark>(point: Spot<M>, a: Spot<M>, b: Spot<M>) -> Spot<M> {
    if a.is_at(b) {
        return a;
    }

    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let share = ((point.x - a.x) as f64 * dx + (point.y - a.y) as f64 * dy) / (dx * dx + dy * dy);
    let share = share.clamp(0.0, 1.0);

    Spot::new(a.x + (share * dx).round_ties_even() as i64, a.y + (share * dy).round_ties_even() as i64)
}

fn place_in<M: Copy>(spot: Spot<M>, path: &[Spot<M>]) -> Place {
    let Some(first) = path.iter().position(|point| point.y != spot.y).filter(|_| path.len() >= 3) else {
        return Place::Outside;
    };

    let was_above = path[first].y < spot.y;
    let (mut is_above, mut is_inside) = (was_above, false);

    for step in 1..=path.len() {
        let before = path[(first + step - 1) % path.len()];
        let here = path[(first + step) % path.len()];

        if here.y == spot.y {
            if here.x == spot.x || here.y == before.y && (spot.x < before.x) != (spot.x < here.x) {
                return Place::On;
            }

            continue;
        }

        if (here.y < spot.y) == is_above {
            continue;
        }

        if spot.x > before.x && spot.x > here.x {
            is_inside = !is_inside;
        } else if spot.x >= here.x || spot.x >= before.x {
            let turn = cross(before, here, spot);

            if turn == 0 {
                return Place::On;
            }

            is_inside ^= (turn < 0) == is_above;
        }

        is_above = !is_above;
    }

    if is_inside { Place::Inside } else { Place::Outside }
}

/// Whether two points in a row, leaving out those on `outer`, are inside it, or else the middle.
pub(crate) fn is_path_in_path<M: Mark>(inner: &[Spot<M>], outer: &[Spot<M>]) -> bool {
    let mut place = Place::On;

    for &spot in inner {
        match place_in(spot, outer) {
            Place::On => {}
            found if found == place => return found == Place::Inside,
            found => place = found,
        }
    }

    let (x, y) = Rectangle::of(inner).middle();

    place == Place::Inside && place_in(Spot::new(x, y), outer) == Place::Inside
}

/// Rounding leaves a corner of one ring that touches another up to this far across it.
const TOUCHING: f64 = 3.0;

/// Whether one ring of a result lies in another. They may touch but do not cross, so the first point clear of `outer`
/// decides. Where there is none, a place inside `inner` does; a sliver too thin to have one counts as outside.
pub(crate) fn encloses(outer: &Polygon, inner: &Polygon) -> bool {
    inner
        .points
        .iter()
        .copied()
        .find(|&point| distance_to_ring(outer, point) >= TOUCHING * TOUCHING)
        .or_else(|| place_inside(inner))
        .is_some_and(|point| outer.contains(point))
}

/// The squared distance to the closest place, on the grid, of a contour.
fn distance_to_ring(polygon: &Polygon, point: Point) -> f64 {
    let points = &polygon.points;
    let mut least = f64::MAX;

    for (index, &a) in points.iter().enumerate() {
        let b = points[(index + 1) % points.len()];
        let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
        let length = dx * dx + dy * dy;
        least = least.min(point.distance_squared(a));

        if length > 0.0 {
            let share = (dx * (point.x - a.x) as f64 + dy * (point.y - a.y) as f64) / length;

            if share > 0.0 && share < 1.0 {
                let on = |from: i64, side: f64| (from as f64 + share * side + 0.5).floor() as i64;
                least = least.min(point.distance_squared(Point::new(on(a.x, dx), on(a.y, dy))));
            }
        }
    }

    least
}

/// A place strictly inside. Between two heights of its points a polygon is made of trapezoids, each at least half as
/// wide in its middle as anywhere. So the highest bands are tried first, at the widest place of their middle.
fn place_inside(polygon: &Polygon) -> Option<Point> {
    let points = &polygon.points;
    let mut heights: Vec<i64> = points.iter().map(|point| point.y).collect();
    heights.sort_unstable();
    heights.dedup();

    // Lower ones have no whole number inside.
    let mut bands: Vec<_> = heights.windows(2).map(|pair| (pair[0], pair[1])).collect();
    bands.retain(|(low, high)| high - low >= 2);
    bands.sort_by_key(|(low, high)| low - high);

    bands.into_iter().find_map(|(low, high)| {
        let y = low + (high - low) / 2;
        let mut crossings = Vec::new();

        for (index, &b) in points.iter().enumerate() {
            let a = points[(index + points.len() - 1) % points.len()];

            if (a.y > y) != (b.y > y) {
                crossings.push(a.x as f64 + (y - a.y) as f64 * (b.x - a.x) as f64 / (b.y - a.y) as f64);
            }
        }

        crossings.sort_by(f64::total_cmp);

        let (mut left, mut right) = (0.0, 0.0);

        for &[from, to] in crossings.as_chunks().0 {
            if to - from > right - left {
                (left, right) = (from, to);
            }
        }

        let point = Point::new((0.5 * (left + right)).round() as i64, y);

        (right > left && polygon.surrounds(point)).then_some(point)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn polygon(points: &[(i64, i64)]) -> Polygon {
        Polygon::new(points.iter().map(|&(x, y)| Point::new(x, y)).collect())
    }

    /// From OrcaSlicer's test_clipper_utils.cpp.
    #[test]
    fn a_place_inside_is_found_where_there_is_one() {
        const MM: i64 = 1_000_000;

        // A side at half the height of the whole, two halves joined by a neck of one unit, and a spike as thin.
        let wide = [
            polygon(
                &[(0, 0), (2, 0), (2, 5), (8, 5), (8, 0), (10, 0), (10, 10), (0, 10)].map(|(x, y)| (x * MM, y * MM)),
            ),
            polygon(&[
                (0, 0),
                (100, 0),
                (100, 5),
                (51, 5),
                (51, 25),
                (100, 25),
                (100, 30),
                (0, 30),
                (0, 25),
                (50, 25),
                (50, 5),
                (0, 5),
            ]),
            polygon(&[
                (0, 0),
                (MM, 0),
                (MM, MM),
                (500_001, MM),
                (500_001, 5 * MM),
                (500_000, 5 * MM),
                (500_000, MM),
                (0, MM),
            ]),
        ];

        for mut polygon in wide {
            for _ in 0..2 {
                let place = place_inside(&polygon).expect("there is room");

                assert!(polygon.surrounds(place), "{place:?}");

                polygon.points.reverse();
            }
        }

        // One unit thick everywhere.
        let strip = polygon(&[(0, 0), (1000, 0), (1000, 1), (0, 1)]);
        let rows = (1..100).step_by(2).flat_map(|y| [(100, y), (1, y), (1, y + 1), (100, y + 1)]);
        let comb: Vec<_> = [(0, 0), (100, 0)].into_iter().chain(rows).chain([(0, 100)]).collect();

        assert_eq!([place_inside(&strip), place_inside(&polygon(&comb))], [None; 2]);
    }
}
