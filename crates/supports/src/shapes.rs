// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportMaterial.cpp (contours_simplified, SupportGridPattern).

//! Stretches what needs support into shapes that are easy to print, and that stay the same from layer to layer.

use std::collections::HashMap;

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip_to_regions, offset_polygons_twice, offset_to_regions, unite,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale, math};

use crate::raster::Cells;
use crate::smooth::smooth_outward;

/// Gaps in snug supports up to twice this wide are closed, in millimetres.
const CLOSING: f64 = 2.0;

/// The most cells to a side between two lines of the grid.
const MOST_CELLS: i32 = 8;

/// More cells than this, and the settings cannot be right.
const TOO_MANY: f64 = 1e9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeStyle {
    /// Squares between the lines that the support is printed with.
    Grid,

    /// Close around what needs support.
    Snug,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeParams {
    pub style: ShapeStyle,

    /// From the middle of one line to that of the next, in millimetres.
    pub spacing: f64,

    /// Which way the lines go, in radians.
    pub angle: f64,

    /// How far apart lines that touch are, in millimetres.
    pub line_width: f64,
}

/// What needs support on a layer, ready to be stretched.
pub struct SupportShapes<'a> {
    support: &'a [Polygon],
    params: ShapeParams,
    scale: Scale,
    grid: Option<Grid>,
}

struct Grid {
    cells: Cells,
    filled: Vec<bool>,

    /// Turned, so that the lines go along the y axis.
    support: Vec<Polygon>,
    left_out: Vec<Polygon>,
}

impl<'a> SupportShapes<'a> {
    /// `left_out` is where the grid may not go. Snug shapes don't look at it.
    pub fn new(
        support: &'a [Polygon],
        left_out: &[Polygon],
        params: ShapeParams,
        scale: Scale,
    ) -> Result<Self, ClipError> {
        let grid = match params.style {
            ShapeStyle::Grid => Grid::new(support, left_out, params, scale)?,
            ShapeStyle::Snug => None,
        };

        Ok(Self { support, params, scale, grid })
    }

    /// The shapes, where the sides of a grid are moved outwards by `growth` units, which is less than half a cell.
    ///
    /// With `fills_holes`, cells between two that are filled count as filled too.
    pub fn stretched(&self, growth: i64, fills_holes: bool) -> Result<Vec<Polygon>, ClipError> {
        match (self.params.style, &self.grid) {
            (ShapeStyle::Snug, _) => {
                let closing = self.scale.scaled(CLOSING) as f32;
                let closed = offset_polygons_twice(self.support, closing, -closing, Corner::Square)?;
                let smoothing = self.scale.scaled(self.params.line_width) as f32;

                Ok(smooth_outward(closed, smoothing as i64, self.scale))
            }
            (ShapeStyle::Grid, None) => Ok(Vec::new()),
            (ShapeStyle::Grid, Some(grid)) => {
                let shapes = grid.stretched(growth, fills_holes)?;

                Ok(if self.params.angle == 0.0 { shapes } else { turned(&shapes, self.params.angle) })
            }
        }
    }
}

impl Grid {
    /// `None` if nothing needs support.
    fn new(
        support: &[Polygon],
        left_out: &[Polygon],
        params: ShapeParams,
        scale: Scale,
    ) -> Result<Option<Self>, ClipError> {
        let straight = |polygons: &[Polygon]| match params.angle {
            0.0 => polygons.to_vec(),
            angle => turned(polygons, -angle),
        };

        let (support, left_out) = (straight(support), straight(left_out));
        let spacing = scale.scaled(params.spacing) as i64;
        let line = scale.scaled(params.line_width) as i32;

        let Some(bounds) = Bounds::of_polygons(&support) else {
            return Ok(None);
        };

        if spacing < 1 || line < 0 {
            return Err(ClipError::OutOfRange);
        }

        let bounds = bounds.grown(20);
        let on_line = |value: i64| value.div_euclid(spacing) * spacing;

        // Several cells between two lines, so that the support does not leak through thin walls.
        let per_line = (scale.scaled(params.spacing) / f64::from(line + 100)) as i32;
        let per_line = per_line.clamp(1, MOST_CELLS);
        let size = f64::from(line + 21).max(spacing as f64 / f64::from(per_line));

        // With an empty cell on every side.
        let border = size.round() as i64;
        let origin = Point::new(on_line(bounds.min.x) - border, on_line(bounds.min.y) - border);
        let count = |from: i64, to: i64| ((to + border - from) as f64 / size).ceil();
        let (columns, rows) = (count(origin.x, bounds.max.x), count(origin.y, bounds.max.y));

        if columns * rows > TOO_MANY {
            return Err(ClipError::OutOfRange);
        }

        let per_line = per_line as usize;
        let blocks = [columns, rows].map(|cells| (cells as usize + per_line - 3) / per_line);
        let cells = Cells { columns: blocks[0] * per_line + 2, rows: blocks[1] * per_line + 2, size, origin };

        let mut filled = cells.covered_by(&support);
        let closed = all_around(&cells.covered_by(&left_out), cells);
        fill_blocks(&mut filled, &closed, cells, blocks, per_line);

        Ok(Some(Self { cells, filled, support, left_out }))
    }

