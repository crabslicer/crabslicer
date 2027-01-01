// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: Arachne/WallToolPaths.cpp, Arachne/utils/SquareGrid.cpp and linearAlg2D.hpp.

//! Makes outlines simple enough for their skeleton: with no very short sides, and with no side too close to another.

use std::collections::HashMap;
use std::f32::consts::PI as HALF_TURN;
use std::f64::consts::PI;

use crabslicer_geometry::{Point, Polygon, math};

use super::plane::{closest_between, closest_on_endless, cross, crossing, divided, dot, length, minus};

/// Takes out points that are not missed: those less than `deviation` from where the outline goes without them.
pub fn simplify(outlines: &mut Vec<Polygon>, resolution: i64, deviation: i64, half_hundredth: i64) {
    let limits = Limits { shortest: resolution * resolution, deviation: deviation * deviation, half_hundredth };

    for outline in outlines.iter_mut() {
        simplify_outline(&mut outline.points, limits);
    }

    outlines.retain(|outline| outline.points.len() >= 3);
}

/// Squared, all but 0.005 mm.
#[derive(Clone, Copy)]
pub struct Limits {
    pub shortest: i64,
    pub deviation: i64,
    pub half_hundredth: i64,
}

impl Limits {
    /// Whether `point` is next to where `previous` was, so that it may go whatever else there is.
    pub fn is_tiny(&self, squared: i64) -> bool {
        squared < self.half_hundredth * self.half_hundredth
    }

    /// Whether `point` is as good as on the line from `previous` to `next`.
    pub fn is_straight(&self, height: i64, previous: Point, point: Point, next: Point) -> bool {
        height <= self.half_hundredth * self.half_hundredth
            && closest_on_endless(point, previous, next).1.sqrt() <= self.half_hundredth as f64
    }
}

/// How far from the line over `base` the points were that are gone, squared, from twice the area between.
pub fn height_of(area: i64, base: i64) -> i64 {
    (area as f64 * area as f64 / base as f64) as i64
}

pub fn squared(vector: Point) -> i64 {
    dot(vector, vector)
}

fn simplify_outline(points: &mut Vec<Point>, limits: Limits) {
    let count = points.len();

    if count <= 3 {
        if count < 3 {
            points.clear();
        }
        return;
    }

    let mut result: Vec<Point> = Vec::new();
    let (mut previous, mut before) = (points[count - 1], points[count - 2]);
    let mut area = cross(previous, points[0]);

    for index in 0..count {
        let mut current = points[index];
        let next = match points.get(index + 1) {
            Some(&next) => next,
            None if result.len() > 1 => result[0],
            None => points[0],
        };

        // Twice the area between the outline and the line past the points that are gone.
        let next_area = cross(current, next);
        area = area.wrapping_add(next_area);

        let side = squared(minus(current, previous));
        let base = squared(minus(next, previous));

        if limits.is_tiny(side) || base == 0 {
            continue;
        }

        let height = height_of(area.wrapping_add(cross(next, previous)), base);

        if limits.is_straight(height, previous, current, next) {
            continue;
        }

        if side < limits.shortest && height <= limits.deviation {
            if squared(minus(current, next)) <= 4 * limits.shortest {
                continue;
            }

            // A short side before a long one goes, and the sides beside it are made longer.
            let corner = crossing(before, previous, current, next).filter(|&corner| {
                closest_on_endless(corner, previous, current).1 <= limits.deviation as f64
                    && squared(minus(corner, previous)) <= limits.shortest
                    && squared(minus(corner, next)) <= limits.shortest
            });

            if let Some(corner) = corner {
                current = corner;

                if result.pop().is_some() {
                    previous = before;
                }
            }
        }

        area = next_area;
        before = previous;
        previous = current;
        result.push(current);
    }

    *points = result;
}

/// Which things are near a place.
pub struct Grid<T> {
    size: i64,
    cells: HashMap<(i64, i64), Vec<T>>,
}

