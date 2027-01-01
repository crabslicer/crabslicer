// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode/SeamContour.cpp and tests/libslic3r/test_seam_contour.cpp.

//! Finds which outer walls go on in the next layer as which, so that seams stay on the same wall.

use std::collections::HashMap;

use crabslicer_geometry::math;

type Vector = [f64; 2];

/// How far the bounds of a wall may be off in the next layer to be taken for the same wall, in nozzle widths.
const BOUNDS: f64 = 1.25;

/// How far apart two walls may be to be as good as at the same place, in widths of the wall.
const NOISE: f64 = 0.125;

/// The least cosine of the angle between the directions two walls face: 60 degrees.
const FACING: f64 = 0.5;

/// A wall is out only if another one is closer by this many widths, and faces the same way better by this many degrees.
const CLOSER: f64 = 0.25;
const BETTER: f64 = 5.0;

/// Shorter lines than this, in square millimetres, have no direction.
const SHORTEST: f64 = 1e-18;

/// An outer wall, in millimetres, counter-clockwise also around a hole.
#[derive(Clone, Debug)]
pub struct Contour {
    pub points: Vec<Vector>,
    pub is_hole: bool,

    /// Whether it is known if it is a hole.
    pub is_reliable: bool,
    pub width: f64,
    pub nozzle: f64,
    min: Vector,
    max: Vector,
}

impl Contour {
    pub fn new(points: Vec<Vector>, is_hole: bool, is_reliable: bool, width: f64, nozzle: f64) -> Self {
        let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);

        for point in &points {
            for axis in 0..2 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }

        Self { points, is_hole, is_reliable, width, nozzle, min, max }
    }

    fn lines(&self) -> impl Iterator<Item = (Vector, Vector)> {
        self.points.iter().copied().zip(self.points.iter().copied().cycle().skip(1))
    }

    fn distance_to_bounds(&self, place: Vector) -> f64 {
        let outside = |axis: usize| (self.min[axis] - place[axis]).max(0.0) + (place[axis] - self.max[axis]).max(0.0);

        length([outside(0), outside(1)])
    }

    /// Which way a line faces: away from the material.
    fn facing(&self, along: Vector) -> Vector {
        let side = if self.is_hole { -1.0 } else { 1.0 };

        [side * along[1], side * -along[0]]
    }

    /// The closest place of the contour and how far it is, only on lines that face about one of these ways if given.
    fn closest(&self, place: Vector, ways: Option<&[Vector]>) -> (Vector, f64) {
        let mut best = ([0.0; 2], f64::INFINITY);

        for (from, to) in self.lines() {
            let along = minus(to, from);
            let squared = dot(along, along);

            if let Some(ways) = ways {
                if squared <= SHORTEST {
                    continue;
                }

                let facing = divided(self.facing(along), squared.sqrt());

                if !ways.iter().any(|&way| dot(way, facing) >= FACING) {
                    continue;
                }
            }

            let share = if squared > 0.0 { (dot(minus(place, from), along) / squared).clamp(0.0, 1.0) } else { 0.0 };
            let foot = [from[0] + share * along[0], from[1] + share * along[1]];
            let distance = length(minus(foot, place));

            if distance < best.1 {
                best = (foot, distance);
            }
        }

        best
    }

    /// Which ways the lines face that go through a place of the contour.
    fn ways(&self, place: Vector) -> Vec<Vector> {
        /// In millimetres.
        const ON_LINE: f64 = 1e-6;

        let way = |(from, to): (Vector, Vector)| {
            let along = minus(to, from);
            let squared = dot(along, along);

            if squared <= SHORTEST {
                return None;
            }

            let share = (dot(minus(place, from), along) / squared).clamp(0.0, 1.0);
            let foot = [from[0] + share * along[0], from[1] + share * along[1]];

            (length(minus(foot, place)) <= ON_LINE).then(|| {
                let side = if self.is_hole { -1.0 } else { 1.0 };
                let [x, y] = divided([along[1], -along[0]], squared.sqrt());

                [side * x, side * y]
            })
        };

        self.lines().filter_map(way).collect()
    }

    /// Whether a line to the right of a place crosses this an odd number of times.
    fn is_around(&self, [x, y]: Vector) -> bool {
        let crosses = |&([ax, ay], [bx, by]): &(Vector, Vector)| {
            (ay > y) != (by > y) && x < ax + (y - ay) * (bx - ax) / (by - ay)
        };

        self.lines().filter(crosses).count() % 2 == 1
    }
}

