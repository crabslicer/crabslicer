// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: ClipperOffset in deps_src/clipper/clipper.cpp, which is Angus Johnson's Clipper 6.4.2
// (https://www.angusj.com, Boost Software License 1.0) with changes by the Slic3r and PrusaSlicer authors.

//! Moves the sides of a polygon outwards or inwards.

use std::f64::consts::PI;

use crabslicer_geometry::{Point, Polygon};

use crate::engine::{Bounds, ClipError, Clipper, FillRule, Operation, Role, Tree, round};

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

const DEFAULT_ARC_TOLERANCE: f64 = 0.25;

/// Sides shorter than this share of the offset are left out first.
const SHORTEST_EDGE: f64 = 0.005;

/// Offsets one contour. It is taken as solid whichever way it runs, and the result runs counter-clockwise.
pub(crate) fn offset_contour(points: &[Point], delta: f64, corner: Corner) -> Result<Vec<Vec<Point>>, ClipError> {
    let mut points = without_short_sides(points, (delta * SHORTEST_EDGE).abs());

    if points.len() < 3 {
        return Ok(Vec::new());
    }

    let mut contour = Polygon::new(std::mem::take(&mut points));
    contour.make_counter_clockwise();

    let moved = Offsetter::new(delta, corner).run(&contour.points);

    if delta > 0.0 {
        let mut clipper = Clipper::new();
        clipper.add([&moved[..]], Role::Subject);
        clipper.execute(Operation::Union, FillRule::Positive)
    } else {
        let mut result = framed([&moved[..]]).execute(Operation::Union, FillRule::Negative)?;

        // The frame.
        if !result.is_empty() {
            result.remove(0);
        }

        Ok(result)
    }
}

/// Shrunk contours overlap themselves with the wrong winding. Put in a frame that is then turned inside out, what is
/// left of them comes out as holes in it.
fn framed<'a>(paths: impl IntoIterator<Item = &'a [Point]>) -> Clipper {
    let mut clipper = Clipper::new().reversed();
    clipper.add(paths, Role::Subject);

    let Bounds { min, max } = clipper.bounds();
    let (left, right, low, high) = (min.x - 10, max.x + 10, min.y - 10, max.y + 10);
    let frame = [Point::new(left, high), Point::new(right, high), Point::new(right, low), Point::new(left, low)];
    clipper.add([&frame[..]], Role::Subject);

    clipper
}

/// Offsets every contour by itself, holes the other way, without uniting the results.
pub(crate) fn offset_each(paths: &[Vec<Point>], delta: f32, corner: Corner) -> Result<Vec<Vec<Point>>, ClipError> {
    let mut result = Vec::new();

    for path in paths {
        let is_outline = Polygon::new(path.clone()).is_counter_clockwise();
        let mut moved = offset_contour(path, f64::from(if is_outline { delta } else { -delta }), corner)?;

        if !is_outline {
            moved.iter_mut().for_each(|path| path.reverse());
        }

        result.append(&mut moved);
    }

    Ok(result)
}

/// Offsets outlines and holes that may touch or overlap afterwards.
pub(crate) fn offset_tree(paths: &[Vec<Point>], delta: f32, corner: Corner) -> Result<Tree, ClipError> {
    let moved = offset_each(paths, delta, corner)?;
    let moved = moved.iter().map(Vec::as_slice);

    if delta > 0.0 {
        let mut clipper = Clipper::new();
        clipper.add(moved, Role::Subject);
        return clipper.execute_tree(Operation::Union, FillRule::NonZero);
    }

    if moved.len() == 0 {
        return Ok(Tree::default());
    }

    let mut tree = framed(moved).execute_tree(Operation::Union, FillRule::Negative)?;
    tree.remove_outermost();

    Ok(tree)
}

fn without_short_sides(points: &[Point], shortest: f64) -> Vec<Point> {
    let is_same = |a: Point, b: Point| {
        if shortest > 0.0 { a.distance_squared(b) < shortest * shortest } else { a == b }
    };

    let Some((&first, mut rest)) = points.split_first() else {
        return Vec::new();
    };

    while let Some((&last, before)) = rest.split_last() {
        if !is_same(last, first) {
            break;
        }

        rest = before;
    }

    let mut result = vec![first];

    for &point in rest {
        if !is_same(point, result[result.len() - 1]) {
            result.push(point);
        }
    }

    result
}

/// The direction square to the side from `a` to `b`, on its right.
fn normal(a: Point, b: Point) -> (f64, f64) {
    if a == b {
        return (0.0, 0.0);
    }

    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let inverse = 1.0 / (dx * dx + dy * dy).sqrt();

    (dy * inverse, -(dx * inverse))
}

