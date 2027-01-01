// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: AABBTreeLines.hpp, AABBTreeIndirect.hpp and Line.hpp.

//! Finds the lines that are near a point or that cross another line, without looking at all of them.

use crabslicer_geometry::{Bounds, Point};

use crate::solid::EPSILON;

pub(super) type Line = (Point, Point);

/// Lines in halves of halves. Of lines equally close, the first one met counts, so the order is OrcaSlicer's.
pub(super) struct LineTree {
    lines: Vec<Line>,
    root: Option<Node>,
}

enum Node {
    Leaf(usize, Bounds),
    Halves(Box<[Node; 2]>, Bounds),
}

/// Whether a coordinate or the other one is meant.
#[derive(Clone, Copy, PartialEq)]
enum Axis {
    X,
    Y,
}

impl Axis {
    fn of(self, point: Point) -> i64 {
        if self == Self::X { point.x } else { point.y }
    }

    fn other(self) -> Self {
        if self == Self::X { Self::Y } else { Self::X }
    }
}

struct Entry {
    line: usize,
    bounds: Bounds,
    middle: Point,
}

impl LineTree {
    pub fn new(lines: Vec<Line>) -> Self {
        let mut entries: Vec<Entry> = lines
            .iter()
            .enumerate()
            .map(|(line, &(a, b))| Entry { line, bounds: around(a, b), middle: middle_of(a, b) })
            .collect();

        let root = (!entries.is_empty()).then(|| Node::new(&mut entries));

        Self { lines, root }
    }

    /// The line closest to a point.
    pub fn closest(&self, point: Point) -> Option<Line> {
        let mut best = (f64::INFINITY, None);

        if let Some(root) = &self.root {
            root.find_closest(&self.lines, point, &mut best);
        }

        best.1.map(|line| self.lines[line])
    }

    /// Where a line crosses those in the tree, from its start on.
    pub fn crossings(&self, line: Line) -> Vec<Point> {
        let mut crossings = Vec::new();

        if let Some(root) = &self.root {
            root.find_crossings(&self.lines, line, around(line.0, line.1), &mut crossings);
        }

        crossings.sort_by(|a, b| line.0.distance_squared(*a).total_cmp(&line.0.distance_squared(*b)));

        crossings
    }

    /// Whether a point is inside the contours that the lines make up.
    pub fn is_inside(&self, point: Point) -> bool {
        // Counted along one axis, and along the other one when that leaves it open.
        let count = |axis| self.root.as_ref().and_then(|root| root.count_sides(&self.lines, point, axis));

        [Axis::X, Axis::Y]
            .into_iter()
            .map(count)
            .find_map(|sides| match sides {
                Some((before, after)) if before % 2 != after % 2 => None,
                Some((before, _)) => Some(before % 2 == 1),
                None => Some(false),
            })
            .unwrap_or(false)
    }
}

impl Node {
    fn new(entries: &mut [Entry]) -> Self {
        if let [only] = entries {
            return Self::Leaf(only.line, only.bounds);
        }

        let bounds = entries.iter().map(|entry| entry.bounds).reduce(merged).expect("a tree has lines");
        let is_tall = bounds.max.y - bounds.min.y > bounds.max.x - bounds.min.x;
        let middle = (entries.len() - 1) / 2;
        split(entries, middle, if is_tall { Axis::Y } else { Axis::X });

        let (left, right) = entries.split_at_mut(middle + 1);

        Self::Halves(Box::new([Self::new(left), Self::new(right)]), bounds)
    }

    fn bounds(&self) -> Bounds {
        match self {
            Self::Leaf(_, bounds) | Self::Halves(_, bounds) => *bounds,
        }
    }

    fn find_closest(&self, lines: &[Line], point: Point, best: &mut (f64, Option<usize>)) {
        let halves = match self {
            Self::Leaf(line, _) => {
                let distance = distance_squared(lines[*line], point);

                if distance < best.0 {
                    *best = (distance, Some(*line));
                }

                return;
            }
            Self::Halves(halves, _) => halves,
        };

        let is_around = halves.each_ref().map(|half| contains(half.bounds(), point));
        let distances = halves.each_ref().map(|half| distance_to_bounds(half.bounds(), point));

        for half in 0..2 {
            if is_around[half] {
                halves[half].find_closest(lines, point, best);
            }
        }

        for half in if distances[0] < distances[1] { [0, 1] } else { [1, 0] } {
            if !is_around[half] && distances[half] < best.0 {
                halves[half].find_closest(lines, point, best);
            }
        }
    }

    fn find_crossings(&self, lines: &[Line], line: Line, bounds: Bounds, crossings: &mut Vec<Point>) {
        match self {
            Self::Leaf(index, _) => crossings.extend(crossing(line, lines[*index])),
            Self::Halves(halves, _) => {
                for half in halves.iter().filter(|half| half.bounds().overlaps(bounds)) {
                    half.find_crossings(lines, line, bounds, crossings);
                }
            }
        }
    }