    /// Without the pieces that lie where no support was needed.
    fn stretched(&self, growth: i64, fills_holes: bool) -> Result<Vec<Polygon>, ClipError> {
        let outlines = outlines(&self.filled, self.cells, growth, fills_holes);
        let pieces = clip_to_regions(Operation::Difference, &outlines, &self.left_out, FillRule::NonZero)?;

        let needed = if growth > 0 {
            unite(&self.support, FillRule::NonZero)?
        } else {
            let pieces = pieces.iter().flat_map(Region::polygons);

            clip_to_regions(Operation::Intersection, &self.support, pieces, FillRule::NonZero)?
        };

        let samples = samples(&needed)?;
        let is_needed = |piece: &Region| samples.iter().any(|&sample| is_inside(piece, sample));

        Ok(pieces
            .into_iter()
            .filter(is_needed)
            .flat_map(|piece| std::iter::once(piece.outline).chain(piece.holes))
            .collect())
    }
}

fn turned(polygons: &[Polygon], angle: f64) -> Vec<Polygon> {
    let (sine, cosine) = (math::sin(angle), math::cos(angle));

    let turn = |point: &Point| {
        let (x, y) = (point.x as f64, point.y as f64);

        Point::new((cosine * x - sine * y).round() as i64, (cosine * y + sine * x).round() as i64)
    };

    polygons.iter().map(|polygon| Polygon::new(polygon.points.iter().map(turn).collect())).collect()
}

/// The cells that are filled together with all eight beside them.
fn all_around(filled: &[bool], cells: Cells) -> Vec<bool> {
    let mut result = vec![false; filled.len()];

    for row in 1..cells.rows - 1 {
        for column in 1..cells.columns - 1 {
            result[row * cells.columns + column] = (row - 1..=row + 1).all(|row| {
                let start = row * cells.columns + column;

                filled[start - 1..=start + 1].iter().all(|&is_filled| is_filled)
            });
        }
    }

    result
}

/// Fills each block between the lines from the cells in it that are filled, but not past those that are `closed`.
fn fill_blocks(filled: &mut [bool], closed: &[bool], cells: Cells, blocks: [usize; 2], size: usize) {
    let stride = cells.columns;

    let mut spread = |from: usize, to: usize| {
        if filled[from] && !closed[from] && !closed[to] {
            filled[to] = true;
        }
    };

    for block in 0..blocks[0] * blocks[1] {
        let start = block % blocks[0] * size + 1 + (block / blocks[0] * size + 1) * stride;
        let down = (0..size).map(|row| (row, (row > 0).then(|| row - 1)));
        let up = (0..size - 1).rev().map(|row| (row, Some(row + 1)));

        for (row, from_row) in down.chain(up) {
            let cell = |row: usize, column: usize| start + row * stride + column;

            if let Some(from_row) = from_row {
                (0..size).for_each(|column| spread(cell(from_row, column), cell(row, column)));
            }

            (1..size).for_each(|column| spread(cell(row, column - 1), cell(row, column)));
            (0..size - 1).rev().for_each(|column| spread(cell(row, column + 1), cell(row, column)));
        }
    }
}

