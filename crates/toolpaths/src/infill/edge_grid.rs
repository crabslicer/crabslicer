// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: EdgeGrid.hpp and EdgeGrid.cpp.

//! Which sides of polygons are near a place.

use std::collections::HashMap;

use crabslicer_geometry::{Bounds, Point, Polygon};

/// A contour's number, and that of the point where the side starts.
pub(super) type Side = (usize, usize);

/// Squares with the sides that run through them.
pub(super) struct EdgeGrid {
    origin: Point,
    size: i64,
    columns: i64,
    rows: i64,
    cells: HashMap<(i64, i64), Vec<Side>>,
}

/// The point on a side closest to another point.
#[derive(Clone, Copy, Debug)]
pub(super) struct Closest {
    pub side: Side,

    /// How far along the side it is, from 0 to 1.
    pub part: f64,
}

impl EdgeGrid {
    /// `bounds` is what is looked at, apart from the polygons themselves. `size` is that of a square.
    pub fn new(polygons: &[Polygon], bounds: Bounds, size: i64) -> Self {
        let around = Bounds::of_polygons(polygons).unwrap_or(bounds);
        let corners = [bounds.min, bounds.max, around.min, around.max];
        let bounds = Bounds::of(corners).unwrap_or(bounds).grown(16);
        let count = |length: i64| (length + size - 1) / size;

        let mut grid = Self {
            origin: bounds.min,
            size,
            columns: count(bounds.max.x - bounds.min.x),
            rows: count(bounds.max.y - bounds.min.y),
            cells: HashMap::new(),
        };

        for (contour, polygon) in polygons.iter().enumerate() {
            let next = polygon.points.iter().cycle().skip(1);

            for (side, (&a, &b)) in polygon.points.iter().zip(next).enumerate() {
                let mut cells = Vec::new();
                grid.visit(a, b, |cell| cells.push(cell));

                for cell in cells {
                    grid.cells.entry(cell).or_default().push((contour, side));
                }
            }
        }

        grid
    }

    /// Calls `visit` with the row and column of each square that a line runs through, from its start on.
    pub fn visit(&self, a: Point, b: Point, mut visit: impl FnMut((i64, i64))) {
        let size = self.size;
        let a = Point::new(a.x - self.origin.x, a.y - self.origin.y);
        let b = Point::new(b.x - self.origin.x, b.y - self.origin.y);
        let (mut x, mut y) = (a.x / size, a.y / size);
        let end = (b.x / size, b.y / size);

        visit((y, x));

        let (is_right, is_up) = (a.x < b.x, a.y < b.y);
        let (dx, dy) = ((b.x - a.x).abs(), (b.y - a.y).abs());
        let (step_x, step_y) = (if is_right { 1 } else { -1 }, if is_up { 1 } else { -1 });
        // How far it is to the next column and to the next row, each times the other length.
        let mut to_column = if is_right { (x + 1) * size - a.x } else { a.x - x * size } * dy;
        let mut to_row = if is_up { (y + 1) * size - a.y } else { a.y - y * size } * dx;

        while (x, y) != end {
            // Through a corner it goes to both at once, unless it runs down to the right or up to the left.
            if to_column == to_row && is_right == is_up {
                if dx > 0 {
                    to_column = dy * size;
                    x += step_x;
                }

                if dy > 0 {
                    to_row = dx * size;
                    y += step_y;
                }
            } else if to_column < to_row || (to_column == to_row && is_right) {
                to_row -= to_column;
                to_column = dy * size;
                x += step_x;
            } else {
                to_column -= to_row;
                to_row = dx * size;
                y += step_y;
            }

            if x < 0 || y < 0 || x >= self.columns || y >= self.rows {
                return;
            }

            visit((y, x));
        }
    }

    pub fn sides(&self, cell: (i64, i64)) -> &[Side] {
        self.cells.get(&cell).map_or(&[], |sides| sides)
    }

    /// The closest point on any side that is nearer than `radius`.
    pub fn closest(&self, polygons: &[Polygon], point: Point, radius: i64) -> Option<Closest> {
        let range = |place: i64, count: i64| {
            (place - radius).max(0) / self.size..=((place + radius) / self.size).min(count - 1)
        };

        let columns = range(point.x - self.origin.x, self.columns);
        let mut least = radius as f64;
        let mut closest = None;

        for row in range(point.y - self.origin.y, self.rows) {
            for column in columns.clone() {
                for &(contour, side) in self.sides((row, column)) {
                    if let Some((distance, part)) = distance_to(&polygons[contour].points, side, point, least) {
                        least = distance;
                        closest = Some(Closest { side: (contour, side), part });
                    }
                }
            }
        }

        closest
    }
}

/// The distance to a side when it is less than `least`, and where on it that is.
fn distance_to(points: &[Point], side: usize, point: Point, least: f64) -> Option<(f64, f64)> {
    let (a, b) = (points[side], points[(side + 1) % points.len()]);
    let (along, to) = (minus(b, a), minus(point, a));
    let (part, length) = (dot(along, to), dot(along, along));

    if part < 0 {
        let distance = (dot(to, to) as f64).sqrt();
        let before = points[(side + points.len() - 1) % points.len()];

        // Only when the corner is closest to the side before it too.
        return (distance < least && dot(minus(a, before), to) > 0).then_some((distance, 0.0));
    }

    if part > length {
        return None;
    }

    let across = dot(along, Point::new(-to.y, to.x));
    let distance = (across as f64 / (length as f64).sqrt()).abs();

    (distance < least).then_some((distance, part as f64 / length as f64))
}

fn minus(a: Point, b: Point) -> Point {
    Point::new(a.x - b.x, a.y - b.y)
}

/// In 128 bits, for a side may be so long that its square needs them.
fn dot(a: Point, b: Point) -> i128 {
    let product = |a: i64, b: i64| i128::from(a) * i128::from(b);

    product(a.x, b.x) + product(a.y, b.y)
}
