// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ClipperUtils.cpp (union_pt_chained_outside_in) and Polyline.cpp (clip_end).

//! What brims, infill and supports do with their lines.

use crabslicer_clipper::{ClipError, nest};
use crabslicer_geometry::{Point, Polygon, signed_area};

use crate::order_by_distance;

/// Takes `length` units off the end of a path.
pub fn shorten(points: &mut Vec<Point>, mut length: f64) {
    while length > 0.0
        && let Some(last) = points.pop()
    {
        let Some(&before) = points.last() else {
            return;
        };

        let squared = before.distance_squared(last);

        if squared > length * length {
            let share = length / squared.sqrt();
            let between = |last: i64, before: i64| (last as f64 + (before as f64 - last as f64) * share) as i64;

            points.push(Point::new(between(last.x, before.x), between(last.y, before.y)));

            return;
        }

        length -= squared.sqrt();
    }
}

/// Each ring and then those in it, with little travel between those beside each other. They end where they start.
pub fn order_outside_in(rings: &[Polygon]) -> Result<Vec<Vec<Point>>, ClipError> {
    let tree = nest(rings)?;
    let mut loops = Vec::new();

    // The next one comes last.
    let ordered = |nodes: &[usize]| {
        let places: Vec<_> = nodes.iter().map(|&node| [tree.nodes[node].points[0]; 2].into()).collect();
        let order = order_by_distance(&places, None).into_iter().map(|(index, _)| nodes[index]);

        order.rev().collect::<Vec<usize>>()
    };

    let mut pending = ordered(&tree.roots);

    while let Some(node) = pending.pop() {
        let mut ring = Polygon::new(tree.nodes[node].points.clone());

        if signed_area(&ring.points) < 0.0 {
            ring.points.reverse();
        }

        ring.points.extend(ring.points.first().copied());
        loops.push(ring.points);
        pending.extend(ordered(&tree.nodes[node].children));
    }

    Ok(loops)
}
