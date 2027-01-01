// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: libslic3r.h, Point.hpp, MultiPoint.hpp, Polygon.cpp,
// ExPolygon.cpp and Line.hpp.

//! Integer points and polygons.
//!
//! Coordinates are whole numbers of a small unit. How small is a [`Scale`], passed to whatever needs it. OrcaSlicer
//! keeps it in a global that changes with the printer's bed; here two jobs with different scales can run side by side.

pub mod math;
mod tree;

pub use tree::{Coordinate, PointTree, partition};

/// The length in millimetres of one coordinate unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale(f64);

impl Scale {
    /// A nanometre: what OrcaSlicer uses for all but very large printers.
    pub const STANDARD: Scale = Scale(0.000001);

    /// Ten nanometres, for beds larger than about two metres.
    pub const LARGE_PRINTER: Scale = Scale(0.00001);

    pub fn mm_per_unit(self) -> f64 {
        self.0
    }

    /// Millimetres to units, unrounded.
    pub fn scaled(self, mm: f64) -> f64 {
        mm / self.0
    }
}

impl Default for Scale {
    fn default() -> Self {
        Self::STANDARD
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Point {
    pub x: i64,
    pub y: i64,
}

impl Point {
    pub fn new(x: i64, y: i64) -> Self {
        Self { x, y }
    }

    pub fn distance_squared(self, other: Point) -> f64 {
        let dx = (self.x - other.x) as f64;
        let dy = (self.y - other.y) as f64;

        dx * dx + dy * dy
    }
}

/// An upright rectangle. Its sides belong to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Bounds {
    /// Around `points`, or `None` when there are none.
    pub fn of(points: impl IntoIterator<Item = Point>) -> Option<Self> {
        let mut points = points.into_iter();
        let first = points.next()?;

        Some(points.fold(Self { min: first, max: first }, |Self { min, max }, point| Self {
            min: Point::new(min.x.min(point.x), min.y.min(point.y)),
            max: Point::new(max.x.max(point.x), max.y.max(point.y)),
        }))
    }

    /// Around `polygons`, or `None` when they have no points.
    pub fn of_polygons<'a>(polygons: impl IntoIterator<Item = &'a Polygon>) -> Option<Self> {
        Self::of(polygons.into_iter().flat_map(|polygon| polygon.points.iter().copied()))
    }

    /// With every side `by` further out.
    pub fn grown(self, by: i64) -> Self {
        Self { min: Point::new(self.min.x - by, self.min.y - by), max: Point::new(self.max.x + by, self.max.y + by) }
    }

    /// Around both.
    pub fn merged(self, other: Self) -> Self {
        Self {
            min: Point::new(self.min.x.min(other.min.x), self.min.y.min(other.min.y)),
            max: Point::new(self.max.x.max(other.max.x), self.max.y.max(other.max.y)),
        }
    }

    /// Whether all of `other` lies in it. It may touch the sides.
    pub fn contains(self, other: Self) -> bool {
        self.min.x <= other.min.x && self.min.y <= other.min.y && self.max.x >= other.max.x && self.max.y >= other.max.y
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.max.x >= other.min.x && self.min.x <= other.max.x && self.max.y >= other.min.y && self.min.y <= other.max.y
    }
}

/// The length of an open path through `points`.
pub fn path_length(points: &[Point]) -> f64 {
    points.windows(2).map(|pair| pair[1].distance_squared(pair[0]).sqrt()).sum()
}

/// The signed area of a closed contour: positive when it runs counter-clockwise.
pub fn signed_area(points: &[Point]) -> f64 {
    if points.len() < 3 {
        return 0.0;
    }

    let mut previous = points[points.len() - 1];
    let mut doubled = 0.0;

    for &point in points {
        doubled += previous.x as f64 * point.y as f64 - previous.y as f64 * point.x as f64;
        previous = point;
    }

    0.5 * doubled
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Inside,
    OnSide,
    Outside,
}

/// A closed contour. The last point joins the first and is not repeated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Polygon {
    pub points: Vec<Point>,
}

impl Polygon {
    pub fn new(points: Vec<Point>) -> Self {
        Self { points }
    }

