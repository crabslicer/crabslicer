// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TriangleMeshSlicer.cpp (make_loops, chain_lines_by_triangle_connectivity,
// chain_open_polylines_exact, chain_open_polylines_close_gaps).

//! Joining a layer's cuts into closed contours, mending what a broken mesh leaves open.

use crabslicer_geometry::{Point, Polygon, Scale, path_length, signed_area};

use crate::closest::{ClosestEnd, PathEnd};
use crate::facet::{MeshRef, Segment};

/// The widest gap that is closed, in millimetres.
const MAX_GAP: f64 = 2.0;

struct OpenPath {
    start: MeshRef,
    end: MeshRef,
    points: Vec<Point>,
    length: f64,
    consumed: bool,
}

impl OpenPath {
    fn consume(&mut self) -> Vec<Point> {
        self.length = 0.0;
        self.consumed = true;

        std::mem::take(&mut self.points)
    }
}

/// Edges for which `is_flat` is true get no point.
pub(crate) fn make_loops(mut segments: Vec<Segment>, is_flat: &[bool], scale: Scale) -> Vec<Polygon> {
    // So that the order of the triangles does not matter.
    segments.sort_by_key(|Segment { a, b, a_ref, b_ref }| {
        ((a_ref.edge, b_ref.edge), (a_ref.vertex, b_ref.vertex), (a.x, a.y), (b.x, b.y))
    });

    let mut loops = Vec::new();
    let mut open = chain_segments(&segments, is_flat, &mut loops);

    // Each is tried with the paths' own directions first, and only then turning some of them round.
    chain_exact(&mut open, &mut loops, false);
    chain_exact(&mut open, &mut loops, true);

    let max_gap = scale.scaled(MAX_GAP) as i64;
    close_gaps(&mut open, &mut loops, max_gap, false);
    close_gaps(&mut open, &mut loops, max_gap, true);

    loops
}

/// Joins cuts in the order they are in, and leaves out what does not close.
pub(crate) fn make_closed_loops(segments: &[Segment]) -> Vec<Polygon> {
    let mut loops = Vec::new();
    chain_segments(segments, &[], &mut loops);

    loops
}

/// Follows the cuts from triangle to triangle. Closed ones go to `loops`; the rest are returned.
fn chain_segments(segments: &[Segment], is_flat: &[bool], loops: &mut Vec<Polygon>) -> Vec<OpenPath> {
    let sorted_by = |key: fn(&Segment) -> Option<i32>| {
        let mut entries: Vec<(i32, usize)> =
            segments.iter().enumerate().filter_map(|(index, segment)| Some((key(segment)?, index))).collect();

        entries.sort_by_key(|&(id, _)| id);

        entries
    };

    let by_start_edge = sorted_by(|segment| segment.a_ref.edge);
    let by_start_vertex = sorted_by(|segment| segment.a_ref.vertex);
    let starts_on_flat =
        |segment: &Segment| segment.a_ref.edge.is_some_and(|edge| is_flat.get(edge as usize) == Some(&true));
    let mut used = vec![false; segments.len()];
    let mut open = Vec::new();

    let find = |entries: &[(i32, usize)], id: Option<i32>, used: &[bool]| {
        let id = id?;
        let first = entries.partition_point(|&(other, _)| other < id);

        entries[first..].iter().take_while(|&&(other, _)| other == id).map(|&(_, index)| index).find(|&i| !used[i])
    };

    for first in 0..segments.len() {
        if used[first] {
            continue;
        }

        used[first] = true;

        let mut points = vec![segments[first].a];
        let mut last = first;

        while let Some(next) = find(&by_start_edge, segments[last].b_ref.edge, &used)
            .or_else(|| find(&by_start_vertex, segments[last].b_ref.vertex, &used))
        {
            if !starts_on_flat(&segments[next]) {
                points.push(segments[next].a);
            }

            used[next] = true;
            last = next;
        }

        let (start, end) = (segments[first].a_ref, segments[last].b_ref);

        if start.meets(end) {
            if starts_on_flat(&segments[first]) {
                points.remove(0);
            }

            loops.push(Polygon::new(points));
            continue;
        }

        points.push(segments[last].b);
        open.push(OpenPath { start, end, length: path_length(&points), points, consumed: false });
    }

    open
}

/// The paths still open, longest first, so that contours grow from the longest pieces.
fn longest_first(open: &[OpenPath]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..open.len()).filter(|&index| !open[index].consumed).collect();
    order.sort_by(|&a, &b| open[b].length.total_cmp(&open[a].length));

    order
}

/// The number paths are matched by. Edges are negative, so edge 0 and vertex 0 coincide, as they do in OrcaSlicer.
fn end_id(open: &[OpenPath], end: PathEnd) -> i32 {
    let at = if end.is_start { open[end.path].start } else { open[end.path].end };

    match at.vertex {
        Some(vertex) => vertex,
        None => -at.edge.unwrap_or(-1),
    }
}

