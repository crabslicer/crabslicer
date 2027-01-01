// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/FillBase.cpp (join_close_ends) and Geometry.hpp (segments_intersect).

//! Joins sparse lines whose ends are next to each other, so that they are printed in one go.

use std::collections::{HashMap, HashSet};

use crabslicer_geometry::{Point, Scale};

use super::groups::Groups;
use super::line_tree::{Line, LineTree};
use super::lines::Path;
use crate::solid::EPSILON;

type Cell = (i64, i64);

/// The ends of lines in squares as large as the widest gap, so that what is close to an end is in the squares around.
///
/// End `2n` is the first point of line `n`, and `2n + 1` the last.
struct Ends {
    points: Vec<Option<Point>>,
    cells: HashMap<Cell, Vec<usize>>,
    size: f64,
}

impl Ends {
    fn new(lines: &[Path], size: f64) -> Self {
        let ends = |line: &Path| match line[..] {
            [first, .., last] => [Some(first), Some(last)],
            _ => [None, None],
        };

        let mut ends = Self { points: lines.iter().flat_map(ends).collect(), cells: HashMap::new(), size };

        for (end, point) in ends.points.iter().enumerate() {
            if let Some(point) = *point {
                ends.cells.entry(ends.cell(point)).or_default().push(end);
            }
        }

        ends
    }

    fn cell(&self, point: Point) -> Cell {
        let number = |place: i64| (place as f64 / self.size).floor() as i64;

        (number(point.x), number(point.y))
    }

    /// Of an end that is in a cell.
    fn point(&self, end: usize) -> Point {
        self.points[end].expect("only the ends of proper lines are in cells")
    }

    fn near(&self, cell: Cell, distance: i64) -> impl Iterator<Item = usize> {
        around(cell, distance).filter_map(|cell| self.cells.get(&cell)).flatten().copied()
    }
}

fn around((x, y): Cell, distance: i64) -> impl Iterator<Item = Cell> {
    (x - distance..=x + distance).flat_map(move |x| (y - distance..=y + distance).map(move |y| (x, y)))
}

/// A place where two lines could be joined.
struct Gap {
    /// Whether the ends do not meet.
    is_open: bool,

    /// Whether one of two ends that do not meet is where its line ends, rather than where it starts.
    is_behind: bool,
    length: f64,
    ends: [usize; 2],
}

/// Joins lines whose ends are no further than `widest` from each other, unless that would cross another line.
pub(super) fn join_close_ends(mut lines: Vec<Path>, widest: f64, is_reversible: bool, scale: Scale) -> Vec<Path> {
    if lines.len() < 2 || widest <= 0.0 {
        return lines;
    }

    let nothing = scale.scaled(EPSILON);
    let ends = Ends::new(&lines, widest);
    let gaps = find_gaps(&lines, &ends, is_reversible, nothing);

    if gaps.is_empty() {
        return lines;
    }

    let others = LineTree::new(sides_near(&lines, &ends, &gaps));
    let mut partners: Vec<Option<usize>> = vec![None; 2 * lines.len()];
    let mut groups = Groups::new(lines.len());

    for Gap { ends: [a, b], .. } in gaps {
        if partners[a].is_none()
            && partners[b].is_none()
            && !groups.are_same(a / 2, b / 2)
            && !is_crossed(&ends, &partners, &others, [a, b], nothing)
        {
            partners[a] = Some(b);
            partners[b] = Some(a);
            groups.unite(a / 2, b / 2);
        }
    }

    // From each line with a loose end on to those joined to it.
    let mut result = Vec::new();
    let mut is_done = vec![false; lines.len()];

    for side in [0, 1] {
        for line in 0..lines.len() {
            if is_done[line] || partners[2 * line + side].is_some() {
                continue;
            }

            let mut path: Path = Vec::new();
            let mut next = Some(2 * line + side);

            while let Some(end) = next {
                let mut part = std::mem::take(&mut lines[end / 2]);
                is_done[end / 2] = true;

                if end % 2 == 1 {
                    part.reverse();
                }

                let is_same = !path.is_empty() && path.last() == part.first();
                path.extend(part.into_iter().skip(usize::from(is_same)));
                next = partners[end ^ 1];
            }

            result.push(path);
        }
    }

    result
}