    pub fn area(&self) -> f64 {
        signed_area(&self.points)
    }

    /// Whether the contour runs counter-clockwise. Summed as Clipper does, so that near-zero areas fall the same way.
    pub fn is_counter_clockwise(&self) -> bool {
        if self.points.len() < 3 {
            return true;
        }

        let mut previous = self.points[self.points.len() - 1];
        let mut doubled = 0.0;

        for &point in &self.points {
            doubled += (previous.x as f64 + point.x as f64) * (previous.y as f64 - point.y as f64);
            previous = point;
        }

        -doubled * 0.5 >= 0.0
    }

    pub fn make_counter_clockwise(&mut self) {
        if !self.is_counter_clockwise() {
            self.points.reverse();
        }
    }

    /// Whether `point` lies inside, whichever way the contour runs. One on a side does.
    pub fn contains(&self, point: Point) -> bool {
        self.place_of(point) != Place::Outside
    }

    /// As [`Self::contains`], but not for one on a side.
    pub fn surrounds(&self, point: Point) -> bool {
        self.place_of(point) == Place::Inside
    }

    fn place_of(&self, point: Point) -> Place {
        if self.points.len() < 3 {
            return Place::Outside;
        }

        let mut is_inside = false;
        let mut from = self.points[0];

        for index in 1..=self.points.len() {
            let to = self.points[index % self.points.len()];

            if to.y == point.y && (to.x == point.x || (from.y == point.y && (to.x > point.x) == (from.x < point.x))) {
                return Place::OnSide;
            }

            if (from.y < point.y) != (to.y < point.y) {
                if from.x >= point.x && to.x > point.x {
                    is_inside = !is_inside;
                } else if from.x >= point.x || to.x > point.x {
                    let side = i128::from(from.x - point.x) * i128::from(to.y - point.y)
                        - i128::from(to.x - point.x) * i128::from(from.y - point.y);

                    if side == 0 {
                        return Place::OnSide;
                    }

                    if (side > 0) == (to.y > from.y) {
                        is_inside = !is_inside;
                    }
                }
            }

            from = to;
        }

        if is_inside { Place::Inside } else { Place::Outside }
    }

    /// Without the points that lie within `tolerance` of the contour without them. The first point stays.
    pub fn simplified(&self, tolerance: f64) -> Polygon {
        let mut closed = self.points.clone();
        closed.extend(self.points.first());

        let mut points = simplify_path(&closed, tolerance);
        points.pop();

        Polygon::new(points)
    }
}

/// Whether `point` lies in the area that `polygons` make up: in an odd number of them, or on a side of one.
pub fn is_within(polygons: &[Polygon], point: Point) -> bool {
    let mut is_inside = false;

    for polygon in polygons {
        match polygon.place_of(point) {
            Place::OnSide => return true,
            Place::Inside => is_inside = !is_inside,
            Place::Outside => {}
        }
    }

    is_inside
}

/// A solid area with holes. The outline runs counter-clockwise and the holes clockwise. OrcaSlicer's `ExPolygon`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    pub outline: Polygon,
    pub holes: Vec<Polygon>,
}

impl Region {
    pub fn new(outline: Polygon, holes: Vec<Polygon>) -> Self {
        Self { outline, holes }
    }

    /// The outline, then the holes.
    pub fn polygons(&self) -> impl Iterator<Item = &Polygon> {
        std::iter::once(&self.outline).chain(&self.holes)
    }

    /// Whether `point` lies in the solid part. One on a side does.
    pub fn contains(&self, point: Point) -> bool {
        self.outline.contains(point) && self.holes.iter().all(|hole| hole.place_of(point) != Place::Inside)
    }

    /// The area without the holes.
    pub fn area(&self) -> f64 {
        self.polygons().map(Polygon::area).sum()
    }
}

