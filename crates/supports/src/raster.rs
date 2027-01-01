// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportMaterial.cpp (rasterize_polygons), and agg_rasterizer_cells_aa.h and
// agg_rasterizer_scanline_aa.h in deps_src/agg, which have this notice:
//
// Anti-Grain Geometry - Version 2.4
// Copyright (C) 2002-2005 Maxim Shemanarev (http://www.antigrain.com)
//
// Permission to copy, use, modify, sell and distribute this software
// is granted provided this copyright notice appears in all copies.
// This software is provided "as is" without express or implied
// warranty, and with no claim as to its suitability for any purpose.

//! Which cells of a grid polygons cover.

use crabslicer_geometry::{Point, Polygon};

const SHIFT: u32 = 8;

/// A cell has this many steps to a side.
const STEPS: i64 = 1 << SHIFT;
const MASK: i64 = STEPS - 1;

/// Square cells in rows, the first with its least corner at `origin`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cells {
    pub columns: usize,
    pub rows: usize,
    pub size: f64,
    pub origin: Point,
}

impl Cells {
    /// For each cell, row by row, whether any of it is covered. Of holes, which run the other way round, a cell needs to
    /// have a little left: at most about 1/256 of it counts as nothing.
    pub fn covered_by(self, polygons: &[Polygon]) -> Vec<bool> {
        let mut edges = Edges {
            columns: self.columns as i64,
            rows: self.rows as i64,
            cells: vec![Cell::default(); self.columns * self.rows],
            before: vec![0; self.rows],
        };

        let place = |value: i64, origin: i64| {
            let steps = (value - origin) as f64 / self.size * STEPS as f64;

            (if steps < 0.0 { steps - 0.5 } else { steps + 0.5 }) as i64
        };

        for polygon in polygons {
            let corner = |index: usize| {
                let point = polygon.points[index % polygon.points.len()];

                (place(point.x, self.origin.x), place(point.y, self.origin.y))
            };

            for index in 0..polygon.points.len() {
                edges.add(corner(index), corner(index + 1));
            }
        }

        edges.covered()
    }
}

#[derive(Clone, Copy, Default)]
struct Cell {
    /// How far the sides in this cell go up, less how far down.
    height: i64,

    /// Twice the area between those sides and the left of the cell.
    area: i64,
}

struct Edges {
    columns: i64,
    rows: i64,
    cells: Vec<Cell>,

    /// The heights of all sides to the left of the grid, by row.
    before: Vec<i64>,
}

impl Edges {
    fn cover(&mut self, column: i64, row: i64, height: i64, doubled_width: i64) {
        if row < 0 || row >= self.rows || column >= self.columns {
            return;
        }

        if column < 0 {
            self.before[row as usize] += height;
        } else {
            let cell = &mut self.cells[(row * self.columns + column) as usize];
            cell.height += height;
            cell.area += doubled_width * height;
        }
    }

    /// A side from one point to another, in steps.
    fn add(&mut self, (x1, y1): (i64, i64), (x2, y2): (i64, i64)) {
        let (mut row, last_row) = (y1 >> SHIFT, y2 >> SHIFT);
        let (from, to) = (y1 & MASK, y2 & MASK);

        if row == last_row {
            self.add_in_row(row, (x1, from), (x2, to));
            return;
        }

        let (width, height) = (x2 - x1, (y2 - y1).abs());
        let is_up = y2 > y1;
        let (edge, step) = if is_up { (STEPS, 1) } else { (0, -1) };
        let to_edge = if is_up { STEPS - from } else { from };

        // What is left over of each division goes along to the next row.
        let (mut moved, mut left_over) = divide(to_edge * width, height);
        let mut x = x1 + moved;
        self.add_in_row(row, (x1, from), (x, edge));
        row += step;

        let (per_row, rest) = divide(STEPS * width, height);
        left_over -= height;

        while row != last_row {
            moved = per_row;
            left_over += rest;

            if left_over >= 0 {
                left_over -= height;
                moved += 1;
            }

            self.add_in_row(row, (x, STEPS - edge), (x + moved, edge));
            x += moved;
            row += step;
        }

        self.add_in_row(row, (x, STEPS - edge), (x2, to));
    }