/// Joins paths that meet at the same edge or vertex of the mesh.
fn chain_exact(open: &mut [OpenPath], loops: &mut Vec<Polygon>, allow_reversed: bool) {
    let mut by_id: Vec<PathEnd> = Vec::with_capacity(2 * open.len());

    for (path, _) in open.iter().enumerate() {
        by_id.push(PathEnd { path, is_start: true });

        if allow_reversed {
            by_id.push(PathEnd { path, is_start: false });
        }
    }

    by_id.sort_by_key(|&end| end_id(open, end));

    for path in longest_first(open) {
        if open[path].consumed {
            continue;
        }

        open[path].consumed = true;

        let end = PathEnd { path, is_start: false };

        loop {
            // 1. Find a path that starts where this one ends.
            let id = end_id(open, end);
            let first = by_id.partition_point(|&other| end_id(open, other) < id);

            let next = by_id[first..]
                .iter()
                .copied()
                .take_while(|&other| end_id(open, other) == id)
                .find(|other| !open[other.path].consumed);

            let Some(next) = next else {
                open[path].consumed = false;
                break;
            };

            // 2. Add it to this one, leaving out the point they share.
            let length = open[next.path].length;
            let mut points = open[next.path].consume();

            if !next.is_start {
                points.reverse();
            }

            open[path].points.extend_from_slice(&points[1..]);
            open[path].length += length;

            if allow_reversed {
                // This path now ends where the other one did. The two ends trade places, which keeps `by_id` sorted.
                let far_end = PathEnd { path: next.path, is_start: !next.is_start };
                let position = |wanted: PathEnd| by_id.iter().position(|&other| other == wanted);
                let positions = position(end).zip(position(far_end));

                let own_ref = open[path].end;
                let far = &mut open[next.path];
                let far_ref = if far_end.is_start { &mut far.start } else { &mut far.end };
                open[path].end = std::mem::replace(far_ref, own_ref);

                if let Some((a, b)) = positions {
                    by_id.swap(a, b);
                }
            }

            // 3. Stop once it closes.
            if open[path].start.meets(open[path].end) {
                let mut points = std::mem::take(&mut open[path].points);
                points.pop();
                push_loop(loops, points, allow_reversed);
                break;
            }
        }
    }
}

/// Joins paths whose ends are near each other, and closes those whose own ends are.
fn close_gaps(open: &mut [OpenPath], loops: &mut Vec<Polygon>, max_gap: i64, allow_reversed: bool) {
    for path in open.iter_mut().filter(|path| !path.consumed) {
        path.length = path_length(&path.points);
    }

    let order = longest_first(open);
    let mut ends = ClosestEnd::new(max_gap);

    for &path in &order {
        ends.insert(PathEnd { path, is_start: true }, open[path].points[0]);

        if allow_reversed {
            ends.insert(PathEnd { path, is_start: false }, last_point(&open[path].points));
        }
    }

    for path in order {
        if open[path].consumed {
            continue;
        }

        if allow_reversed {
            ends.remove(PathEnd { path, is_start: false }, last_point(&open[path].points));
        }

        open[path].consumed = true;
        let mut joined = 1;

        loop {
            let start_point = open[path].points[0];
            let end_point = last_point(&open[path].points);

            // 1. Choose between closing this path and adding another to it.
            let next = ends.find(end_point, |end| !open[end.path].consumed);
            let closing_distance = end_point.distance_squared(start_point);
            let mut closes = closing_distance < max_gap as f64 * max_gap as f64;

            if closes && next.is_some_and(|(_, distance)| closing_distance < distance) {
                closes = closing_distance.sqrt() < 0.3 * path_length(&open[path].points);
            }

            if closes {
                ends.remove(PathEnd { path, is_start: true }, start_point);

                let mut points = std::mem::take(&mut open[path].points);

                if closing_distance == 0.0 {
                    points.pop();
                }

                push_loop(loops, points, allow_reversed && joined > 1);
                break;
            }

            let Some((next, _)) = next else {
                open[path].consumed = false;

                if allow_reversed {
                    ends.insert(PathEnd { path, is_start: false }, end_point);
                }

                break;
            };

            // 2. Add the nearest path.
            let mut points = open[next.path].consume();
            ends.remove(PathEnd { path: next.path, is_start: true }, points[0]);

            if allow_reversed {
                ends.remove(PathEnd { path: next.path, is_start: false }, last_point(&points));
            }

            if !next.is_start {
                points.reverse();
            }

            let skip = usize::from(points[0] == end_point);
            open[path].points.extend_from_slice(&points[skip..]);
            joined += 1;
        }
    }
}

fn last_point(points: &[Point]) -> Point {
    points[points.len() - 1]
}

/// Adds a mended contour. One patched together from pieces turned round has no direction of its own, so it is made
/// counter-clockwise, which may close a hole.
fn push_loop(loops: &mut Vec<Polygon>, mut points: Vec<Point>, orient: bool) {
    if points.len() < 3 {
        return;
    }

    if orient && signed_area(&points) < 0.0 {
        points.reverse();
    }

    loops.push(Polygon::new(points));
}
