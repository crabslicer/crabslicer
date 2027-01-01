// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: clipper.offset.cpp in deps_src/clipper2, which is Angus Johnson's Clipper2 2.0.1
// (https://www.angusj.com, Boost Software License 1.0) with changes by OrcaSlicer's authors, and ClipperUtils.cpp.

//! Moves the sides of a polygon outwards or inwards.

use std::f64::consts::PI;

use crabslicer_geometry::{Point, Region, math};

use crate::engine::{ClipError, Clipper, FillRule, Operation, Role, Tree, is_in_range};
use crate::ring::{Rectangle, area};

/// How the gap at an outer corner is filled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Corner {
    /// Sharp, but cut off where the point would be further away than this many times the offset. Below 2 counts as 2.
    Miter(f64),

    /// Cut off at the offset distance.
    Square,

    /// Rounded, straying at most this far from a circle.
    Round(f64),
}

impl Default for Corner {
    /// What OrcaSlicer uses unless told otherwise.
    fn default() -> Self {
        Corner::Miter(3.0)
    }
}

/// How an open path ends once it has a width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Where the path does.
    Flat,
    Round,
}

type Paths = Vec<Vec<Point>>;

const DEFAULT_ARC_TOLERANCE: f64 = 0.25;

/// Sides shorter than this share of the offset are left out first.
const SHORTEST_EDGE: f64 = 0.005;

/// An offset smaller than this does nothing.
const LEAST_OFFSET: f64 = 0.5;

/// Moved contours, which may still overlap themselves and each other.
pub(crate) struct Moved {
    clipper: Clipper,
    rule: FillRule,
}

impl Moved {
    fn new(paths: &Paths, rule: FillRule) -> Self {
        let mut clipper = Clipper::new();
        clipper.add(paths.iter().map(Vec::as_slice), Role::Subject);

        Self { clipper, rule }
    }

    /// Contours that run the wrong way round: holes outside, outlines inside. They stay so.
    fn reversed(paths: &Paths) -> Self {
        let Self { clipper, .. } = Self::new(paths, FillRule::Negative);
        Self { clipper: clipper.reversed(), rule: FillRule::Negative }
    }

    pub(crate) fn paths(self) -> Result<Paths, ClipError> {
        self.clipper.execute(Operation::Union, self.rule)
    }

    pub(crate) fn tree(self) -> Result<Tree, ClipError> {
        self.clipper.execute_tree(Operation::Union, self.rule)
    }
}

fn check<'a>(paths: impl IntoIterator<Item = &'a [Point]>) -> Result<(), ClipError> {
    if paths.into_iter().all(is_in_range) { Ok(()) } else { Err(ClipError::OutOfRange) }
}

/// Offsets contours, holes the other way.
pub(crate) fn offset_contours<'a>(
    contours: impl IntoIterator<Item = &'a [Point]> + Clone,
    delta: f32,
    corner: Corner,
) -> Result<Moved, ClipError> {
    check(contours.clone())?;

    let (shortest, delta) = (shortest_side(delta), f64::from(delta));
    let paths: Paths = contours.into_iter().filter_map(|path| without_short_sides(path, shortest)).collect();
    let areas: Vec<f64> = paths.iter().map(|path| area(path)).collect();

    if are_holes_surrounded(&paths, &areas) {
        // Contours without an area would grow even now.
        if delta < 0.0 && areas.iter().all(|&area| area == 0.0) {
            return Ok(Moved::new(&Vec::new(), FillRule::Positive));
        }

        return Ok(offset_together(&paths, delta, corner));
    }

    let mut moved = Paths::new();

    for (path, area) in paths.into_iter().zip(areas) {
        if area != 0.0 || delta >= 0.0 {
            let delta = if area < 0.0 { -delta } else { delta };
            moved.append(&mut offset_together(&vec![path], delta, corner).paths()?);
        }
    }

    Ok(Moved::new(&moved, if delta > 0.0 { FillRule::NonZero } else { FillRule::Positive }))
}