/// A wall of a layer.
type Place = (usize, usize);

/// Which walls of the next layer go on from a place. Without any, or where nobody knows, all of them may.
#[derive(Clone, Debug, PartialEq)]
enum Next {
    Known(Vec<usize>),
    Unknown,
}

pub struct Contours {
    layers: Vec<Vec<Contour>>,

    /// The same questions come again and again.
    known: HashMap<(Place, usize, bool, u64), Vec<usize>>,
}

impl Contours {
    pub fn new(layers: Vec<Vec<Contour>>) -> Self {
        Self { layers, known: HashMap::new() }
    }

    /// The walls of the layer above or below that go on from a point of a wall, if any is known to. `radius` is in
    /// millimetres.
    pub fn next(&mut self, wall: Place, point: usize, is_above: bool, radius: f64) -> &[usize] {
        let layers = &self.layers;
        let key = (wall, point, is_above, radius.to_bits());

        self.known.entry(key).or_insert_with(|| {
            let source = &layers[wall.0][wall.1];
            let target = if is_above { wall.0 + 1 } else { wall.0.wrapping_sub(1) };

            if !source.is_reliable || !radius.is_finite() || target >= layers.len() || source.points.len() < 3 {
                return Vec::new();
            }

            match find_next(layers, wall, source.points[point], target, radius, true) {
                Next::Known(walls) => walls,
                Next::Unknown => Vec::new(),
            }
        })
    }
}

/// The contours whose bounds are at most `reach` from a place along each axis.
fn near(layer: &[Contour], place: Vector, reach: f64) -> impl Iterator<Item = (usize, &Contour)> {
    layer.iter().enumerate().filter(move |(_, contour)| {
        !contour.points.is_empty()
            && (0..2).all(|axis| contour.min[axis] <= place[axis] + reach && place[axis] - reach <= contour.max[axis])
    })
}

fn is_in_material(layer: &[Contour], place: Vector) -> bool {
    near(layer, place, 0.0).filter(|(_, contour)| contour.is_reliable && contour.is_around(place)).count() % 2 == 1
}

fn is_near_wall(layer: &[Contour], place: Vector, noise: f64) -> bool {
    near(layer, place, noise)
        .any(|(_, contour)| contour.distance_to_bounds(place) <= noise && contour.closest(place, None).1 <= noise)
}

