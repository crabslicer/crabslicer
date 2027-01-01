// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PerimeterGenerator.cpp (arachne_lines_touch, renumber_inner_walls_by_depth,
// widest_bead, length_off_reference and walls_footprint).

//! Which lines lie right beside each other, and where two ways to lay them differ.

use crabslicer_clipper::{ClipError, Corner, End, FillRule, Operation, clip, cut_paths, widen_path, widen_paths};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, path_length};

use super::Line;
use super::plane::to_f64;
use crate::polygons;

/// Whether two lines are somewhere no further apart than half their widths together, or than `least`.
pub fn do_touch(a: &Line, b: &Line, least: f64) -> bool {
    let reaches = |from: &Line, to: &Line| {
        from.junctions.iter().any(|junction| {
            let [x, y] = to_f64(junction.point);

            to.junctions.windows(2).any(|side| {
                let [start_x, start_y] = to_f64(side[0].point);
                let [end_x, end_y] = to_f64(side[1].point);
                let (along_x, along_y) = (end_x - start_x, end_y - start_y);
                let squared = along_x * along_x + along_y * along_y;

                let share = if squared > 0.0 {
                    (((x - start_x) * along_x + (y - start_y) * along_y) / squared).clamp(0.0, 1.0)
                } else {
                    0.0
                };

                let width = side[0].width as f64 + share * (side[1].width - side[0].width) as f64;
                let most = least.max(0.5 * (junction.width as f64 + width));
                let (away_x, away_y) = (start_x + share * along_x - x, start_y + share * along_y - y);

                (away_x * away_x + away_y * away_y).sqrt() <= most
            })
        })
    };

    reaches(a, b) || reaches(b, a)
}

/// A box that lines touching this one reach into.
fn reach_of(line: &Line) -> Bounds {
    let widest = line.junctions.iter().map(|junction| junction.width).max().unwrap_or(0);

    Bounds::of(line.junctions.iter().map(|junction| junction.point)).unwrap_or_default().grown(widest)
}

/// Gives the lines inside the outer walls their depth anew. Those between the outer walls and a top begin at both, so
/// that one along the top is numbered as a second wall, with others between it and the outer wall. Those that follow
/// from the outer walls keep their number, and any other gets one more than the deepest that it touches.
///
/// `reaches` are how far apart walls are that touch an outer and an inner wall, to which `rounding` is added. The
/// result has the walls of depth one first.
pub fn by_depth(outer: &[Line], inner: Vec<Vec<Line>>, reaches: (i64, i64), rounding: f64) -> Vec<Vec<Line>> {
    let mut lines: Vec<Line> = inner.into_iter().flatten().filter(|line| !line.junctions.is_empty()).collect();
    let bounds: Vec<Bounds> = lines.iter().map(reach_of).collect();
    let (outer_reach, inner_reach) = (reaches.0 as f64 + rounding, reaches.1 as f64 + rounding);
    let touch = |a: usize, b: usize| bounds[a].overlaps(bounds[b]) && do_touch(&lines[a], &lines[b], inner_reach);

    let mut depths = vec![0; lines.len()];
    let mut latest = Vec::new();

    for wall in outer {
        let reach = reach_of(wall);

        for (number, line) in lines.iter().enumerate() {
            if depths[number] == 0
                && line.inset == 1
                && reach.overlaps(bounds[number])
                && do_touch(wall, line, outer_reach)
            {
                depths[number] = 1;
                latest.push(number);
            }
        }
    }

    let mut numbered = latest.clone();

    for depth in 2.. {
        if latest.is_empty() {
            break;
        }

        let is_next = |&number: &usize| {
            depths[number] == 0 && lines[number].inset == depth && latest.iter().any(|&last| touch(last, number))
        };

        let next: Vec<usize> = (0..lines.len()).filter(is_next).collect();

        next.iter().for_each(|&number| depths[number] = depth);
        numbered.extend(&next);
        latest = next;
    }

    // The others, away from those.
    latest = numbered;

    while !latest.is_empty() {
        let mut next = Vec::new();

        for number in 0..lines.len() {
            if depths[number] != 0 {
                continue;
            }

            let mut deepest = 0;

            for &last in &latest {
                if depths[last] > deepest && touch(last, number) {
                    deepest = depths[last];
                }
            }

            if deepest > 0 {
                depths[number] = deepest + 1;
                next.push(number);
            }
        }

        latest = next;
    }

    let mut insets: Vec<Vec<Line>> = Vec::new();

    for (line, depth) in lines.iter_mut().zip(depths) {
        if depth > 0 {
            line.inset = depth;
        }
    }

    for line in lines {
        if insets.len() < line.inset {
            insets.resize(line.inset, Vec::new());
        }

        insets[line.inset - 1].push(line);
    }

    insets
}

pub fn widest<'a>(lines: impl IntoIterator<Item = &'a Line>) -> i64 {
    lines.into_iter().flat_map(|line| &line.junctions).map(|junction| junction.width).max().unwrap_or(0)
}

/// How much of `lines` is further than `tolerance` from `others`, apart from what lies in `left_out`.
pub fn length_beside(lines: &[Line], others: &[Line], left_out: &[Region], tolerance: f32) -> Result<f64, ClipError> {
    let paths = |lines: &[Line]| -> Vec<Vec<Point>> {
        lines.iter().filter(|line| line.junctions.len() >= 2).map(Line::points).collect()
    };

    let (lines, others) = (paths(lines), paths(others));
    let near = widen_paths(others.iter().map(Vec::as_slice), tolerance, Corner::Square, End::Flat)?;
    let mut beside = cut_paths(Operation::Difference, lines.iter().map(Vec::as_slice), &near)?;

    if !left_out.is_empty() {
        beside = cut_paths(Operation::Difference, beside.iter().map(Vec::as_slice), polygons(left_out))?;
    }

    Ok(beside.iter().map(|path| path_length(path)).sum())
}

/// What the lines cover.
pub fn covered_by(lines: &[Line]) -> Result<Vec<Polygon>, ClipError> {
    let mut covered = Vec::new();

    for side in lines.iter().flat_map(|line| line.junctions.windows(2)) {
        let width = side[0].width.max(side[1].width);

        if width > 0 {
            let ends = [side[0].point, side[1].point];
            covered.append(&mut widen_path(&ends, width as f32 / 2.0, Corner::Square, End::Flat)?);
        }
    }

    clip(Operation::Union, &covered, [], FillRule::NonZero)
}