/// Offsets one contour, as a hole if it runs clockwise. It stays so.
pub(crate) fn offset_contour(contour: &[Point], delta: f32, corner: Corner) -> Result<Moved, ClipError> {
    check([contour])?;

    let path = without_short_sides(contour, shortest_side(delta));
    let (delta, size) = (f64::from(delta), path.as_deref().map_or(0.0, area));
    let paths = path.filter(|_| size != 0.0 || delta >= 0.0).into_iter().collect();

    Ok(offset_together(&paths, if size < 0.0 { -delta } else { delta }, corner))
}

/// Only then can all contours be moved at once. Otherwise a hole by itself would be taken for an outline.
fn are_holes_surrounded(paths: &Paths, areas: &[f64]) -> bool {
    let bounds = |is_wanted: fn(f64) -> bool| {
        let wanted = paths.iter().zip(areas).filter(move |&(_, &area)| is_wanted(area));

        wanted.map(|(path, _)| Rectangle::of(path))
    };

    let outlines: Vec<Rectangle> = bounds(|area| area > 0.0).collect();

    bounds(|area| area < 0.0).all(|hole| outlines.iter().any(|outline| outline.surrounds(hole)))
}

/// Offsets regions, whichever way their contours run.
pub(crate) fn offset_regions(regions: &[Region], delta: f32, corner: Corner) -> Result<Moved, ClipError> {
    check(regions.iter().flat_map(Region::polygons).map(|polygon| &polygon.points[..]))?;

    let (shortest, delta) = (shortest_side(delta), f64::from(delta));
    let mut paths = Paths::new();

    for region in regions {
        let Some(mut outline) = without_short_sides(&region.outline.points, shortest) else {
            continue;
        };

        let size = area(&outline);

        if size == 0.0 {
            if delta >= 0.0 {
                paths.push(outline);
            }

            continue;
        }

        if size < 0.0 {
            outline.reverse();
        }

        paths.push(outline);

        for hole in &region.holes {
            let Some(mut hole) = without_short_sides(&hole.points, shortest) else {
                continue;
            };

            let size = area(&hole);

            if size > 0.0 {
                hole.reverse();
            }

            if size != 0.0 {
                paths.push(hole);
            }
        }
    }

    Ok(offset_together(&paths, delta, corner))
}

/// Gives paths a width: twice `delta`. One that ends where it starts has no ends, if those would be round.
pub(crate) fn offset_open<'a>(
    paths: impl IntoIterator<Item = &'a [Point]> + Clone,
    delta: f32,
    corner: Corner,
    end: End,
) -> Result<Moved, ClipError> {
    check(paths.clone())?;

    let shortest = shortest_side(delta);
    let delta = f64::from(delta);
    let mut moved = Paths::new();

    for path in paths.into_iter().filter(|path| !path.is_empty() && delta > 0.0) {
        let is_closed = end == End::Round && path.len() > 1 && path.first() == path.last();
        let count = if is_closed { count_to_start(path, shortest) } else { path.len() };
        let mut path = without_near_points(&path[..count], shortest);

        if delta < LEAST_OFFSET {
            moved.push(path);
        } else if is_closed && path.len() > 2 {
            // Both sides of it, by going round both ways.
            let mut offsetter = Offsetter::new(delta, corner, true);
            moved.push(offsetter.run(&path));
            path.reverse();
            moved.push(offsetter.run(&path));
        } else {
            moved.push(Offsetter::new(delta, corner, end == End::Round).run_open(&path, end));
        }
    }

    Ok(Moved::new(&moved, FillRule::Positive))
}

fn offset_together(paths: &Paths, delta: f64, corner: Corner) -> Moved {
    // The lowest contour must be an outline, so if it runs the wrong way, all do.
    let lowest = lowest_area(paths);
    let is_reversed = lowest.is_some_and(|area| area < 0.0);
    let union = if is_reversed { Moved::reversed } else { |paths: &Paths| Moved::new(paths, FillRule::Positive) };

    if delta.abs() < LEAST_OFFSET {
        return union(paths);
    }

    let delta = match lowest {
        None => delta.abs(),
        Some(_) if is_reversed => -delta,
        Some(_) => delta,
    };

    let mut offsetter = Offsetter::new(delta, corner, false);

    union(&paths.iter().map(|path| offsetter.run(path)).collect())
}