fn find_next(
    layers: &[Vec<Contour>],
    wall: Place,
    place: Vector,
    target: usize,
    radius: f64,
    checks_back: bool,
) -> Next {
    let (here, next) = (&layers[wall.0], &layers[target]);
    let source = &here[wall.1];
    let bounds = source.nozzle * BOUNDS;
    let noise = source.width * NOISE;
    let reach = radius.max(bounds).max(noise);

    if near(here, place, reach).chain(near(next, place, reach)).any(|(_, contour)| !contour.is_reliable) {
        return Next::Unknown;
    }

    let ways = source.ways(place);
    // A hole that closes may go on as a wall. Then only the closest place counts.
    let foot_on = |contour: &Contour| contour.closest(place, (contour.is_hole == source.is_hole).then_some(&ways[..]));

    let agreement = |contour: &Contour, foot: Vector| {
        let others = contour.ways(foot);
        let all = ways.iter().flat_map(|&way| others.iter().map(move |&other| dot(way, other)));

        all.fold(-1.0, f64::max)
    };

    let leads_back = |index: usize, foot: Vector| match find_next(layers, (target, index), foot, wall.0, radius, false)
    {
        Next::Known(walls) => Some(walls.contains(&wall.1)),
        Next::Unknown => None,
    };

    let candidates: Vec<(usize, &Contour)> =
        near(next, place, reach).filter(|(_, contour)| contour.points.len() >= 3).collect();

    let nearby: Vec<_> =
        candidates.iter().copied().filter(|(_, contour)| contour.distance_to_bounds(place) <= radius).collect();

    // Most walls go on with hardly a change.
    let has_same_bounds = |(_, contour): &&(usize, &Contour)| {
        contour.is_hole == source.is_hole
            && (0..2).all(|axis| {
                (contour.min[axis] - source.min[axis]).abs() <= bounds
                    && (contour.max[axis] - source.max[axis]).abs() <= bounds
            })
    };

    let mut same = candidates.iter().filter(has_same_bounds);

    if let (Some(&(index, contour)), None) = (same.next(), same.next()) {
        let goes_on = |contour: &Contour| {
            let (foot, distance) = foot_on(contour);

            (distance <= noise && agreement(contour, foot) >= FACING).then_some(foot)
        };

        if let Some(foot) = goes_on(contour) {
            let has_other = nearby.iter().any(|&(other, contour)| {
                other != index && contour.distance_to_bounds(place) <= noise && goes_on(contour).is_some()
            });

            if !has_other {
                match if checks_back { leads_back(index, foot) } else { Some(true) } {
                    None => return Next::Unknown,
                    Some(true) => return Next::Known(vec![index]),
                    Some(false) => {}
                }
            }
        }
    }

    // How far each is, and by how many degrees it faces another way.
    let mut found: Vec<(usize, f64, f64)> = Vec::new();

    for &(index, contour) in &nearby {
        let (foot, distance) = foot_on(contour);

        if distance > radius {
            continue;
        }

        let agreement = agreement(contour, foot);

        if agreement < FACING {
            continue;
        }

        // What is between the two must be material in one layer only.
        let is_between = distance <= noise
            || [0.25, 0.5, 0.75].into_iter().all(|share| {
                let [x, y] = minus(foot, place);
                let probe = [place[0] + share * x, place[1] + share * y];

                is_in_material(here, probe) != is_in_material(next, probe)
                    || is_near_wall(here, probe, noise)
                    || is_near_wall(next, probe, noise)
            });

        if !is_between {
            continue;
        }

        if checks_back {
            match leads_back(index, foot) {
                None => return Next::Unknown,
                Some(true) => {}
                Some(false) => continue,
            }
        }

        let degrees = math::acos(agreement.clamp(-1.0, 1.0)) * 180.0 / math::acos(-1.0);
        found.push((index, distance, degrees));
    }

    let margin = (source.width * CLOSER).max(1e-6);

    let is_best = |&&(_, distance, degrees): &&(usize, f64, f64)| {
        !found.iter().any(|other| other.1 + margin <= distance && other.2 + BETTER <= degrees)
    };

    Next::Known(found.iter().filter(is_best).map(|&(index, ..)| index).collect())
}