struct Offsetter {
    delta: f64,
    corner: Corner,
    miter_limit: f64,
    /// One step round a rounded corner.
    sin: f64,
    cos: f64,
    steps_per_radian: f64,
    result: Vec<Point>,
}

impl Offsetter {
    fn new(delta: f64, corner: Corner) -> Self {
        let miter_limit = match corner {
            Corner::Miter(limit) if limit > 2.0 => 2.0 / (limit * limit),
            _ => 0.5,
        };

        let size = delta.abs();
        let tolerance = match corner {
            Corner::Round(tolerance) if tolerance > 0.0 => tolerance.min(size * DEFAULT_ARC_TOLERANCE),
            _ => DEFAULT_ARC_TOLERANCE,
        };
        let steps = (PI / math::acos(1.0 - tolerance / size)).min(size * PI);
        let (sin, cos) = (math::sin(2.0 * PI / steps), math::cos(2.0 * PI / steps));

        Self {
            delta,
            corner,
            miter_limit,
            sin: if delta < 0.0 { -sin } else { sin },
            cos,
            steps_per_radian: steps / (2.0 * PI),
            result: Vec::new(),
        }
    }

    fn run(mut self, contour: &[Point]) -> Vec<Point> {
        if self.delta.abs() < 1e-20 {
            return contour.to_vec();
        }

        let count = contour.len();
        let normals: Vec<_> = (0..count).map(|index| normal(contour[index], contour[(index + 1) % count])).collect();
        let mut before = count - 1;

        for index in 0..count {
            if self.move_corner(contour[index], normals[before], normals[index]) {
                before = index;
            }
        }

        self.result
    }

    fn push(&mut self, from: Point, x: f64, y: f64) {
        self.result.push(Point::new(round(from.x as f64 + x), round(from.y as f64 + y)));
    }

    /// Gives whether the next corner starts from this side; if not, the side was as good as in line.
    fn move_corner(&mut self, point: Point, k: (f64, f64), j: (f64, f64)) -> bool {
        let delta = self.delta;
        let sin = k.0 * j.1 - j.0 * k.1;

        if (sin * delta).abs() < 1.0 && k.0 * j.0 + j.1 * k.1 > 0.0 {
            self.push(point, k.0 * delta, k.1 * delta);
            return false;
        }

        let sin = if (sin * delta).abs() < 1.0 { sin } else { sin.clamp(-1.0, 1.0) };

        if sin * delta < 0.0 {
            self.push(point, k.0 * delta, k.1 * delta);
            self.result.push(point);
            self.push(point, j.0 * delta, j.1 * delta);
            return true;
        }

        match self.corner {
            Corner::Miter(_) => {
                let r = 1.0 + (j.0 * k.0 + j.1 * k.1);

                if r >= self.miter_limit {
                    let q = delta / r;
                    self.push(point, (k.0 + j.0) * q, (k.1 + j.1) * q);
                } else {
                    self.cut_corner(point, sin, k, j);
                }
            }
            Corner::Square => self.cut_corner(point, sin, k, j),
            Corner::Round(_) => self.round_corner(point, sin, k, j),
        }

        true
    }

    fn cut_corner(&mut self, point: Point, sin: f64, k: (f64, f64), j: (f64, f64)) {
        let delta = self.delta;
        let d = math::tan(math::atan2(sin, k.0 * j.0 + k.1 * j.1) / 4.0);

        self.push(point, delta * (k.0 - k.1 * d), delta * (k.1 + k.0 * d));
        self.push(point, delta * (j.0 + j.1 * d), delta * (j.1 - j.0 * d));
    }

    fn round_corner(&mut self, point: Point, sin: f64, k: (f64, f64), j: (f64, f64)) {
        let angle = math::atan2(sin, k.0 * j.0 + k.1 * j.1);
        let steps = round(self.steps_per_radian * angle.abs()).max(1);
        let (mut x, mut y) = k;

        for _ in 0..steps {
            self.push(point, x * self.delta, y * self.delta);
            (x, y) = (x * self.cos - self.sin * y, x * self.sin + y * self.cos);
        }

        self.push(point, j.0 * self.delta, j.1 * self.delta);
    }
}

/// The last digit of a sine differs between systems, so by default all use the same ones.
#[cfg(not(feature = "system-math"))]
mod math {
    pub use libm::{acos, atan2, cos, sin, tan};
}

#[cfg(feature = "system-math")]
mod math {
    pub fn acos(value: f64) -> f64 {
        value.acos()
    }

    pub fn atan2(y: f64, x: f64) -> f64 {
        y.atan2(x)
    }

    pub fn cos(angle: f64) -> f64 {
        angle.cos()
    }

    pub fn sin(angle: f64) -> f64 {
        angle.sin()
    }

    pub fn tan(angle: f64) -> f64 {
        angle.tan()
    }
}