/// The area of the contour that reaches furthest down, where y is largest. Those without an area do not count.
fn lowest_area(paths: &Paths) -> Option<f64> {
    let mut lowest: Option<(Point, f64)> = None;

    for path in paths {
        // The first of those as far to the left.
        let Some(&bottom) =
            path.iter().reduce(|best, point| if (point.y, -point.x) > (best.y, -best.x) { point } else { best })
        else {
            continue;
        };

        if lowest.is_none_or(|(best, _)| (bottom.y, -bottom.x) > (best.y, -best.x)) {
            let area = area(path);

            if area != 0.0 {
                lowest = Some((bottom, area));
            }
        }
    }

    lowest.map(|(_, area)| area)
}

fn shortest_side(delta: f32) -> f64 {
    (f64::from(delta) * SHORTEST_EDGE).abs()
}

/// `None` if too little is left for an area.
fn without_short_sides(points: &[Point], shortest: f64) -> Option<Vec<Point>> {
    let points = without_near_points(&points[..count_to_start(points, shortest)], shortest);

    (points.len() >= 3).then_some(points)
}

/// How many points there are before those at the end that are near the first one.
fn count_to_start(points: &[Point], shortest: f64) -> usize {
    let is_apart = |&last: &Point| !is_near(last, points[0], shortest);

    points.iter().rposition(is_apart).map_or(points.len().min(1), |last| last + 1)
}

fn without_near_points(points: &[Point], shortest: f64) -> Vec<Point> {
    let mut result: Vec<Point> = Vec::with_capacity(points.len());

    for &point in points {
        if result.last().is_none_or(|&last| !is_near(point, last, shortest)) {
            result.push(point);
        }
    }

    result
}

fn is_near(a: Point, b: Point, shortest: f64) -> bool {
    if shortest > 0.0 { a.distance_squared(b) < shortest * shortest } else { a == b }
}

/// A direction, or a place between whole numbers.
#[derive(Clone, Copy)]
struct Vector {
    x: f64,
    y: f64,
}

impl Vector {
    fn plus(self, x: f64, y: f64) -> Self {
        Self { x: self.x + x, y: self.y + y }
    }

    /// As far on the other side of `middle`.
    fn mirrored(self, middle: Self) -> Self {
        Self { x: middle.x + (middle.x - self.x), y: middle.y + (middle.y - self.y) }
    }

    fn opposite(self) -> Self {
        Self { x: -self.x, y: -self.y }
    }
}

impl From<Point> for Vector {
    fn from(point: Point) -> Self {
        Self { x: point.x as f64, y: point.y as f64 }
    }
}

/// The direction square to the side from `a` to `b`, on its right.
fn normal(a: Point, b: Point) -> Vector {
    if a == b {
        return Vector { x: 0.0, y: 0.0 };
    }

    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let inverse = 1.0 / (dx * dx + dy * dy).sqrt();

    Vector { x: dy * inverse, y: -(dx * inverse) }
}

/// The sine and cosine of the turn from the side with normal `k` to the one with normal `j`.
fn turn(k: Vector, j: Vector) -> (f64, f64) {
    (j.y * k.x - k.y * j.x, j.x * k.x + j.y * k.y)
}

/// Where the lines cross, but not beyond the first one's ends. `None` if they are parallel.
fn cross_to([a, b]: [Vector; 2], [c, d]: [Vector; 2]) -> Option<Vector> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (other_dx, other_dy) = (d.x - c.x, d.y - c.y);
    let determinant = dy * other_dx - other_dy * dx;

    if determinant == 0.0 {
        return None;
    }

    let share = ((a.x - c.x) * other_dy - (a.y - c.y) * other_dx) / determinant;

    Some(if share <= 0.0 {
        a
    } else if share >= 1.0 {
        b
    } else {
        a.plus(share * dx, share * dy)
    })
}

