// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Point.hpp (ClosestPointInRadiusLookup).

//! Finding the nearest path end within a radius, on a grid.

use std::collections::HashMap;

use crabslicer_geometry::Point;

/// One end of an open path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PathEnd {
    pub path: usize,
    pub is_start: bool,
}

pub(crate) struct ClosestEnd {
    radius: i64,
    cell_log2: u32,
    cells: HashMap<(i64, i64), Vec<(PathEnd, Point)>>,
}

impl ClosestEnd {
    pub fn new(radius: i64) -> Self {
        // A cell is at least twice the radius, so the four cells round a point hold everything within reach.
        let cell = (2 * radius + 4) as u64;

        Self { radius, cell_log2: cell.next_power_of_two().ilog2(), cells: HashMap::new() }
    }

    fn cell_of(&self, point: Point) -> (i64, i64) {
        (point.x >> self.cell_log2, point.y >> self.cell_log2)
    }

    pub fn insert(&mut self, end: PathEnd, point: Point) {
        self.cells.entry(self.cell_of(point)).or_default().push((end, point));
    }

    pub fn remove(&mut self, end: PathEnd, point: Point) {
        let cell = self.cell_of(point);

        if let Some(entries) = self.cells.get_mut(&cell)
            && let Some(index) = entries.iter().position(|(other, _)| *other == end)
        {
            entries.remove(index);
        }
    }

    /// The nearest end that `is_free`, and its squared distance.
    pub fn find(&self, point: Point, is_free: impl Fn(PathEnd) -> bool) -> Option<(PathEnd, f64)> {
        let half = 1i64 << (self.cell_log2 - 1);
        let corner = self.cell_of(Point::new(point.x + half, point.y + half));
        let mut nearest: Option<(PathEnd, f64)> = None;

        for y in [corner.1 - 1, corner.1] {
            for x in [corner.0 - 1, corner.0] {
                for &(end, other) in self.cells.get(&(x, y)).into_iter().flatten() {
                    let distance = point.distance_squared(other);

                    if is_free(end) && nearest.is_none_or(|(_, best)| distance < best) {
                        nearest = Some((end, distance));
                    }
                }
            }
        }

        nearest.filter(|&(_, distance)| distance < self.radius as f64 * self.radius as f64)
    }
}