    /// How many lines a point has before and after it, looking along an axis. `None` when it is on one.
    fn count_sides(&self, lines: &[Line], point: Point, axis: Axis) -> Option<(u32, u32)> {
        let other = axis.other();
        let place = other.of(point);

        let halves = match self {
            Self::Leaf(index, _) => {
                let (a, b) = lines[*index];

                let [(low, high), (from, to)] = [axis, other].map(|axis| {
                    let (a, b) = (axis.of(a), axis.of(b));

                    (a.min(b), a.max(b))
                });

                if place < from || place >= to {
                    return Some((0, 0));
                }

                let part = (place - other.of(a)) as f64 / (other.of(b) - other.of(a)) as f64;
                let at = axis.of(a) as f64 + part * (axis.of(b) - axis.of(a)) as f64;
                let along = axis.of(point);

                return if along > high || (along >= low && along as f64 > at) {
                    Some((1, 0))
                } else if along < low || (along as f64) < at {
                    Some((0, 1))
                } else {
                    None
                };
            }
            Self::Halves(halves, _) => halves,
        };

        let mut count = (0, 0);

        for half in halves.iter() {
            let bounds = half.bounds();

            if other.of(bounds.min) <= place && other.of(bounds.max) >= place {
                let (before, after) = half.count_sides(lines, point, axis)?;
                count = (count.0 + before, count.1 + after);
            }
        }

        Some(count)
    }
}

/// Moves the entries so that those up to `wanted` come before the others along an axis.
fn split(entries: &mut [Entry], wanted: usize, axis: Axis) {
    let place = |entry: &Entry| axis.of(entry.middle);
    let (mut left, mut right) = (0, entries.len() - 1);

    while left < right {
        let center = (left + right) / 2;

        for (a, b) in [(left, center), (left, right), (center, right)] {
            if place(&entries[a]) > place(&entries[b]) {
                entries.swap(a, b);
            }
        }

        if right <= left + 2 {
            return;
        }

        let pivot = place(&entries[center]);
        let (mut i, mut j) = (left, right - 1);
        entries.swap(center, j);

        loop {
            i += 1;

            while place(&entries[i]) < pivot {
                i += 1;
            }

            j -= 1;

            while place(&entries[j]) > pivot && i < j {
                j -= 1;
            }

            if i >= j {
                break;
            }

            entries.swap(i, j);
        }

        entries.swap(i, right - 1);

        match wanted.cmp(&i) {
            std::cmp::Ordering::Less => right = i - 1,
            std::cmp::Ordering::Equal => return,
            std::cmp::Ordering::Greater => left = i + 1,
        }
    }
}

fn around(a: Point, b: Point) -> Bounds {
    Bounds { min: Point::new(a.x.min(b.x), a.y.min(b.y)), max: Point::new(a.x.max(b.x), a.y.max(b.y)) }
}

fn merged(a: Bounds, b: Bounds) -> Bounds {
    Bounds { min: around(a.min, b.min).min, max: around(a.max, b.max).max }
}

fn middle_of(a: Point, b: Point) -> Point {
    let half = |a: i64, b: i64| ((a + b) as f64 * 0.5) as i64;

    Point::new(half(a.x, b.x), half(a.y, b.y))
}

fn contains(bounds: Bounds, point: Point) -> bool {
    bounds.overlaps(Bounds { min: point, max: point })
}

fn distance_to_bounds(bounds: Bounds, point: Point) -> f64 {
    let outside = |low: i64, high: i64, place: i64| i128::from((low - place).max(place - high).max(0));
    let x = outside(bounds.min.x, bounds.max.x, point.x);
    let y = outside(bounds.min.y, bounds.max.y, point.y);

    (x * x + y * y) as f64
}

type Vector = (f64, f64);

fn minus(a: Point, b: Point) -> Vector {
    ((a.x - b.x) as f64, (a.y - b.y) as f64)
}

fn dot(a: Vector, b: Vector) -> f64 {
    a.0 * b.0 + a.1 * b.1
}

fn cross(a: Vector, b: Vector) -> f64 {
    a.0 * b.1 - a.1 * b.0
}

fn distance_squared((a, b): Line, point: Point) -> f64 {
    let (along, to) = (minus(b, a), minus(point, a));
    let length_squared = dot(along, along);
    let part = if length_squared == 0.0 { 0.0 } else { dot(to, along) / length_squared };

    let apart = if part <= 0.0 {
        to
    } else if part >= 1.0 {
        minus(point, b)
    } else {
        (part * along.0 - to.0, part * along.1 - to.1)
    };

    dot(apart, apart)
}

/// Where two lines cross, on the first one and cut off to whole units.
fn crossing(first: Line, second: Line) -> Option<Point> {
    let (along, other) = (minus(first.1, first.0), minus(second.1, second.0));
    let denominator = cross(along, other);

    if denominator.abs() < EPSILON {
        return None;
    }

    let apart = minus(first.0, second.0);
    let part = cross(other, apart) / denominator;
    let is_on_both = [part, cross(along, apart) / denominator].iter().all(|part| (0.0..=1.0).contains(part));

    is_on_both.then(|| {
        let at = |start: i64, along: f64| (start as f64 + part * along) as i64;

        Point::new(at(first.0.x, along.0), at(first.0.y, along.1))
    })
}
