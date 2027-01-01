// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Point.hpp, Line.hpp, Line.cpp and Geometry.cpp (is_point_inside_polygon_corner).

//! Sums with points, rounded as OrcaSlicer rounds them.

use crabslicer_geometry::Point;

pub fn plus(a: Point, b: Point) -> Point {
    Point::new(a.x.wrapping_add(b.x), a.y.wrapping_add(b.y))
}

pub fn minus(a: Point, b: Point) -> Point {
    Point::new(a.x.wrapping_sub(b.x), a.y.wrapping_sub(b.y))
}

pub fn dot(a: Point, b: Point) -> i64 {
    a.x.wrapping_mul(b.x).wrapping_add(a.y.wrapping_mul(b.y))
}

pub fn cross(a: Point, b: Point) -> i64 {
    a.x.wrapping_mul(b.y).wrapping_sub(a.y.wrapping_mul(b.x))
}

/// Without the fraction, and nothing for a division by nothing.
pub fn divided(number: i64, by: i64) -> i64 {
    if by == 0 { 0 } else { number.wrapping_div(by) }
}

/// `vector` times `number`, divided by `by`.
pub fn part_of(vector: Point, number: i64, by: i64) -> Point {
    Point::new(divided(vector.x.wrapping_mul(number), by), divided(vector.y.wrapping_mul(number), by))
}

pub fn length(vector: Point) -> i64 {
    (dot(vector, vector) as f64).sqrt() as i64
}

pub fn distance(a: Point, b: Point) -> i64 {
    length(minus(b, a))
}

/// Whether a vector is no longer than `most`.
pub fn is_within(vector: Point, most: i64) -> bool {
    vector.x.abs() <= most && vector.y.abs() <= most && dot(vector, vector) <= most * most
}

/// Turned a quarter to the left.
pub fn turned_left(vector: Point) -> Point {
    Point::new(-vector.y, vector.x)
}

pub fn rotated(point: Point, cosine: f64, sine: f64) -> Point {
    let (x, y) = (point.x as f64, point.y as f64);
    Point::new((cosine * x - sine * y).round() as i64, (cosine * y + sine * x).round() as i64)
}

pub fn to_f64(point: Point) -> [f64; 2] {
    [point.x as f64, point.y as f64]
}

/// Of length one, or zero.
pub fn normalized([x, y]: [f64; 2]) -> [f64; 2] {
    let squared = x * x + y * y;

    if squared > 0.0 { [x / squared.sqrt(), y / squared.sqrt()] } else { [x, y] }
}

/// The place closest to `point` on the line through `a` and `b`, which goes on past both, and the squared distance.
pub fn closest_on_endless(point: Point, a: Point, b: Point) -> (Point, f64) {
    let ([dx, dy], [px, py]) = (to_f64(minus(b, a)), to_f64(minus(point, a)));
    let squared = dx * dx + dy * dy;

    if squared == 0.0 {
        return (a, px * px + py * py);
    }

    let t = (px * dx + py * dy) / squared;
    let [x, y] = [t * dx - px, t * dy - py];
    let closest = Point::new((a.x as f64 + t * dx) as i64, (a.y as f64 + t * dy) as i64);

    (closest, x * x + y * y)
}

/// The place closest to `point` between `a` and `b`.
pub fn closest_between(point: Point, a: Point, b: Point) -> Point {
    let ([dx, dy], [px, py]) = (to_f64(minus(b, a)), to_f64(minus(point, a)));
    let squared = dx * dx + dy * dy;
    let t = (px * dx + py * dy) / squared;

    if squared == 0.0 || t <= 0.0 {
        a
    } else if t >= 1.0 {
        b
    } else {
        Point::new((a.x as f64 + t * dx) as i64, (a.y as f64 + t * dy) as i64)
    }
}

/// Where the lines through `a` and `b` and through `c` and `d` cross, however far away.
pub fn crossing(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    const LEAST: f64 = 1e-4;

    let cross = |[ax, ay]: [f64; 2], [bx, by]: [f64; 2]| ax * by - ay * bx;
    let (first, second, between) = (to_f64(minus(b, a)), to_f64(minus(d, c)), to_f64(minus(c, a)));
    let denominator = cross(first, second);

    if denominator.abs() < LEAST {
        return None;
    }

    let t = cross(between, second) / denominator;
    let (x, y) = (a.x as f64 + t * first[0], a.y as f64 + t * first[1]);
    let is_near = |value: f64| value.abs() <= i64::MAX as f64;

    (is_near(x) && is_near(y)).then(|| Point::new(x as i64, y as i64))
}

/// Whether `point` is on the inner side of the corner from `a` by `b` to `c` of an outline.
pub fn is_inside_corner(a: Point, b: Point, c: Point, point: Point) -> bool {
    let from_corner = |point: Point| normalized(to_f64(minus(point, b)));
    let dot = |[ax, ay]: [f64; 2], [bx, by]: [f64; 2]| ax * bx + ay * by;
    let (to_a, to_c, to_point) = (from_corner(a), from_corner(c), from_corner(point));
    let left = [-to_point[1], to_point[0]];
    let (a_left, c_left) = (dot(to_a, left), dot(to_c, left));

    if (a_left > 0.0) != (c_left > 0.0) {
        return a_left > 0.0;
    }

    let (a_along, c_along) = (dot(to_a, to_point), dot(to_c, to_point));

    if a_left > 0.0 { c_along < a_along } else { c_along >= a_along }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_is_inside_a_corner_or_not() {
        let (a, b, c) = (Point::new(0, 10), Point::new(0, 0), Point::new(10, 0));
        let (near, far) = (Point::new(5, 5), Point::new(-5, -5));

        // Counterclockwise, the inner side is on the left.
        assert!(is_inside_corner(a, b, c, near));
        assert!(!is_inside_corner(a, b, c, far));
        assert!(!is_inside_corner(c, b, a, near));
        assert!(is_inside_corner(c, b, a, far));
    }

    #[test]
    fn lines_cross_past_their_ends() {
        let point = Point::new;

        assert_eq!(crossing(point(0, 0), point(1, 0), point(50, -3), point(50, -2)), Some(point(50, 0)));
        assert_eq!(crossing(point(0, 0), point(1, 0), point(0, 5), point(9, 5)), None);
    }

    #[test]
    fn the_closest_place_between_two_points_is_not_past_them() {
        let (a, b) = (Point::new(0, 0), Point::new(100, 0));

        assert_eq!(closest_between(Point::new(130, 40), a, b), b);
        assert_eq!(closest_between(Point::new(-3, 40), a, b), a);
        assert_eq!(closest_between(Point::new(30, 40), a, b), Point::new(30, 0));
        assert_eq!(closest_on_endless(Point::new(130, 40), a, b), (Point::new(130, 0), 1600.0));
    }
}