    /// The part of a side that is in one row of cells, where `y` counts from the start of the row.
    fn add_in_row(&mut self, row: i64, (x1, mut y1): (i64, i64), (x2, y2): (i64, i64)) {
        let (mut column, last_column) = (x1 >> SHIFT, x2 >> SHIFT);
        let (from, to) = (x1 & MASK, x2 & MASK);

        if y1 == y2 {
            return;
        }

        if column == last_column {
            self.cover(column, row, y2 - y1, from + to);
            return;
        }

        let width = (x2 - x1).abs();
        let is_right = x2 > x1;
        let (edge, step) = if is_right { (STEPS, 1) } else { (0, -1) };
        let to_edge = if is_right { STEPS - from } else { from };

        let (mut moved, mut left_over) = divide(to_edge * (y2 - y1), width);
        self.cover(column, row, moved, from + edge);
        column += step;
        y1 += moved;

        if column != last_column {
            let (per_column, rest) = divide(STEPS * (y2 - y1 + moved), width);
            left_over -= width;

            while column != last_column {
                moved = per_column;
                left_over += rest;

                if left_over >= 0 {
                    left_over -= width;
                    moved += 1;
                }

                self.cover(column, row, moved, STEPS);
                y1 += moved;
                column += step;
            }
        }

        self.cover(column, row, y2 - y1, to + STEPS - edge);
    }

    fn covered(self) -> Vec<bool> {
        let mut covered = Vec::with_capacity(self.cells.len());

        for (row, before) in self.cells.chunks(self.columns.max(1) as usize).zip(self.before) {
            let mut height = before;

            covered.extend(row.iter().map(|cell| {
                height += cell.height;

                // In parts of 256, and below zero inside an outline. It rounds down, so that the least area counts.
                ((height << (SHIFT + 1)) - cell.area) >> (SHIFT + 1) != 0
            }));
        }

        covered
    }
}

/// Rounded down, and what is left over.
fn divide(value: i64, by: i64) -> (i64, i64) {
    (value.div_euclid(by), value.rem_euclid(by))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(x1: i64, y1: i64, x2: i64, y2: i64) -> Polygon {
        Polygon::new([(x1, y1), (x2, y1), (x2, y2), (x1, y2)].map(|(x, y)| Point::new(x, y)).to_vec())
    }

    fn drawn(polygons: &[Polygon]) -> Vec<String> {
        let cells = Cells { columns: 5, rows: 4, size: 100.0, origin: Point::new(-100, 0) };
        let covered = cells.covered_by(polygons);

        covered.chunks(5).map(|row| row.iter().map(|&is| if is { '#' } else { '.' }).collect()).collect()
    }

    #[test]
    fn cells_that_are_partly_covered_count() {
        assert_eq!(drawn(&[rectangle(10, 110, 120, 210)]), [".....", ".##..", ".##..", "....."]);
        assert_eq!(drawn(&[rectangle(99, 100, 101, 101)]), [".....", ".##..", ".....", "....."]);
    }

    #[test]
    fn what_is_outside_is_left_out() {
        assert_eq!(drawn(&[rectangle(-1000, 100, 50, 200)]), [".....", "##...", ".....", "....."]);
        assert_eq!(drawn(&[rectangle(-1000, -1000, 1000, 1000)]), ["#####"; 4]);
        assert_eq!(drawn(&[rectangle(1000, 0, 2000, 200), rectangle(0, 900, 100, 1000)]), ["....."; 4]);
    }

    #[test]
    fn holes_are_not_covered() {
        let mut hole = rectangle(0, 100, 200, 300);
        hole.points.reverse();

        assert_eq!(drawn(&[rectangle(-100, 0, 400, 400), hole]), ["#####", "#..##", "#..##", "#####"]);
    }

    #[test]
    fn slanted_sides_go_through_every_cell() {
        let triangle = Polygon::new([(-100, 0), (400, 0), (400, 400)].map(|(x, y)| Point::new(x, y)).to_vec());

        assert_eq!(drawn(std::slice::from_ref(&triangle)), ["#####", ".####", "..###", "...##"]);

        // Either way round.
        let mut reversed = triangle;
        reversed.points.reverse();

        assert_eq!(drawn(&[reversed]), ["#####", ".####", "..###", "...##"]);
    }
}