/// The outlines of the filled cells, with holes the other way round.
fn outlines(filled: &[bool], cells: Cells, growth: i64, fills_holes: bool) -> Vec<Polygon> {
    let stride = cells.columns;
    let mut inside = filled.to_vec();

    if fills_holes {
        for row in 1..cells.rows - 1 {
            for cell in row * stride + 1..(row + 1) * stride - 1 {
                if (filled[cell - 1] && filled[cell + 1]) || (filled[cell - stride] && filled[cell + stride]) {
                    inside[cell] = true;
                }
            }
        }
    }

    // The sides between cells that are filled and those that are not, and which of them start at each corner.
    let mut sides: Vec<[Point; 2]> = Vec::new();
    let mut from: HashMap<Point, Vec<usize>> = HashMap::new();

    for row in 1..cells.rows {
        for column in 1..cells.columns {
            let cell = row * stride + column;
            let corner = |x: usize, y: usize| Point::new((column + x) as i64, (row + y) as i64);

            for (beside, mut side) in
                [(cell - 1, [corner(0, 1), corner(0, 0)]), (cell - stride, [corner(0, 0), corner(1, 0)])]
            {
                if inside[beside] == inside[cell] {
                    continue;
                }

                if !inside[beside] {
                    side.reverse();
                }

                from.entry(side[0]).or_default().push(sides.len());
                sides.push(side);
            }
        }
    }

    let mut is_used = vec![false; sides.len()];
    let mut outlines = Vec::new();

    for first in 0..sides.len() {
        if is_used[first] {
            continue;
        }

        let mut ring = Vec::new();
        let mut next = Some(first);

        while let Some(side) = next {
            is_used[side] = true;
            ring.push(sides[side][1]);
            next = side_after(&sides, &from, &is_used, first, side);
        }

        outlines.push(in_units(&ring, cells, growth));
    }

    outlines
}

/// Where two go on from the same corner, the one that turns left. `None` if that is the first again.
fn side_after(
    sides: &[[Point; 2]],
    from: &HashMap<Point, Vec<usize>>,
    is_used: &[bool],
    first: usize,
    side: usize,
) -> Option<usize> {
    let [start, end] = sides[side];
    let mut next = None;

    for &other in from.get(&end)? {
        if other == first {
            return None;
        }

        if is_used[other] {
            continue;
        }

        let [from, to] = sides[other];
        let turn = (end.x - start.x) * (to.y - from.y) - (to.x - from.x) * (end.y - start.y);

        if next.is_none() || turn > 0 {
            let is_second = next.is_some();
            next = Some(other);

            if is_second {
                break;
            }
        }
    }

    next
}

/// From corners of cells to points, with the sides moved outwards, and without points on straight sides.
fn in_units(ring: &[Point], cells: Cells, growth: i64) -> Polygon {
    let place = |value: i64, origin: i64| (value as f64 * cells.size) as i64 + origin;
    let place = |point: Point| Point::new(place(point.x, cells.origin.x), place(point.y, cells.origin.y));

    let corners = (0..ring.len()).filter_map(|index| {
        let before = place(ring[(index + ring.len() - 1) % ring.len()]);
        let after = place(ring[(index + 1) % ring.len()]);
        let (x, y) = (after.x - before.x, after.y - before.y);

        (x != 0 && y != 0).then(|| {
            let corner = place(ring[index]);

            Point::new(corner.x + if y > 0 { -growth } else { growth }, corner.y + if x < 0 { -growth } else { growth })
        })
    });

    Polygon::new(corners.collect())
}

/// A few points just inside each region.
fn samples(regions: &[Region]) -> Result<Vec<Point>, ClipError> {
    let mut samples = Vec::new();

    for region in regions.iter().filter(|region| region.outline.points.len() > 2) {
        let inner = offset_to_regions(std::slice::from_ref(region), -20.0, Corner::default())?;

        if let Some(inner) = inner.first() {
            let points = &inner.outline.points;
            samples.extend(points.iter().step_by(points.len() / points.len().min(4)));
        }
    }

    Ok(samples)
}

fn is_inside(region: &Region, point: Point) -> bool {
    let mut is_inside = false;

    for ring in region.polygons() {
        for (index, a) in ring.points.iter().enumerate() {
            let b = ring.points[(index + ring.points.len() - 1) % ring.points.len()];

            if (a.y > point.y) != (b.y > point.y) {
                let crossing = a.x as f64 + (b.x - a.x) as f64 * (point.y - a.y) as f64 / (b.y - a.y) as f64;
                is_inside ^= (point.x as f64) < crossing;
            }
        }
    }

    is_inside
}