impl<T: Copy> Grid<T> {
    pub fn new(size: i64) -> Self {
        Self { size, cells: HashMap::new() }
    }

    fn cell_of(&self, point: Point) -> (i64, i64) {
        (point.x / self.size, point.y / self.size)
    }

    pub fn insert(&mut self, point: Point, item: T) {
        self.cells.entry(self.cell_of(point)).or_default().push(item);
    }

    /// Puts an item in every cell that the line from `a` to `b` comes through.
    fn insert_line(&mut self, a: Point, b: Point, item: T) {
        let (start, end) = if b.x < a.x { (b, a) } else { (a, b) };
        let (start_cell, end_cell) = (self.cell_of(start), self.cell_of(end));
        let sign = |number: i64| if number >= 0 { 1 } else { -1 };
        let (height, direction) = (end.y - start.y, sign(end.y - start.y));
        let (mut x, mut y) = start_cell;

        while y * direction <= end_cell.1 * direction {
            let next = (y + if sign(y) == direction || y == 0 { direction } else { 0 }) * self.size;
            let last = if height == 0 {
                end_cell.0
            } else {
                let area = (end.x - start.x) * (next - start.y);
                let crossing = start.x + area / height;
                let last = (crossing + i64::from(crossing < 0 && area % height != 0)) / self.size;

                if last < start_cell.0 { x } else { last }
            };

            for x in x..=last {
                self.cells.entry((x, y)).or_default().push(item);

                if (x, y) == end_cell {
                    return;
                }
            }

            x = last;
            y += direction;
        }
    }

    /// Everything in the cells around a place, in order. Some things may be there several times.
    pub fn near(&self, point: Point, radius: i64) -> impl Iterator<Item = T> + '_ {
        let (left, bottom) = self.cell_of(Point::new(point.x - radius, point.y - radius));
        let (right, top) = self.cell_of(Point::new(point.x + radius, point.y + radius));

        (bottom..=top)
            .flat_map(move |y| (left..=right).map(move |x| (x, y)))
            .filter_map(|cell| self.cells.get(&cell))
            .flatten()
            .copied()
    }
}

/// Moves points away from sides that they are too close to.
pub fn keep_apart(outlines: &mut [Polygon], distance: i64, grid_size: i64) {
    if distance < 1 {
        return;
    }

    let half = (distance + 1) / 2;
    let step = (half - 2).max(2);
    let mut grid = Grid::new(grid_size);

    for (number, outline) in outlines.iter().enumerate() {
        for (index, &point) in outline.points.iter().enumerate() {
            grid.insert_line(point, outline.points[(index + 1) % outline.points.len()], (number, index));
        }
    }

    for number in 0..outlines.len() {
        let count = outlines[number].points.len();

        for index in 0..count {
            let start = outlines[number].points[index];

            for (other, side) in grid.near(start, distance) {
                let next = (side + 1) % outlines[other].points.len();

                if number == other && (index == side || index == next) {
                    continue;
                }

                let (a, b) = (outlines[other].points[side], outlines[other].points[next]);
                let point = outlines[number].points[index];

                if squared(minus(point, closest_between(point, a, b))) > half * half {
                    continue;
                }

                let following = outlines[number].points[(index + 1) % count];
                let is_left = cross(minus(b, a), minus(following, a)) > 0;
                let along = if is_left { minus(b, a) } else { minus(a, b) };
                let size = length(along);
                let point = &mut outlines[number].points[index];
                point.x += divided(-along.y * step, size);
                point.y += divided(along.x * step, size);
            }
        }
    }
}

