// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Arachne/utils/ExtrusionLine.cpp, Arachne/utils/PolylineStitcher.hpp and
// Arachne/WallToolPaths.cpp.

//! Lines whose width varies: made of their pieces, and without points that are not missed.

use crabslicer_geometry::{Point, Polygon};

use super::outline::{Grid, Limits, height_of, squared};
use super::plane::{closest_on_endless, cross, crossing, distance, minus};
use super::{Junction, Line};

impl Line {
    pub fn points(&self) -> Vec<Point> {
        self.junctions.iter().map(|junction| junction.point).collect()
    }

    pub fn length(&self) -> i64 {
        let along: i64 = self.junctions.windows(2).map(|pair| distance(pair[0].point, pair[1].point)).sum();

        match (self.is_closed, self.junctions.first(), self.junctions.last()) {
            (true, Some(first), Some(last)) => along + distance(last.point, first.point),
            _ => along,
        }
    }

    /// Whether it goes round something solid. Those lines run clockwise.
    pub fn is_contour(&self) -> bool {
        self.is_closed && crabslicer_geometry::signed_area(&self.points()) < 0.0
    }

    pub fn simplify(&mut self, limits: Limits, most_area: i64) {
        let old = &self.junctions;
        let count = old.len();

        if count <= if self.is_closed { 3 } else { 2 } {
            return;
        }

        let mut result = vec![old[0]];
        let mut previous = old[0];
        let mut before = if self.is_closed { old[count - 2] } else { old[0] };
        let mut area = cross(previous.point, old[1].point);

        for index in 1..count - usize::from(!self.is_closed) {
            let current = if index + 1 == count { result[0] } else { old[index] };

            if self.is_closed && result.len() + (count - index) <= 3 {
                result.push(current);
                continue;
            }

            let next = match (index + 2).checked_sub(count) {
                Some(past) if self.is_closed && past < result.len() => result[past],
                _ => old[index + 1],
            };

            // Twice the area between the line and the straight way past the points that are gone.
            let next_area = cross(current.point, next.point);
            area = area.wrapping_add(next_area);

            let side = squared(minus(current.point, previous.point));
            let base = squared(minus(next.point, previous.point));

            if limits.is_tiny(side) || base == 0 {
                continue;
            }

            let height = height_of(area.wrapping_add(cross(next.point, previous.point)), base);

            if limits.is_straight(height, previous.point, current.point, next.point)
                && area_error(previous, current, next) <= most_area
            {
                continue;
            }

            if side < limits.shortest && height <= limits.deviation {
                if squared(minus(current.point, next.point)) <= 4 * limits.shortest {
                    continue;
                }

                // A short piece before a long one goes, and the pieces beside it are made longer.
                let is_far = |a: Point, b: Point| {
                    let between = minus(a, b);

                    between.x.abs().max(between.y.abs()) > limits.shortest || squared(between) > limits.shortest
                };

                let corner = crossing(before.point, previous.point, current.point, next.point).filter(|&corner| {
                    closest_on_endless(corner, previous.point, current.point).1 <= limits.deviation as f64
                        && !is_far(corner, previous.point)
                        && !is_far(corner, current.point)
                });

                if let Some(point) = corner {
                    if result.pop().is_some() {
                        previous = before;
                    }

                    area = next_area;
                    before = previous;
                    previous = Junction { point, ..current };
                    result.push(previous);
                    continue;
                }
            }

            area = next_area;
            before = previous;
            previous = current;
            result.push(current);
        }

        if self.is_closed {
            result[0].point = result[result.len() - 1].point;
        } else {
            result.push(old[count - 1]);
        }

        self.junctions = result;
    }
}

/// How much more or less would be printed with a straight line of an even width from `a` to `c`.
fn area_error(a: Junction, b: Junction, c: Junction) -> i64 {
    let (first, second) = (distance(a.point, b.point), distance(b.point, c.point));
    let difference = (b.width - a.width).abs().max((c.width - b.width).abs());

    if difference <= 1 {
        return difference * first.min(second);
    }

    let (first_width, second_width) = ((a.width + b.width) / 2, (b.width + c.width) / 2);
    let area = first * first_width + second * second_width;
    let width = area / (first + second);

    (area - width * distance(a.point, c.point)).abs()
}

/// Puts the pieces of lines together, unless there is more than `most` between them: first the lines that are open,
/// then those that are closed.
pub fn stitch(pieces: &[Line], most: i64, hundredth: i64) -> Vec<Line> {
    let mut grid = Grid::new(most);

    for (number, piece) in pieces.iter().enumerate() {
        let last = piece.junctions.len() - 1;
        grid.insert(piece.junctions[0].point, (number, true));
        grid.insert(piece.junctions[last].point, (number, false));
    }

    let mut stitcher = Stitcher { pieces, grid, most, snap: hundredth, is_used: vec![false; pieces.len()] };
    let (mut open, mut closed) = (Vec::new(), Vec::new());

    for number in 0..pieces.len() {
        if std::mem::replace(&mut stitcher.is_used[number], true) {
            continue;
        }

        let (mut line, is_closed) = stitcher.extend(&pieces[number]);

        if !is_closed {
            open.push(line);
            continue;
        }

        let (first, last) = (line.junctions[0], line.junctions[line.junctions.len() - 1]);

        if first.point != last.point && last.point.distance_squared(first.point).sqrt() < most as f64 {
            line.junctions.push(first);
        }

        line.is_closed = true;
        closed.push(line);
    }

    open.extend(closed);

    open
}