#[cfg(test)]
mod tests {
    use super::*;

    const MM: i64 = 1_000_000;

    fn rectangle(x1: i64, y1: i64, x2: i64, y2: i64) -> Polygon {
        let corners = [(x1, y1), (x2, y1), (x2, y2), (x1, y2)];

        Polygon::new(corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec())
    }

    const PARAMS: ShapeParams = ShapeParams { style: ShapeStyle::Grid, spacing: 2.5, angle: 0.0, line_width: 0.4 };

    fn stretched(support: &[Polygon], left_out: &[Polygon], params: ShapeParams) -> Vec<Polygon> {
        let shapes = SupportShapes::new(support, left_out, params, Scale::default()).unwrap();

        shapes.stretched(0, true).unwrap()
    }

    fn area(polygons: &[Polygon]) -> f64 {
        polygons.iter().map(Polygon::area).sum::<f64>() / (MM as f64).powi(2)
    }

    #[test]
    fn a_grid_is_made_of_whole_squares() {
        let shapes = stretched(&[rectangle(1, 1, 4, 2)], &[], PARAMS);
        let bounds = Bounds::of_polygons(&shapes).unwrap();

        assert_eq!(shapes.len(), 1);
        assert!((area(&shapes) - 5.0 * 2.5).abs() < 1e-3);
        assert!(bounds.min.x.abs() < 10 && (bounds.max.x - 5 * MM).abs() < 10);
    }

    #[test]
    fn a_grid_stays_out_of_what_is_left_out() {
        // A wall goes through the square, and what is behind it needs no support.
        let wall = rectangle(-10, 1, 10, 2);
        let shapes = stretched(&[rectangle(0, 0, 1, 1)], std::slice::from_ref(&wall), PARAMS);

        assert!((area(&shapes) - 2.5).abs() < 1e-3);
        assert!(shapes.iter().flat_map(|shape| &shape.points).all(|point| point.y <= MM));
    }

    #[test]
    fn a_grid_can_be_turned() {
        let quarter = ShapeParams { angle: std::f64::consts::FRAC_PI_2, ..PARAMS };
        let shapes = stretched(&[rectangle(1, 1, 2, 4)], &[], quarter);

        assert!((area(&shapes) - 5.0 * 2.5).abs() < 1e-3);
    }

    #[test]
    fn growth_moves_all_sides_outwards() {
        let support = [rectangle(0, 0, 1, 1)];
        let shapes = SupportShapes::new(&support, &[], PARAMS, Scale::default()).unwrap();
        let [smaller, larger] = [-MM / 10, MM / 10].map(|growth| area(&shapes.stretched(growth, true).unwrap()));

        // The rectangle starts on a line, so that it reaches a little into the squares before it.
        assert!(smaller < area(&shapes.stretched(0, true).unwrap()));
        assert!(larger > area(&shapes.stretched(0, true).unwrap()));
    }

    #[test]
    fn snug_shapes_close_narrow_gaps() {
        let snug = ShapeParams { style: ShapeStyle::Snug, ..PARAMS };
        let near = [rectangle(0, 0, 10, 10), rectangle(12, 0, 20, 10)];
        let far = [rectangle(0, 0, 10, 10), rectangle(15, 0, 20, 10)];

        assert_eq!(stretched(&near, &[], snug).len(), 1);
        assert_eq!(stretched(&far, &[], snug).len(), 2);
        assert!((area(&stretched(&near, &[], snug)) - 200.0).abs() < 5.0);
    }

    #[test]
    fn nothing_needs_no_support() {
        for style in [ShapeStyle::Grid, ShapeStyle::Snug] {
            assert!(stretched(&[], &[rectangle(0, 0, 1, 1)], ShapeParams { style, ..PARAMS }).is_empty());
        }
    }

    #[test]
    fn refuses_a_grid_without_end() {
        let support = [rectangle(0, 0, 100, 100)];

        for spacing in [0.0, -1.0, f64::NAN, 1e-6] {
            let params = ShapeParams { spacing, line_width: 0.0, ..PARAMS };

            assert!(SupportShapes::new(&support, &[], params, Scale::default()).is_err(), "{spacing}");
        }
    }
}