/// Takes out points where an outline goes straight back.
pub fn remove_spikes(outlines: &mut Vec<Polygon>) {
    let is_spike = |last: Point, point: Point, next: Point| {
        let (before, after) = (minus(point, last), minus(next, point));
        dot(before, after) == -length(before) * length(after)
    };

    outlines.retain_mut(|outline| {
        let points = &outline.points;
        let mut result: Vec<Point> = Vec::new();
        let mut is_changed = false;

        for (index, &point) in points.iter().enumerate() {
            let last = result.last().or(points.last()).copied().unwrap_or_default();
            let Some(&next) = points.get(index + 1).or(result.first()) else {
                break;
            };

            if is_spike(last, point, next) {
                is_changed = true;

                while result.len() > 1 && is_spike(result[result.len() - 2], result[result.len() - 1], next) {
                    result.pop();
                }
            } else {
                result.push(point);
            }
        }

        if is_changed {
            outline.points = result;
        }

        !is_changed || outline.points.len() > 2
    });
}

/// The angle on the left of the way from `a` by `b` to `c`, from none to a whole turn.
fn angle_left(a: Point, b: Point, c: Point) -> f32 {
    let (to_a, to_c) = (minus(a, b), minus(c, b));
    let (along, across) = (dot(to_a, to_c), cross(to_a, to_c));

    if across == 0 {
        let is_back = if to_a.x != 0 { (to_a.x > 0) == (to_c.x > 0) } else { (to_a.y > 0) == (to_c.y > 0) };
        return if is_back { 0.0 } else { HALF_TURN };
    }

    let angle = -math::atan2(across as f64, along as f64) as f32;
    if angle >= 0.0 { angle } else { (PI * 2.0 + f64::from(angle)) as f32 }
}

/// Takes out points where an outline turns by less than `least`, or goes back.
pub fn remove_straight(outlines: &mut Vec<Polygon>, least: f64) {
    outlines.retain_mut(|outline| {
        while remove_straight_once(&mut outline.points, least) {}
        outline.points.len() >= 3
    });
}

/// Gives whether there may be more.
fn remove_straight_once(points: &mut Vec<Point>, least: f64) -> bool {
    let before = points.len();
    let mut is_open = vec![true; points.len()];

    loop {
        let count = points.len();

        if count <= 3 {
            return false;
        }

        let mut next_open = vec![false; count];
        let mut result = Vec::with_capacity(count);
        let mut index = 0;

        while index < count {
            let point = points[index];

            if !is_open[index] {
                result.push(point);
                index += 1;
                continue;
            }

            if index == count - 1 && next_open[0] {
                next_open[result.len()] = true;
                result.push(point);
                break;
            }

            let next = points[(index + 1) % count];
            let angle = angle_left(points[(index + count - 1) % count], point, next);
            let angle = f64::from(if angle >= HALF_TURN { angle - HALF_TURN } else { angle });

            if angle > least && angle < PI - least {
                result.push(point);
            } else if index != count - 1 {
                next_open[result.len()] = true;
                result.push(next);
                index += 1;
            }

            index += 1;
        }

        *points = result;

        if !next_open.contains(&true) {
            return points.len() != before;
        }

        is_open = next_open;
    }
}

/// Takes out small outlines, and the holes in them.
pub fn remove_small(outlines: &mut Vec<Polygon>, least: f64) {
    let (mut small_holes, mut index, mut count) = (Vec::new(), 0, outlines.len());

    while index < count {
        let area = area_of(&outlines[index].points);

        if area.abs() < least {
            if area >= 0.0 {
                count -= 1;
                outlines.swap(index, count);
                continue;
            }

            small_holes.extend(outlines[index].points.first().copied());
        }

        index += 1;
    }

    // OrcaSlicer means to take out the holes of outlines that are gone, but takes as many of what comes last.
    let removed = &outlines[count..];
    let lost = small_holes.iter().filter(|&&hole| removed.iter().any(|outline| outline.contains(hole))).count();
    outlines.truncate(count.saturating_sub(lost));
}

/// As Clipper has it. Negative for holes.
fn area_of(points: &[Point]) -> f64 {
    if points.len() < 3 {
        return 0.0;
    }

    let mut last = points[points.len() - 1];
    let mut sum = 0.0;

    for &point in points {
        sum += (last.x as f64 + point.x as f64) * (last.y as f64 - point.y as f64);
        last = point;
    }

    -sum * 0.5
}
