// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportCommon.cpp (modulate_extrusion_by_overlapping_layers) and Point.hpp
// (ClosestPointInRadiusLookup).

//! Prints less where a layer of a support is partly as high as one that is there already.

use std::collections::HashMap;

use crabslicer_clipper::{Corner, FillRule, Operation, cut_paths, offset, unite};
use crabslicer_geometry::{Point, Polygon, Scale};
use crabslicer_toolpaths::ToolpathError;

use crate::SupportLayer;
use crate::lines::{SupportLine, SupportPiece};

/// Lines with the same cross-section, or what is left of them.
struct Pieces {
    flow: crabslicer_toolpaths::Flow,
    paths: Vec<Vec<Point>>,
}

/// Cuts `lines`, which are up to `top`, where they cross the layers below, which are given from the lowest up. They must
/// all have the same cross-section.
pub(crate) fn thin_over(
    lines: Vec<SupportLine>,
    top: f64,
    below: &[&SupportLayer],
    scale: Scale,
) -> Result<Vec<SupportLine>, ToolpathError> {
    let Some(&SupportLine { is_dense, ref pieces, .. }) = lines.first().filter(|_| !below.is_empty()) else {
        return Ok(lines);
    };

    let flow = pieces[0].flow;
    let margin = scale.scaled(0.5 * f64::from(flow.width())) as f32;
    let paths: Vec<Vec<Point>> = lines.into_iter().flat_map(|line| line.pieces).map(|piece| piece.path).collect();
    let ends: Vec<(Point, Point)> = paths.iter().map(|path| (path[0], path[path.len() - 1])).collect();

    let mut whole = paths;
    let mut all = Vec::with_capacity(below.len() + 1);

    for layer in below.iter().rev() {
        let taken: Vec<Polygon> = offset(&unite(&layer.areas, FillRule::NonZero)?, margin, Corner::default())?;
        let cut = |operation| cut_paths(operation, whole.iter().map(Vec::as_slice), &taken);
        let (inside, outside) = (cut(Operation::Intersection)?, cut(Operation::Difference)?);

        all.push(Pieces { flow: flow.with_height((top - layer.top) as f32)?, paths: inside });
        whole = outside;
    }

    all.reverse();
    all.push(Pieces { flow, paths: whole });

    Ok(rejoin(all, &ends, is_dense))
}

/// Puts the pieces of each line together again, in the order of the lines.
fn rejoin(mut all: Vec<Pieces>, ends: &[(Point, Point)], is_dense: bool) -> Vec<SupportLine> {
    let places = Places::new(&all);
    let mut lines = Vec::new();

    for &(start, end) in ends {
        let mut pieces: Vec<SupportPiece> = Vec::new();
        let mut place = start;

        while let Some((group, index, is_start)) = places.closest(&all, place) {
            let Pieces { flow, paths } = &mut all[group];
            let mut path = std::mem::take(&mut paths[index]);

            if !is_start {
                path.reverse();
            }

            path[0] = place;
            place = path[path.len() - 1];

            match pieces.last_mut() {
                Some(last) if last.flow.height() == flow.height() && last.flow.area() == flow.area() => {
                    last.path.pop();
                    last.path.append(&mut path);
                }
                _ => pieces.push(SupportPiece { flow: *flow, path }),
            }

            if place == end {
                break;
            }
        }

        if !pieces.is_empty() {
            lines.push(SupportLine { is_dense, is_loop: false, pieces });
        }
    }

    // What could not be put together is printed by itself.
    for Pieces { flow, paths } in all {
        let left = paths.into_iter().filter(|path| path.len() > 1);

        lines.extend(left.map(|path| SupportLine {
            is_dense,
            is_loop: false,
            pieces: vec![SupportPiece { flow, path }],
        }));
    }

    lines
}

/// An end of a path: its group, its number in that, and whether it is the first point.
type End = (usize, usize, bool);

/// Finds ends that are all but in the same place, as clipping moves them a little.
struct Places {
    cells: HashMap<(i64, i64), Vec<End>>,
}

impl Places {
    /// In units.
    const RADIUS: f64 = 7.0;
    const CELL_BITS: u32 = 5;
    const HALF_CELL: i64 = 1 << (Self::CELL_BITS - 1);

    fn new(all: &[Pieces]) -> Self {
        let mut cells: HashMap<_, Vec<End>> = HashMap::new();

        for (group, pieces) in all.iter().enumerate() {
            for (index, path) in pieces.paths.iter().enumerate().filter(|(_, path)| path.len() > 1) {
                for (point, is_start) in [(path[0], true), (path[path.len() - 1], false)] {
                    let cell = (point.x >> Self::CELL_BITS, point.y >> Self::CELL_BITS);
                    cells.entry(cell).or_default().push((group, index, is_start));
                }
            }
        }

        Self { cells }
    }

    /// The end closest to a place, of a path that is not taken yet.
    fn closest(&self, all: &[Pieces], place: Point) -> Option<End> {
        let corner = [place.x, place.y].map(|length| (length + Self::HALF_CELL) >> Self::CELL_BITS);
        let mut closest = None;
        let mut least = Self::RADIUS * Self::RADIUS;

        for (x, y) in [(-1, -1), (0, -1), (-1, 0), (0, 0)] {
            for &(group, index, is_start) in self.cells.get(&(corner[0] + x, corner[1] + y)).into_iter().flatten() {
                let path = &all[group].paths[index];

                let Some(&point) = (if is_start { path.first() } else { path.last() }) else {
                    continue;
                };

                let distance = place.distance_squared(point);

                if distance < least {
                    (closest, least) = (Some((group, index, is_start)), distance);
                }
            }
        }

        closest
    }
}
