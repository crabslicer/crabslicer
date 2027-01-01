// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: AABBTreeLines.hpp.

//! Tells how far a place is from the outlines of a layer, and on which side.

use crabslicer_geometry::{Region, Scale};

type Place = [f64; 2];
type Line = (Place, Place);

/// Lines of closed contours, in millimetres, in halves of halves.
pub struct OutlineTree(Option<Node>);

struct Node {
    min: Place,
    max: Place,
    content: Content,
}

enum Content {
    Line(Line),
    Halves(Box<[Node; 2]>),
}

impl OutlineTree {
    pub fn new(regions: &[Region], scale: Scale) -> Self {
        let mut lines: Vec<Line> = Vec::new();

        for polygon in regions.iter().flat_map(Region::polygons) {
            let place = |index: usize| {
                let point = polygon.points[index % polygon.points.len()];

                [point.x, point.y].map(|value| value as f64 * scale.mm_per_unit())
            };

            lines.extend((0..polygon.points.len()).map(|index| (place(index), place(index + 1))));
        }

        Self((!lines.is_empty()).then(|| Node::new(&mut lines)))
    }

    /// In millimetres, negative inside. Without outlines, everything is infinitely far outside.
    pub fn distance(&self, place: Place) -> f64 {
        let Some(root) = &self.0 else {
            return f64::INFINITY;
        };

        let mut least = f64::INFINITY;
        root.find_least(place, &mut least);

        least.sqrt() * self.side(place)
    }

    /// Where a straight line crosses the outlines, in order.
    pub fn crossings(&self, from: Place, to: Place) -> Vec<Place> {
        let mut found = Vec::new();

        if let Some(root) = &self.0 {
            root.find_crossings((from, to), &mut found);
        }

        let distance = |place: &Place| {
            let [x, y] = [place[0] - from[0], place[1] - from[1]];

            x * x + y * y
        };

        found.sort_by(|a, b| distance(a).total_cmp(&distance(b)));

        found
    }

    /// 1 outside, -1 inside and 0 on an outline.
    fn side(&self, place: Place) -> f64 {
        // Counted along one axis, and along the other one when that leaves it open.
        for axis in [0, 1] {
            match self.0.as_ref().and_then(|root| root.count_sides(place, axis)) {
                None => return 0.0,
                Some((before, after)) if before % 2 == after % 2 => return if before % 2 == 1 { -1.0 } else { 1.0 },
                Some(_) => {}
            }
        }

        0.0
    }
}

impl Node {
    fn new(lines: &mut [Line]) -> Self {
        let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);

        for (a, b) in lines.iter() {
            for axis in 0..2 {
                min[axis] = min[axis].min(a[axis]).min(b[axis]);
                max[axis] = max[axis].max(a[axis]).max(b[axis]);
            }
        }

        if let [line] = lines {
            return Self { min, max, content: Content::Line(*line) };
        }

        let axis = usize::from(max[1] - min[1] > max[0] - min[0]);
        let half = lines.len() / 2;
        let middle = |(a, b): &Line| a[axis] + b[axis];
        lines.select_nth_unstable_by(half, |a, b| middle(a).total_cmp(&middle(b)));
        let (low, high) = lines.split_at_mut(half);

