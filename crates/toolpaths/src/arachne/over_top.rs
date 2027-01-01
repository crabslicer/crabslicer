// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PerimeterGenerator.cpp (clip_inner_walls_over_top).

//! Cuts the parts out of inner walls that run over a top, where infill takes their place.

use crabslicer_clipper::{ClipError, Corner, End, Operation, cut_wide_path, offset_to_regions, widen_path};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, path_length};

use super::{Junction, Line};
use crate::polygons;
use crate::top::length_over;
use crate::walls::MARGIN;

type Piece = Vec<(Point, i64)>;

/// `width` is that of an inner wall. Gives what the walls cover that stay although they touch the top, since little of
/// them would be cut out.
pub fn cut_over_top(insets: &mut [Vec<Line>], top: &[Region], width: i64) -> Result<Vec<Polygon>, ClipError> {
    let bounds = Bounds::of_polygons(polygons(top)).unwrap_or_default().grown(MARGIN);
    // The end of a line is round, and reaches half its width further.
    let cut = offset_to_regions(top, width as f32 / 2.0, Corner::default())?;
    let mut kept = Vec::new();

    for lines in insets {
        for line in std::mem::take(lines) {
            if line.junctions.is_empty() {
                continue;
            }

            let points = line.points();
            let over = length_over(&points, top, bounds)?;

            if over <= 0.0 {
                lines.push(line);
                continue;
            }

            let length = path_length(&points);

            if over >= length - MARGIN as f64 {
                continue;
            }

            let widths: Vec<i64> = line.junctions.iter().map(|junction| junction.width).collect();
            let pieces = joined(cut_wide_path(Operation::Difference, &points, &widths, polygons(&cut))?);
            let left: f64 = pieces.iter().map(length_of).sum();

            if length - left < 2.0 * width as f64 {
                let widest = widths.iter().copied().max().unwrap_or(0);
                kept.append(&mut widen_path(&points, widest as f32 / 2.0, Corner::Square, End::Flat)?);
                lines.push(line);
                continue;
            }

            for piece in pieces {
                let junctions: Vec<Junction> =
                    piece.into_iter().map(|(point, width)| Junction { point, width, inset: line.inset }).collect();

                let piece = Line { junctions, inset: line.inset, is_odd: line.is_odd, is_closed: false };

                if piece.junctions.len() >= 2 && piece.length() >= width {
                    lines.push(piece);
                }
            }
        }
    }

    Ok(kept)
}

fn length_of(piece: &Piece) -> f64 {
    piece.windows(2).map(|ends| ends[1].0.distance_squared(ends[0].0).sqrt()).sum()
}

/// A closed line is also cut where it starts, and pieces may have been turned round. Puts those together that meet.
fn joined(mut pieces: Vec<Piece>) -> Vec<Piece> {
    let do_meet = |a: Option<&(Point, i64)>, b: Option<&(Point, i64)>| {
        a.zip(b).is_some_and(|((a, _), (b, _))| (a.x - b.x).abs() <= MARGIN && (a.y - b.y).abs() <= MARGIN)
    };

    let mut first = 0;

    while first < pieces.len() {
        let mut second = first + 1;

        while second < pieces.len() {
            let (before, after) = pieces.split_at_mut(second);
            let (a, b) = (&mut before[first], &mut after[0]);

            if do_meet(a.first(), b.first()) || do_meet(a.first(), b.last()) {
                a.reverse();
            }

            if do_meet(a.last(), b.last()) {
                b.reverse();
            }

            if do_meet(a.last(), b.first()) {
                let b = pieces.remove(second);
                pieces[first].extend(b.into_iter().skip(1));
                // The ends are others now.
                second = first + 1;
            } else {
                second += 1;
            }
        }

        first += 1;
    }

    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    const MM: i64 = 1_000_000;

    fn line(points: &[(i64, i64)], is_closed: bool) -> Line {
        let at = |&(x, y): &(i64, i64)| Junction { point: Point::new(x * MM, y * MM), width: 400_000, inset: 1 };
        Line { junctions: points.iter().map(at).collect(), inset: 1, is_odd: false, is_closed }
    }

    fn block(x: i64, y: i64, width: i64, height: i64) -> Region {
        let corners = [(x, y), (x + width, y), (x + width, y + height), (x, y + height)];
        Region::new(Polygon::new(corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec()), Vec::new())
    }

    #[test]
    fn a_ring_is_cut_open_where_it_runs_over_a_top() {
        let ring = line(&[(0, 0), (20, 0), (20, 20), (0, 20), (0, 0)], true);
        let mut insets = [vec![ring.clone()]];
        let kept = cut_over_top(&mut insets, &[block(15, 5, 10, 10)], 400_000).unwrap();

        // One piece, although the ring starts in the middle of it. The infill begins half a width from its ends.
        let [piece] = &insets[0][..] else {
            panic!("one piece");
        };

        assert!(!piece.is_closed && kept.is_empty());
        assert!((piece.length() - 80 * MM + 10 * MM + 400_000).abs() < 10);

        // Away from the top, and wholly on it.
        let mut insets = [vec![ring.clone(), line(&[(41, 1), (45, 1)], false)]];
        cut_over_top(&mut insets, &[block(40, 0, 10, 10)], 400_000).unwrap();

        assert_eq!(insets, [vec![ring]]);
    }

    #[test]
    fn a_line_that_only_touches_a_top_stays_whole() {
        let mut insets = [vec![line(&[(0, 0), (20, 0)], false)]];

        let corner = Polygon::new(
            [(9_900_000, -100_000), (10_100_000, -100_000), (10_000_000, 100_000)]
                .map(|(x, y)| Point::new(x, y))
                .to_vec(),
        );

        let kept = cut_over_top(&mut insets, &[Region::new(corner, Vec::new())], 400_000).unwrap();

        assert_eq!(insets[0], [line(&[(0, 0), (20, 0)], false)]);
        assert!((kept[0].area() / (MM * MM) as f64 - 8.0).abs() < 0.01);
    }
}
