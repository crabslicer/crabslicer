// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: libslic3r.h, Point.hpp, MultiPoint.hpp, Polygon.cpp, and clipper.cpp's Orientation().

//! Integer points and polygons.
//!
//! Coordinates are whole numbers of a small unit. How small is a [`Scale`], passed to whatever needs it. OrcaSlicer
//! keeps it in a global that changes with the printer's bed; here two jobs with different scales can run side by side.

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
    fn path_length_does_not_close_the_path() {
        assert_eq!(path_length(&square().points), 30.0);
        assert_eq!(path_length(&[]), 0.0);
    }
}