        Self { min, max, content: Content::Halves(Box::new([Self::new(low), Self::new(high)])) }
    }

    fn distance_to_bounds(&self, place: Place) -> f64 {
        let outside = |axis: usize| (self.min[axis] - place[axis]).max(place[axis] - self.max[axis]).max(0.0);
        let (x, y) = (outside(0), outside(1));

        x * x + y * y
    }

    fn find_least(&self, place: Place, least: &mut f64) {
        match &self.content {
            Content::Line(line) => *least = least.min(distance_squared(*line, place)),
            Content::Halves(halves) => {
                let distances = halves.each_ref().map(|half| half.distance_to_bounds(place));

                for half in if distances[1] < distances[0] { [1, 0] } else { [0, 1] } {
                    if distances[half] <= *least {
                        halves[half].find_least(place, least);
                    }
                }
            }
        }
    }

    fn find_crossings(&self, line: Line, found: &mut Vec<Place>) {
        match &self.content {
            Content::Line(other) => found.extend(crossing(line, *other)),
            Content::Halves(halves) => {
                let touches = |half: &Node| {
                    (0..2).all(|axis| {
                        let (from, to) = (line.0[axis], line.1[axis]);

                        half.min[axis] <= from.max(to) && from.min(to) <= half.max[axis]
                    })
                };

                for half in halves.iter().filter(|half| touches(half)) {
                    half.find_crossings(line, found);
                }
            }
        }
    }

    /// How many lines a place has before and after it, looking along an axis. `None` when it is on one.
    fn count_sides(&self, place: Place, axis: usize) -> Option<(u32, u32)> {
        let other = 1 - axis;

        if place[other] < self.min[other] || place[other] > self.max[other] {
            return Some((0, 0));
        }

        let (a, b) = match &self.content {
            Content::Line(line) => *line,
            Content::Halves(halves) => {
                let [low, high] = halves.each_ref().map(|half| half.count_sides(place, axis));
                let (low, high) = (low?, high?);

                return Some((low.0 + high.0, low.1 + high.1));
            }
        };

        if place[other] >= self.max[other] {
            return Some((0, 0));
        }

        let share = (place[other] - a[other]) / (b[other] - a[other]);
        let at = a[axis] + share * (b[axis] - a[axis]);
        let along = place[axis];

        if along > self.max[axis] || along >= self.min[axis] && along > at {
            Some((1, 0))
        } else if along < self.min[axis] || along < at {
            Some((0, 1))
        } else {
            None
        }
    }
}

fn crossing((a, b): Line, (c, d): Line) -> Option<Place> {
    /// In mm². Lines are as good as parallel below this.
    const LEAST: f64 = 1e-4;

    let minus = |a: Place, b: Place| [a[0] - b[0], a[1] - b[1]];
    let cross = |a: Place, b: Place| a[0] * b[1] - a[1] * b[0];
    let (along, other, apart) = (minus(b, a), minus(d, c), minus(a, c));
    let area = cross(along, other);

    if area.abs() < LEAST {
        return None;
    }

    let shares = [cross(other, apart) / area, cross(along, apart) / area];
    let is_on_both = shares.iter().all(|share| (0.0..=1.0).contains(share));

    is_on_both.then(|| [a[0] + shares[0] * along[0], a[1] + shares[0] * along[1]])
}

fn distance_squared((a, b): Line, place: Place) -> f64 {
    let minus = |a: Place, b: Place| [a[0] - b[0], a[1] - b[1]];
    let dot = |a: Place, b: Place| a[0] * b[0] + a[1] * b[1];
    let (along, to) = (minus(b, a), minus(place, a));
    let length_squared = dot(along, along);
    let share = if length_squared == 0.0 { 0.0 } else { dot(to, along) / length_squared };

    let apart = if share <= 0.0 {
        to
    } else if share >= 1.0 {
        minus(place, b)
    } else {
        minus([share * along[0], share * along[1]], to)
    };

    dot(apart, apart)
}

#[cfg(test)]
mod tests {
    use crabslicer_geometry::{Point, Polygon};

    use super::*;

    #[test]
    fn is_negative_inside() {
        let square = |from: i64, to: i64| {
            let corners = [(from, from), (to, from), (to, to), (from, to)];

            Polygon::new(corners.iter().map(|&(x, y)| Point::new(x * 1_000_000, y * 1_000_000)).collect())
        };

        let mut hole = square(4, 6);
        hole.points.reverse();
        let tree = OutlineTree::new(&[Region::new(square(0, 10), vec![hole])], Scale::STANDARD);

        for (place, expected) in [([1.0, 5.0], -1.0), ([5.0, 5.0], 1.0), ([13.0, 14.0], 5.0), ([10.0, 3.0], 0.0)] {
            assert!((tree.distance(place) - expected).abs() < 1e-9, "{place:?}");
        }

        assert_eq!(OutlineTree::new(&[], Scale::STANDARD).distance([0.0, 0.0]), f64::INFINITY);
    }
}