struct Offsetter {
    delta: f64,
    corner: Corner,

    /// The cosine of a turn, plus one, below which a miter is cut off.
    miter_limit: f64,

    /// One step round a rounded corner.
    sin: f64,
    cos: f64,
    steps_per_radian: f64,
    result: Vec<Point>,
}

impl Offsetter {
    fn new(delta: f64, corner: Corner, has_round_ends: bool) -> Self {
        let size = delta.abs();
        let largest_tolerance = size * DEFAULT_ARC_TOLERANCE;

        let limit = match corner {
            Corner::Miter(limit) => limit.max(2.0),
            _ => 2.0,
        };

        let tolerance = match corner {
            Corner::Round(tolerance) if tolerance > 0.0 => tolerance.min(largest_tolerance),
            Corner::Round(_) => DEFAULT_ARC_TOLERANCE,
            _ => DEFAULT_ARC_TOLERANCE.min(largest_tolerance),
        };

        let (mut sin, mut cos, mut steps_per_radian) = (0.0, 0.0, 0.0);

        if matches!(corner, Corner::Round(_)) || has_round_ends {
            // Next to nothing counts as not given.
            let tolerance = if tolerance > 1e-12 { tolerance.min(size) } else { size * 0.002 };
            let steps = (PI / math::acos(1.0 - tolerance / size)).min(size * PI);
            (sin, cos) = (math::sin(2.0 * PI / steps), math::cos(2.0 * PI / steps));
            steps_per_radian = steps / (2.0 * PI);

            if delta < 0.0 {
                sin = -sin;
            }
        }

        Self { delta, corner, miter_limit: 2.0 / (limit * limit), sin, cos, steps_per_radian, result: Vec::new() }
    }

    fn run(&mut self, contour: &[Point]) -> Vec<Point> {
        let count = contour.len();
        let normals: Vec<_> = (0..count).map(|index| normal(contour[index], contour[(index + 1) % count])).collect();

        for index in 0..count {
            let before = (index + count - 1) % count;
            let (k, j) = (normals[before], normals[index]);
            let sides = [contour[before], contour[index], contour[(index + 1) % count]];

            if !self.move_inner_corner(sides, k, j) {
                self.move_corner(contour[before], contour[index], k, j);
            }
        }

        std::mem::take(&mut self.result)
    }

    /// Goes from the start of an open path along one side, round its end, and back along the other side.
    fn run_open(mut self, path: &[Point], end: End) -> Vec<Point> {
        let last = path.len() - 1;

        if last == 0 {
            return self.run_point(path[0]);
        }

        let normals: Vec<_> = path.windows(2).map(|side| normal(side[0], side[1])).collect();
        self.turn(path[0], normals[0], end);

        for index in 1..last {
            self.move_corner(path[index - 1], path[index], normals[index - 1], normals[index]);
        }

        // On the way back, a point's normal is that of the side it leads to.
        self.turn(path[last], normals[last - 1].opposite(), end);

        for index in (1..last).rev() {
            self.move_corner(path[index + 1], path[index], normals[index].opposite(), normals[index - 1].opposite());
        }

        self.result
    }

    fn run_point(mut self, point: Point) -> Vec<Point> {
        let size = self.delta;

        if size < 1.0 {
            return Vec::new();
        }

        if !matches!(self.corner, Corner::Round(_)) {
            let size = size.ceil();

            for (x, y) in [(-size, -size), (size, -size), (size, size), (-size, size)] {
                self.push(Vector::from(point).plus(x, y));
            }

            return self.result;
        }

        let steps = (self.steps_per_radian * 2.0 * PI).ceil();
        let steps = if steps <= 2.0 { (PI * ((size + size) / 2.0).sqrt()).floor() } else { steps };
        let (sin, cos) = (math::sin(2.0 * PI / steps), math::cos(2.0 * PI / steps));
        let (mut x, mut y) = (cos, sin);
        self.push(Vector::from(point).plus(size, 0.0));

        for _ in 1..steps as i64 {
            self.push(Vector::from(point).plus(size * x, size * y));
            (x, y) = (x * cos - y * sin, y * cos + x * sin);
        }

        self.result
    }