fn minus(a: Vector, b: Vector) -> Vector {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn length(vector: Vector) -> f64 {
    dot(vector, vector).sqrt()
}

fn divided([x, y]: Vector, by: f64) -> Vector {
    [x / by, y / by]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(from: f64, to: f64, is_hole: bool) -> Contour {
        Contour::new(vec![[from, from], [to, from], [to, to], [from, to]], is_hole, true, 0.4, 0.4)
    }

    #[test]
    fn a_wall_goes_on_as_itself() {
        let layer = || vec![square(0.0, 20.0, false), square(1.0, 19.0, true)];
        let mut contours = Contours::new(vec![layer(), layer()]);

        assert_eq!(contours.next((0, 0), 1, true, 1.6), [0]);
        assert_eq!(contours.next((0, 1), 1, true, 1.6), [1]);
        assert_eq!(contours.next((1, 1), 1, false, 1.6), [1]);
        // There is no layer there.
        assert!(contours.next((1, 1), 1, true, 1.6).is_empty());
    }

    #[test]
    fn a_wall_that_moves_is_followed() {
        let mut contours = Contours::new(vec![vec![square(0.0, 20.0, false)], vec![square(1.0, 19.0, false)]]);

        assert_eq!(contours.next((0, 0), 0, true, 1.6), [0]);
        assert!(contours.next((0, 0), 0, true, 1.0).is_empty());
    }

    fn rectangle(left: f64, right: f64, front: f64, back: f64) -> Contour {
        Contour::new(vec![[left, front], [right, front], [right, back], [left, back]], false, true, 0.4, 0.4)
    }

    fn circle(radius: f64, [x, y]: Vector, is_hole: bool, count: usize) -> Contour {
        let point = |index: usize| {
            let angle = std::f64::consts::TAU * index as f64 / count as f64;

            [x + radius * angle.cos(), y + radius * angle.sin()]
        };

        Contour::new((0..count).map(point).collect(), is_hole, true, 0.4, 0.4)
    }

    fn unknown(points: Vec<Vector>) -> Contour {
        Contour::new(points, false, false, 0.4, 0.4)
    }

    #[test]
    fn each_of_many_holes_goes_on_as_itself() {
        for (side, shrinks_by) in [(1, 0.0), (10, 0.1), (20, 0.1)] {
            let size = 3.0 * side as f64;

            let layer = |number: f64| {
                let hole = |index: usize| {
                    let place = [index % side, index / side].map(|value| 3.0 * value as f64);

                    circle(0.8 - number * shrinks_by, place, true, 16)
                };

                let holes = (0..side * side).map(hole);

                std::iter::once(rectangle(-2.0, size, -2.0, size)).chain(holes).collect()
            };

            let mut contours = Contours::new(vec![layer(0.0), layer(1.0)]);

            for index in [1, side * side / 2 + 1, side * side] {
                assert_eq!(contours.next((0, index), 0, true, 1.6), [index]);
            }
        }
    }

    #[test]
    fn a_tube_that_moves_keeps_its_walls_apart() {
        let layer =
            |x: f64, count: usize| vec![circle(3.0, [x, 0.0], true, count), circle(4.0, [x, 0.0], false, count)];

        let mut contours = Contours::new(vec![layer(0.0, 64), layer(0.3, 97)]);

        assert_eq!(contours.next((0, 0), 0, true, 1.6), [0]);
        assert_eq!(contours.next((0, 1), 0, true, 1.6), [1]);
    }

    #[test]
    fn a_wall_that_splits_goes_on_as_both() {
        let mut source = rectangle(0.0, 10.0, 0.0, 10.0).points;
        source.insert(1, [5.0, 0.0]);
        let source = || Contour::new(source.clone(), false, true, 0.4, 0.4);
        let halves = || vec![rectangle(0.0, 4.9, 0.0, 10.0), rectangle(6.2, 10.0, 0.0, 10.0)];

        assert_eq!(Contours::new(vec![vec![source()], halves()]).next((0, 0), 1, true, 1.6), [0, 1]);
        assert_eq!(Contours::new(vec![halves(), vec![source()]]).next((1, 0), 1, false, 1.6), [0, 1]);

        // Too far away for the question itself, but not for the one back from the second half.
        let line = || unknown(vec![[7.2, -0.2], [7.2, 0.2]]);

        assert!(Contours::new(vec![vec![source(), line()], halves()]).next((0, 0), 1, true, 1.6).is_empty());
    }

    #[test]
    fn nothing_is_said_next_to_an_open_wall() {
        for (at, is_known) in [(-1.0, false), (100.0, true)] {
            let open = rectangle(at, at + 12.0, at, at + 12.0).points;
            let next = vec![rectangle(0.2, 10.2, 0.2, 10.2), unknown(open)];
            let mut contours = Contours::new(vec![vec![rectangle(0.0, 10.0, 0.0, 10.0)], next]);

            assert_eq!(contours.next((0, 0), 0, true, 1.6), if is_known { &[0][..] } else { &[] });
            assert!(contours.next((1, 1), 0, false, 1.6).is_empty());
        }
    }
}