/// The gaps in the order in which they are closed: first where ends meet, and then from the shortest on those between
/// the starts of lines. Lines beside each other are joined on the same side that way, which leaves their loose ends
/// next to each other too.
fn find_gaps(lines: &[Path], ends: &Ends, is_reversible: bool, nothing: f64) -> Vec<Gap> {
    // Whether a line runs down the axis along which it is longest.
    let is_backwards: Vec<bool> = lines
        .iter()
        .map(|line| {
            let &[first, .., last] = &line[..] else {
                return false;
            };

            let (x, y) = ((last.x - first.x) as f64, (last.y - first.y) as f64);

            if x.abs() >= y.abs() { x < 0.0 } else { y < 0.0 }
        })
        .collect();

    let is_behind = |end: usize| (end % 2 == 1) != is_backwards[end / 2];
    let mut gaps = Vec::new();

    for a in 0..ends.points.len() {
        let Some(from) = ends.points[a] else {
            continue;
        };

        for b in ends.near(ends.cell(from), 1) {
            if a >= b || a / 2 == b / 2 || !(is_reversible || a % 2 != b % 2) {
                continue;
            }

            let length = from.distance_squared(ends.point(b)).sqrt();

            if length <= ends.size {
                let is_open = length > nothing;
                gaps.push(Gap { is_open, is_behind: is_open && (is_behind(a) || is_behind(b)), length, ends: [a, b] });
            }
        }
    }

    gaps.sort_by(|a, b| {
        (a.is_open, a.is_behind)
            .cmp(&(b.is_open, b.is_behind))
            .then(a.length.total_cmp(&b.length))
            .then(a.ends.cmp(&b.ends))
    });

    gaps
}

/// The sides of the lines that could cross a gap.
fn sides_near(lines: &[Path], ends: &Ends, gaps: &[Gap]) -> Vec<Line> {
    /// A longer side, in cells, is not looked at any closer.
    const LONG: i64 = 3;

    let cells: HashSet<Cell> =
        gaps.iter().flat_map(|gap| gap.ends).flat_map(|end| around(ends.cell(ends.point(end)), 1)).collect();

    let is_near = |&(a, b): &Line| {
        let (a, b) = (ends.cell(a), ends.cell(b));
        let (low, high) = ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)));

        (high.0 - low.0).max(high.1 - low.1) > LONG
            || (low.0..=high.0).any(|x| (low.1..=high.1).any(|y| cells.contains(&(x, y))))
    };

    lines.iter().flat_map(|line| line.windows(2).map(|pair| (pair[0], pair[1]))).filter(is_near).collect()
}

/// Whether something lies between two ends: a line, or the join of two others. At the ends themselves it may touch.
fn is_crossed(ends: &Ends, partners: &[Option<usize>], lines: &LineTree, [a, b]: [usize; 2], nothing: f64) -> bool {
    let (from, to) = (ends.point(a), ends.point(b));
    let length = from.distance_squared(to).sqrt();

    if length <= 2.0 * nothing {
        return false;
    }

    let along = [(to.x - from.x) as f64 / length, (to.y - from.y) as f64 / length];

    let moved = |point: Point, by: f64| {
        Point::new((point.x as f64 + by * along[0]) as i64, (point.y as f64 + by * along[1]) as i64)
    };

    let inner = (moved(from, nothing), moved(to, -nothing));

    !lines.crossings(inner).is_empty()
        || ends
            .near(ends.cell(from), 3)
            .any(|end| partners[end].is_some_and(|partner| do_cross(inner, (ends.point(end), ends.point(partner)))))
}

/// Whether two lines have a point in common.
fn do_cross(a: Line, b: Line) -> bool {
    let side = |line: Line, point: Point| {
        let turn = (line.1.x - line.0.x) * (point.y - line.0.y) - (line.1.y - line.0.y) * (point.x - line.0.x);

        turn.signum()
    };

    let (of_b, of_a) = (side(a, b.0) * side(a, b.1), side(b, a.0) * side(b, a.1));

    if of_b > 0 || of_a > 0 {
        return false;
    }

    if of_b != 0 || of_a != 0 {
        return true;
    }

    // Both are on the same straight line, or one of them is a point beside the other.
    if side(a, b.0) != 0 || side(a, b.1) != 0 {
        return false;
    }

    let is_wide = (a.1.x - a.0.x).abs() > (a.1.y - a.0.y).abs();
    let place = |point: Point| if is_wide { point.x } else { point.y };
    let range = |(a, b): Line| (place(a).min(place(b)), place(a).max(place(b)));
    let ((a_low, a_high), (b_low, b_high)) = (range(a), range(b));

    a_low <= b_high && b_low <= a_high
}