    /// At an end, to the side with this normal from the other one.
    fn turn(&mut self, point: Point, normal: Vector, end: End) {
        match end {
            End::Flat => {
                let (x, y) = (self.delta * normal.x, self.delta * normal.y);
                self.push(Vector::from(point).plus(-x, -y));
                self.push(Vector::from(point).plus(x, y));
            }
            End::Round => self.round_corner(point, normal.opposite(), normal, PI),
        }
    }

    fn push(&mut self, Vector { x, y }: Vector) {
        self.result.push(Point::new(x.round() as i64, y.round() as i64));
    }

    fn push_moved(&mut self, point: Point, normal: Vector) {
        self.push(Vector::from(point).plus(normal.x * self.delta, normal.y * self.delta));
    }

    /// Goes straight to where the moved sides cross, if both are long enough to reach there.
    fn move_inner_corner(&mut self, [before, point, after]: [Point; 3], k: Vector, j: Vector) -> bool {
        let (sin, cos) = turn(k, j);

        if before == point || cos <= -0.999 || sin * self.delta >= 0.0 {
            return false;
        }

        let reach = (self.delta * sin).abs() / (1.0 + cos);
        let least = 4.0 * reach * reach;

        if least > before.distance_squared(point) || least > point.distance_squared(after) {
            return false;
        }

        self.miter_corner(point, k, j, cos);

        true
    }

    fn move_corner(&mut self, before: Point, point: Point, k: Vector, j: Vector) {
        if before == point {
            return;
        }

        let (sin, cos) = turn(k, j);
        let sin = sin.clamp(-1.0, 1.0);

        if cos > -0.999 && sin * self.delta < 0.0 {
            // An inner corner. This makes a loop that runs the other way, which uniting then takes away.
            self.push_moved(point, k);
            self.result.push(point);
            self.push_moved(point, j);

            return;
        }

        match self.corner {
            Corner::Round(_) => self.round_corner(point, k, j, math::atan2(sin, cos)),
            _ if cos > 0.999 => self.miter_corner(point, k, j, cos),
            Corner::Miter(_) if cos > self.miter_limit - 1.0 => self.miter_corner(point, k, j, cos),
            _ => self.cut_corner(before, point, k, j),
        }
    }

    fn miter_corner(&mut self, point: Point, k: Vector, j: Vector, cos: f64) {
        let reach = self.delta / (1.0 + cos);
        self.push(Vector::from(point).plus((k.x + j.x) * reach, (k.y + j.y) * reach));
    }

    fn cut_corner(&mut self, before: Point, point: Point, k: Vector, j: Vector) {
        let (delta, size) = (self.delta, self.delta.abs());

        // Halfway between the directions of the two sides.
        let (x, y) = (-k.y + j.y, k.x + -j.x);
        let length = (x * x + y * y).sqrt();
        let inverse = 1.0 / length;
        let out = if length < 0.001 { Vector { x: 0.0, y: 0.0 } } else { Vector { x: x * inverse, y: y * inverse } };

        let middle = Vector::from(point).plus(size * out.x, size * out.y);
        let cut = [middle.plus(delta * out.y, delta * -out.x), middle.plus(delta * -out.y, delta * out.x)];
        let side = [before, point].map(|end| Vector::from(end).plus(k.x * delta, k.y * delta));
        let corner = cross_to(cut, side).unwrap_or(middle);

        self.push(corner);
        self.push(corner.mirrored(middle));
    }

    fn round_corner(&mut self, point: Point, k: Vector, j: Vector, angle: f64) {
        let (mut x, mut y) = (k.x * self.delta, k.y * self.delta);
        let steps = (self.steps_per_radian * angle.abs()).round().max(1.0) as i64;
        self.push(Vector::from(point).plus(x, y));

        for _ in 1..steps {
            (x, y) = (x * self.cos - self.sin * y, x * self.sin + y * self.cos);
            self.push(Vector::from(point).plus(x, y));
        }

        self.push_moved(point, j);
    }
}
