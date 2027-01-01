// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportCommon.cpp (tree_supports_generate_paths).

//! The lines of branches, which are hollow.

use std::f64::consts::PI;

use crabslicer_clipper::{Spot, offset_polygon, offset_twice, subtract_traced};
use crabslicer_geometry::{Point, Polygon, Region, Scale};
use crabslicer_toolpaths::{Flow, ToolpathError, shorten};

use super::MITER;
use crate::EPSILON;
use crate::lines::{SEAM_GAP, SupportLine, SupportPart, perimeters};

/// The sides of an outline that is one line further in, where the lines along that outline can begin.
type Inside = Vec<Vec<Spot<i64>>>;

/// Draws the walls of what is between the contacts of a tree, with as many of them as `count` tells.
pub(crate) fn draw_walls(
    regions: Vec<Region>,
    flow: Flow,
    count: u32,
    scale: Scale,
) -> Result<Vec<SupportPart>, ToolpathError> {
    /// A branch as thick as this has two walls unless it is told otherwise, in millimetres.
    const THICK: f64 = 5.0;

    let least_for_two = match count {
        0 => 0.25 * (scale.scaled(THICK) * scale.scaled(THICK)) * PI,
        1 => f64::MAX,
        _ => 0.1,
    };

    let width = flow.scaled_width(scale) as f64;
    let clip = flow.scaled_spacing(scale) as f64 * SEAM_GAP;
    let mut parts: Vec<SupportPart> = Vec::new();

    for region in regions {
        let line = |path| SupportLine::new(path, flow, false);

        if region.area() <= least_for_two {
            let lines = inner_walls(&region, flow, scale)?.into_iter().filter_map(line);

            match parts.last_mut().filter(|part| !part.keeps_order) {
                Some(part) => part.lines.extend(lines),
                None => parts.push(SupportPart { lines: lines.collect(), is_reversible: false, keeps_order: false }),
            }

            continue;
        }

        let inside = offset_twice(
            std::slice::from_ref(&region),
            (-1.5 * width) as f32,
            (0.5 * width) as f32,
            Default::default(),
        )?;

        let mut paths = Vec::new();

        if inside.is_empty() {
            paths.extend(inner_walls(&region, flow, scale)?);
        } else {
            paths.extend(perimeters(&region, clip));

            for region in &inside {
                paths.extend(inner_walls(region, flow, scale)?);
            }
        }

        // The inner walls first.
        let lines: Vec<SupportLine> = paths.into_iter().rev().filter_map(line).collect();

        if !lines.is_empty() {
            parts.push(SupportPart { lines, is_reversible: false, keeps_order: true });
        }
    }

    Ok(parts)
}

/// Lines along the outline and the holes. Each starts a little inside, so that what comes out there first does no harm.
fn inner_walls(region: &Region, flow: Flow, scale: Scale) -> Result<Vec<Vec<Point>>, ToolpathError> {
    /// How long that start is, in lines beside each other.
    const START: f64 = 6.0;

    let width = flow.scaled_width(scale) as f64;
    let spacing = flow.scaled_spacing(scale) as f64;
    let inside = shrunk(region, width as f32)?;
    let mut paths = Vec::new();

    for (index, polygon) in region.polygons().enumerate() {
        let mut path = polygon.points.clone();

        // Clockwise, as the start is added to the end, and all of it is turned around then.
        if index == 0 {
            path.reverse();
        }

        path.extend(path.first().copied());
        shorten(&mut path, spacing * SEAM_GAP);

        if path.len() < 2 {
            continue;
        }

        add_start(&mut path, &inside, index as i64, spacing * START, 3.0 * width);
        path.reverse();
        paths.push(path);
    }

    Ok(paths)
}

/// All clockwise. Each point has the number of the outline or the hole that it is from, and is below zero where two of
/// them cross.
fn shrunk(region: &Region, by: f32) -> Result<Inside, ToolpathError> {
    let mut outlines = Vec::new();
    let mut holes = Vec::new();

    for (index, polygon) in region.polygons().enumerate() {
        let mut polygon = polygon.clone();

        if polygon.area() < 0.0 {
            polygon.points.reverse();
        }

        let moved = offset_polygon(&polygon, if index == 0 { -by } else { by }, MITER)?;
        let moved = moved.into_iter().map(|polygon| (polygon, index as i64));

        if index == 0 { outlines.extend(moved) } else { holes.extend(moved) }
    }

    let mut inside = if outlines.is_empty() {
        Vec::new()
    } else if holes.is_empty() {
        let marked = |(polygon, mark): &(Polygon, i64)| {
            polygon.points.iter().map(|&Point { x, y }| Spot { x, y, mark: *mark }).collect()
        };

        outlines.iter().map(marked).collect()
    } else {
        subtract_traced(&outlines, &holes)?
    };

    for path in &mut inside {
        if area(path) > 0.0 {
            path.reverse();
        }
    }

    Ok(inside)
}

fn area(path: &[Spot<i64>]) -> f64 {
    Polygon::new(path.iter().copied().map(Point::from).collect()).area()
}

/// Goes on from the end of `path` along the outline inside, if that is no further away than `reach`.
fn add_start(path: &mut Vec<Point>, inside: &Inside, mark: i64, length: f64, reach: f64) {
    let to_f64 = |Point { x, y }: Point| [x as f64, y as f64];
    let minus = |a: [f64; 2], b: [f64; 2]| [a[0] - b[0], a[1] - b[1]];
    let dot = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];
    let along = |from: [f64; 2], by: [f64; 2], share: f64| [from[0] + by[0] * share, from[1] + by[1] * share];
    let to_point = |[x, y]: [f64; 2]| Point::new(x as i64, y as i64);

    let end = to_f64(path[path.len() - 1]);
    let mut closest = (f64::MAX, None);

    for ring in inside {
        for (index, &from) in ring.iter().enumerate() {
            let to = ring[(index + 1) % ring.len()];
            let is_own = [from, to].map(|spot| spot.mark == mark);

            if is_own == [false; 2] {
                continue;
            }

            let start = to_f64(from.into());
            let side = minus(to_f64(to.into()), start);
            let squared = dot(side, side);
            let share = if squared == 0.0 { 0.0 } else { (dot(side, minus(end, start)) / squared).clamp(0.0, 1.0) };

            if (is_own[0] || share > EPSILON) && (is_own[1] || share < 1.0 - EPSILON) {
                let place = along(start, side, share);
                let apart = minus(place, end);
                let distance = dot(apart, apart);

                if distance < closest.0 {
                    closest = (distance, Some((ring, index, share, place)));
                }
            }
        }
    }

    let (distance, Some((ring, first, share, place))) = closest else {
        return;
    };

    if distance >= reach * reach {
        return;
    }

    path.push(to_point(place));

    let after = |index: usize| (index + 1) % ring.len();
    let spot = |index: usize| to_f64(ring[index].into());
    let apart = minus(end, place);
    let mut left = length - dot(apart, apart).sqrt();
    let side = minus(spot(after(first)), spot(first));
    let whole = dot(side, side).sqrt();

    if left < (1.0 - share) * whole {
        path.push(to_point(along(place, side, left / whole)));

        return;
    }

    // As OrcaSlicer, this does not count the rest of the first side.
    let mut index = after(first);
    path.push(ring[index].into());

    while ring[index].mark == mark && left > 0.0 && index != first {
        let next = after(index);
        let side = minus(spot(next), spot(index));
        let whole = dot(side, side).sqrt();

        if left <= whole {
            path.push(to_point(along(spot(index), side, left / whole)));
            break;
        }

        path.push(ring[next].into());
        left -= whole;
        index = next;
    }
}