/// The square of the distance from `point` to the segment from `a` to `b`.
fn distance_to_segment_squared(point: Point, a: Point, b: Point) -> f64 {
    let (vx, vy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let (px, py) = ((point.x - a.x) as f64, (point.y - a.y) as f64);
    let length_squared = vx * vx + vy * vy;

    if length_squared == 0.0 {
        return px * px + py * py;
    }

    let along = (px * vx + py * vy) / length_squared;

    if along <= 0.0 {
        px * px + py * py
    } else if along >= 1.0 {
        point.distance_squared(b)
    } else {
        let (dx, dy) = (along * vx - px, along * vy - py);

        dx * dx + dy * dy
    }
}

/// Leaves out points that lie within `tolerance` of the path without them (Douglas-Peucker). The ends stay.
pub fn simplify_path(points: &[Point], tolerance: f64) -> Vec<Point> {
    let Some(&first) = points.first() else {
        return Vec::new();
    };

    let tolerance_squared = tolerance * tolerance;
    let mut result = vec![first];
    let mut anchor = 0;
    let mut pending = if points.len() > 1 { vec![points.len() - 1] } else { Vec::new() };

    while let Some(&end) = pending.last() {
        let mut furthest = (0.0, anchor);

        for index in anchor + 1..end {
            let distance = distance_to_segment_squared(points[index], points[anchor], points[end]);

            if distance > furthest.0 {
                furthest = (distance, index);
            }
        }

        if furthest.0 <= tolerance_squared {
            result.push(points[end]);
            anchor = end;
            pending.pop();
        } else {
            pending.push(furthest.1);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Polygon {
        Polygon::new(vec![Point::new(0, 0), Point::new(10, 0), Point::new(10, 10), Point::new(0, 10)])
    }

    #[test]
    fn area_is_signed_by_direction() {
        let mut polygon = square();

        assert_eq!(polygon.area(), 100.0);
        assert!(polygon.is_counter_clockwise());

        polygon.points.reverse();

        assert_eq!(polygon.area(), -100.0);
        assert!(!polygon.is_counter_clockwise());

        polygon.make_counter_clockwise();

        assert_eq!(polygon.area(), 100.0);
    }

    #[test]
    fn contains_points_inside_and_on_the_sides() {
        let mut polygon = square();

        for _ in 0..2 {
            for (x, y, is_inside) in
                [(5, 5, true), (0, 5, true), (10, 10, true), (3, 0, true), (11, 5, false), (-1, 10, false)]
            {
                assert_eq!(polygon.contains(Point::new(x, y)), is_inside, "{x},{y}");
            }

            polygon.points.reverse();
        }

        assert!(!Polygon::default().contains(Point::new(0, 0)));
    }

    #[test]
    fn bounds_go_around_everything() {
        let bounds = Bounds::of([Point::new(3, -2), Point::new(-1, 5), Point::new(0, 0)]).unwrap();

        assert_eq!((bounds.min, bounds.max), (Point::new(-1, -2), Point::new(3, 5)));
        assert_eq!(Bounds::of([]), None);
        assert_eq!(Bounds::of_polygons([&Polygon::default(), &square()]), Bounds::of_polygons([&square()]));

        let beside = Bounds { min: Point::new(4, 0), max: Point::new(9, 9) };

        assert!(!bounds.overlaps(beside));
        assert!(bounds.grown(1).overlaps(beside));
    }

    #[test]
    fn path_length_does_not_close_the_path() {
        assert_eq!(path_length(&square().points), 30.0);
        assert_eq!(path_length(&[]), 0.0);
    }

    #[test]
    fn a_region_is_its_outline_less_its_holes() {
        let hole = Polygon::new(vec![Point::new(2, 2), Point::new(2, 4), Point::new(4, 4), Point::new(4, 2)]);

        assert_eq!(Region::new(square(), vec![hole]).area(), 96.0);
    }

    #[test]
    fn simplifying_keeps_what_stands_out() {
        let path = [(0, 0), (5, 1), (10, 0), (10, 10)].map(|(x, y)| Point::new(x, y));

        assert_eq!(simplify_path(&path, 1.0), [path[0], path[2], path[3]]);
        assert_eq!(simplify_path(&path, 0.5), path);
        assert_eq!(simplify_path(&path[..1], 1.0), &path[..1]);
        assert_eq!(simplify_path(&[], 1.0), []);
    }
}