struct Stitcher<'a> {
    pieces: &'a [Line],

    /// The ends of the pieces, and whether each is the first.
    grid: Grid<(usize, bool)>,
    most: i64,

    /// Ends closer together than this are the same.
    snap: i64,
    is_used: Vec<bool>,
}

impl Stitcher<'_> {
    /// A line from a piece and all that go on from there, and whether it comes back to its start.
    fn extend(&mut self, piece: &Line) -> (Line, bool) {
        let mut line = piece.clone();
        let mut should_close = piece.is_odd;

        for is_reversed in [false, true] {
            if is_reversed {
                line.junctions.reverse();
            }

            let mut length = line.length();

            while let Some(next) = self.next(&line, length, is_reversed, should_close) {
                let Some((number, is_first)) = next else {
                    if is_reversed {
                        line.junctions.reverse();
                    }

                    return (line, true);
                };

                let next = &self.pieces[number];
                let mut junctions = next.junctions.clone();

                if !is_first {
                    junctions.reverse();
                }

                let end = line.junctions[line.junctions.len() - 1].point;
                let is_same = distance(end, junctions[0].point) < self.snap;
                let old_count = line.junctions.len();
                line.junctions.extend(&junctions[usize::from(is_same)..]);

                length += line.junctions[old_count - 1..]
                    .windows(2)
                    .map(|pair| distance(pair[0].point, pair[1].point))
                    .sum::<i64>();

                should_close &= !next.is_odd;
                self.is_used[number] = true;
            }
        }

        // It was turned round to look for more at its start.
        if !piece.is_odd {
            line.junctions.reverse();
        }

        (line, false)
    }

    /// The piece to go on with and whether from its first end, or `Some(None)` to go back to the start.
    fn next(&self, line: &Line, length: i64, is_reversed: bool, should_close: bool) -> Option<Option<(usize, bool)>> {
        let (start, end) = (line.junctions[0].point, line.junctions[line.junctions.len() - 1].point);
        let (mut best, mut least) = (None, i64::MAX);

        for (number, is_first) in self.grid.near(end, self.most) {
            let other = &self.pieces[number];
            let point = other.junctions[if is_first { 0 } else { other.junctions.len() - 1 }].point;
            let mut between = distance(end, point);

            if between > self.most {
                continue;
            }

            let is_start = squared(minus(point, start)) < self.snap * self.snap;

            if is_start {
                // It may still become longer.
                if length + between < 3 * self.most || line.junctions.len() <= 2 {
                    continue;
                }

                between += if should_close { -self.snap } else { self.snap };
            } else if self.is_used[number] {
                continue;
            }

            let would_reverse = !is_first != is_reversed;

            if (would_reverse && !other.is_odd) || other.is_odd != line.is_odd {
                continue;
            }

            if between < least {
                least = between;
                best = Some((!is_start).then_some((number, is_first)));
            }

            if between < self.snap {
                break;
            }
        }

        best
    }
}

/// Takes out open lines in the middle that are shorter than `factor` times their width, or else half of it.
pub fn remove_short(lines: &mut Vec<Line>, factor: Option<f32>) {
    let mut index = 0;

    while let Some(line) = lines.get(index) {
        let width = line.junctions.iter().map(|junction| junction.width).min().unwrap_or(i64::MAX);
        let least = factor.map_or((width / 2) as f32, |factor| width as f32 * factor) as i64;

        if line.is_odd && !line.is_closed && is_shorter(line, least) {
            lines.swap_remove(index);
        } else {
            index += 1;
        }
    }
}

/// With the way back to the start.
fn is_shorter(line: &Line, than: i64) -> bool {
    let Some(mut last) = line.junctions.last() else {
        return true;
    };

    let mut length = 0;

    line.junctions.iter().all(|junction| {
        length += distance(last.point, junction.point);
        last = junction;

        length < than
    })
}

/// Takes out the marks that say where the innermost line ends. Gives the outlines of what lies inside them.
pub fn take_inner_outlines(insets: &mut Vec<Vec<Line>>) -> Vec<Polygon> {
    let mut outlines = Vec::new();

    insets.retain(|lines| {
        let first = lines.iter().rev().find_map(|line| line.junctions.first());
        let is_mark = first.is_some_and(|junction| junction.width == 0);

        if is_mark {
            let closed = lines.iter().filter(|line| !line.is_odd && line.is_closed);
            outlines.extend(closed.map(|line| Polygon::new(line.points())));
        }

        !lines.is_empty() && !is_mark
    });

    outlines
}
