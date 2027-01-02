// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode/PreciseSeam.cpp.

//! Shapes that say where seams go: at one place of each wall that they cross, or only on some parts of it.

use crabslicer_clipper::{ClipError, Operation, cut_paths};
use crabslicer_geometry::{Bounds, Point, Region, Scale};
use crabslicer_mesh::TriangleMesh;
use crabslicer_slicing::{RegionParams, SliceError, SliceParams, SlicingMode, slice_regions};

use crate::seam_paint::{OVERSAMPLED, Wish};

/// Cuts are made in whole units, so they are up to this far beside a line. Squared, in units.
const ROUNDING: f64 = 2.5;

/// Points that are closer than this many units are the same.
const CLOSE: i64 = 1000;

/// What a shape says of the seams where it crosses a wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeamKind {
    /// In the middle of what is inside of it.
    Center,

    /// Where the wall comes in, as one goes around it counter-clockwise.
    Left,

    /// Where it goes out again.
    Right,

    /// Anywhere inside of it, if that can be.
    Wanted,
    Blocked,

    /// As if nobody had said anything, such as in a part of a larger shape.
    Neutral,
}

/// A shape as the layers of a model see it.
#[derive(Clone, Debug, PartialEq)]
pub struct SeamShape {
    pub kind: SeamKind,

    /// What it covers of each layer.
    pub layers: Vec<Vec<Region>>,
}

impl SeamShape {
    /// `heights` and `params` are those that the model is cut with. The mode is not: holes stay open.
    pub fn new(
        kind: SeamKind,
        mesh: &TriangleMesh,
        heights: &[f32],
        params: &SliceParams,
        is_cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, SliceError> {
        let slice = SliceParams { mode: SlicingMode::Regular, normal_below_layer: 0, ..*params };
        let params = RegionParams { slice, closing_radius: 0.0, extra_offset: 0.0, resolution: 0.0 };

        Ok(Self { kind, layers: slice_regions(mesh, heights, &params, is_cancelled)? })
    }

    fn of_layer(&self, layer: usize) -> &[Region] {
        self.layers.get(layer).map_or(&[], Vec::as_slice)
    }
}

/// What shapes say of one wall.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Shaped {
    #[default]
    Nothing,

    /// Its seam goes here.
    Seam(Point),

    /// From the one that counts the least to the one that counts the most.
    Zones(Vec<Zone>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub wish: Wish,

    /// The points of the wall where it begins and ends. None if it is all of it.
    pub ends: Option<[Point; 2]>,
}

/// What the shapes say of a wall, which goes counter-clockwise. It gets a point at each place that matters. Shapes that
/// come first count more.
pub fn shape_wall(
    shapes: &[SeamShape],
    layer: usize,
    wall: &mut Vec<Point>,
    scale: Scale,
) -> Result<Shaped, ClipError> {
    let count = wall.len();

    if count < 3 || (0..count).any(|index| wall[index] == wall[(index + 1) % count]) {
        return Ok(Shaped::Nothing);
    }

    for shape in shapes.iter().filter(|shape| shape.kind.is_strong()) {
        let Inside { pieces, is_everywhere } = Inside::new(wall, shape.of_layer(layer))?;

        // It does not cross a wall that is all inside of it.
        if is_everywhere || pieces.is_empty() {
            continue;
        }

        let mut best: Option<(f64, (Point, usize))> = None;

        for piece in &pieces {
            let length = piece.lengths().sum();
            let target = piece.target(shape.kind);
            let (Point { x, y }, _) = target;

            // The longest. Of several that are as long, the one that is furthest back, and then the one to the left.
            let is_better = best.is_none_or(|(longest, (other, _))| {
                length > longest || length == longest && (y > other.y || y == other.y && x < other.x)
            });

            if is_better {
                best = Some((length, target));
            }
        }

        if let Some((_, (place, line))) = best {
            let index = insert(wall, place, line);
            let seam = wall[index];
            add_beside(wall, index, true);
            add_beside(wall, index, false);

            return Ok(Shaped::Seam(seam));
        }
    }

    let mut zones = Vec::new();
    let mut ends = Vec::new();

    for shape in shapes.iter().rev() {
        let Some(wish) = shape.kind.wish() else { continue };
        let Inside { pieces, is_everywhere } = Inside::new(wall, shape.of_layer(layer))?;

        if is_everywhere {
            zones.push(Zone { wish, ends: None });
            continue;
        }

        for piece in pieces {
            let [from, to] = [piece.points[0], piece.points[piece.points.len() - 1]];
            ends.extend([(zones.len(), 0, piece.begin), (zones.len(), 1, piece.end)]);
            zones.push(Zone { wish, ends: Some([from, to]) });
        }
    }

    if zones.is_empty() {
        return Ok(Shaped::Nothing);
    }

    // The last ones first, so that the numbers of the lines before them stay as they are.
    ends.sort_by(|(_, _, a), (_, _, b)| b.line.cmp(&a.line).then(b.share.total_cmp(&a.share)));

    for (zone, end, spot) in ends {
        if let Some(ends) = &mut zones[zone].ends {
            let index = insert(wall, ends[end], spot.line);
            ends[end] = wall[index];
        }
    }

    for index in (0..wall.len()).rev() {
        let is_end = |end: usize| zones.iter().filter_map(|zone| zone.ends).any(|ends| ends[end] == wall[index]);
        let [is_first, is_last] = [0, 1].map(is_end);

        if is_last {
            add_beside(wall, index, true);
        }

        if is_first {
            add_beside(wall, index, false);
        }
    }

    split_wanted(wall, &zones, scale);

    Ok(Shaped::Zones(zones))
}

/// Puts points into long lines where seams are wanted.
fn split_wanted(wall: &mut Vec<Point>, zones: &[Zone], scale: Scale) {
    let count = wall.len();
    let mut wishes = vec![Wish::Neutral; count];

    for zone in zones {
        let Some(ends) = zone.ends else {
            wishes.fill(zone.wish);
            continue;
        };

        let [first, last] = ends.map(|end| wall.iter().position(|&point| point == end));

        if let (Some(mut index), Some(last)) = (first, last) {
            while index != last {
                wishes[index] = zone.wish;
                index = (index + 1) % count;
            }
        }
    }

    if !wishes.contains(&Wish::Wanted) {
        return;
    }

    let longest = scale.scaled(OVERSAMPLED.into());
    let mut points = Vec::with_capacity(count);

    for (index, &from) in wall.iter().enumerate() {
        points.push(from);
        let along = minus(wall[(index + 1) % count], from);
        let length = length(along);

        if wishes[index] != Wish::Wanted || length <= longest {
            continue;
        }

        let pieces = (length / longest).ceil();
        let step = along.map(|value| value / length * (length / pieces));
        let mut place = [from.x as f64, from.y as f64];

        for _ in 1..pieces as usize {
            place = [place[0] + step[0], place[1] + step[1]];
            points.push(Point::new(place[0] as i64, place[1] as i64));
        }
    }

    *wall = points;
}

impl SeamKind {
    /// Whether it gives one place, which counts more than anything else.
    fn is_strong(self) -> bool {
        self.wish().is_none()
    }

    fn wish(self) -> Option<Wish> {
        match self {
            Self::Center | Self::Left | Self::Right => None,
            Self::Wanted => Some(Wish::Wanted),
            Self::Blocked => Some(Wish::Blocked),
            Self::Neutral => Some(Wish::Neutral),
        }
    }
}

/// A place on a wall: how much of a line is before it. A corner is where the line after it starts.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    line: usize,
    share: f64,
}

/// What is inside of a shape without a gap.
#[derive(Clone, Debug)]
struct Piece {
    points: Vec<Point>,

    /// Which line of the wall is between each two points.
    lines: Vec<usize>,
    begin: Spot,
    end: Spot,
}

impl Piece {
    fn lengths(&self) -> impl Iterator<Item = f64> {
        self.points.windows(2).map(|pair| length(minus(pair[1], pair[0])))
    }

    /// Where the seam goes, and on which line that is.
    fn target(&self, kind: SeamKind) -> (Point, usize) {
        let last = (self.points[self.points.len() - 1], self.end.line);

        match kind {
            SeamKind::Left => return (self.points[0], self.begin.line),
            SeamKind::Center => (),
            _ => return last,
        }

        let mut left = self.lengths().sum::<f64>() * 0.5;

        for (index, length) in self.lengths().enumerate() {
            if left <= length && length > 0.0 {
                let from = self.points[index];
                let along = minus(self.points[index + 1], from).map(|value| (left / length * value) as i64);

                return (Point::new(from.x + along[0], from.y + along[1]), self.lines[index]);
            }

            left -= length;
        }

        last
    }
}

/// The parts of a wall that are inside of a shape.
struct Inside {
    pieces: Vec<Piece>,

    /// As good as all of it.
    is_everywhere: bool,
}

impl Inside {
    fn new(wall: &[Point], regions: &[Region]) -> Result<Self, ClipError> {
        let count = wall.len();
        let bounds = Bounds::of(wall.iter().copied());

        let overlaps = |region: &&Region| {
            let (Some(a), Some(b)) = (bounds, Bounds::of(region.outline.points.iter().copied())) else { return false };

            a.max.x >= b.min.x && a.min.x <= b.max.x && a.max.y >= b.min.y && a.min.y <= b.max.y
        };

        // As an open line, so that corners that touch stay apart.
        let mut line = wall.to_vec();
        line.push(wall[0]);
        let mut intervals = Vec::new();

        for region in regions.iter().filter(overlaps) {
            for cut in cut_paths(Operation::Intersection, [&line[..]], region.polygons())? {
                // What cannot be found again on the wall is left out.
                if cut.len() >= 2
                    && let Some(found) = find(&cut, wall)
                {
                    intervals.extend(found);
                }
            }
        }

        intervals.sort_by(|a, b| a.line.cmp(&b.line).then(a.begin.total_cmp(&b.begin)).then(a.end.total_cmp(&b.end)));

        let mut merged: Vec<Interval> = Vec::new();

        for interval in intervals {
            match merged.last_mut() {
                Some(last)
                    if last.line == interval.line && (interval.begin <= last.end || interval.first == last.last) =>
                {
                    if interval.end > last.end {
                        last.end = interval.end;
                        last.last = interval.last;
                    }
                }
                _ => merged.push(interval),
            }
        }

        let spot = |line: usize, share: f64| {
            if share == 1.0 { Spot { line: (line + 1) % count, share: 0.0 } } else { Spot { line, share } }
        };

        let mut pieces: Vec<Piece> = Vec::new();

        for interval in &merged {
            let [begin, end] = [interval.begin, interval.end].map(|share| spot(interval.line, share));

            match pieces.last_mut() {
                Some(piece) if piece.end == begin => {
                    piece.points.push(interval.last);
                    piece.lines.push(interval.line);
                    piece.end = end;
                }
                _ => {
                    let points = vec![interval.first, interval.last];
                    pieces.push(Piece { points, lines: vec![interval.line], begin, end });
                }
            }
        }

        // Where the wall starts says nothing.
        if let [first, .., last] = &mut pieces[..]
            && last.end == first.begin
        {
            last.points.extend_from_slice(&first.points[1..]);
            last.lines.append(&mut first.lines);
            last.end = first.end;
            pieces.swap_remove(0);
        }

        let is_whole =
            |(index, interval): (usize, &Interval)| (interval.line, interval.begin, interval.end) == (index, 0.0, 1.0);

        let is_everywhere = merged.len() == count && merged.iter().enumerate().all(is_whole)
            || matches!(&pieces[..], [piece] if is_nearly_all(piece, wall));

        Ok(Self { pieces, is_everywhere })
    }
}

/// Whether what is left out is only from rounding, where a shape touches the wall.
fn is_nearly_all(piece: &Piece, wall: &[Point]) -> bool {
    const LIMIT: f64 = CLOSE as f64;

    let count = wall.len();
    let (first, last) = (piece.points[0], piece.points[piece.points.len() - 1]);

    if squared(minus(first, last)) >= 4.0 * LIMIT * LIMIT {
        return false;
    }

    let (from, to) = (piece.end, piece.begin);
    let corner = wall[to.line];

    if (from.line + 1) % count == to.line && is_close(last, corner) && is_close(first, corner) {
        return true;
    }

    let length = |line: usize| length(minus(wall[(line + 1) % count], wall[line]));

    if from.line == to.line && from.share <= to.share {
        return (to.share - from.share) * length(from.line) < LIMIT;
    }

    let mut gap = (1.0 - from.share) * length(from.line);
    let mut line = (from.line + 1) % count;

    while gap < LIMIT && line != to.line {
        gap += length(line);
        line = (line + 1) % count;
    }

    gap + to.share * length(to.line) < LIMIT
}

/// A part of one line of a wall.
#[derive(Clone, Copy, Debug)]
struct Interval {
    line: usize,
    begin: f64,
    end: f64,
    first: Point,
    last: Point,
}

impl Interval {
    /// None if the points are not both on the line.
    fn new(from: Point, to: Point, line: usize, wall: &[Point]) -> Option<Self> {
        let [a, b] = [wall[line], wall[(line + 1) % wall.len()]];
        let (from_share, to_share) = (share_on(from, a, b)?, share_on(to, a, b)?);

        if from_share == to_share {
            return None;
        }

        let (begin, end, first, last) =
            if from_share > to_share { (to_share, from_share, to, from) } else { (from_share, to_share, from, to) };

        Some(Self {
            line,
            begin,
            end,
            first: if begin == 0.0 { a } else { first },
            last: if end == 1.0 { b } else { last },
        })
    }
}

fn share_on(point: Point, a: Point, b: Point) -> Option<f64> {
    if point == a {
        return Some(0.0);
    }

    if point == b {
        return Some(1.0);
    }

    let (along, to) = (minus(b, a), minus(point, a));
    let length = squared(along);

    if length == 0.0 {
        return None;
    }

    let share = (dot(to, along) / length).clamp(0.0, 1.0);
    let beside = [to[0] - share * along[0], to[1] - share * along[1]];

    (squared(beside) <= ROUNDING).then_some(share)
}

/// Which lines of the wall a part that was cut out of it is on. None if that is not clear.
fn find(cut: &[Point], wall: &[Point]) -> Option<Vec<Interval>> {
    if let Some(found) = bind(cut, wall) {
        return Some(found);
    }

    if let Some(snapped) = snap(cut, wall) {
        if snapped.len() < 2 {
            return Some(Vec::new());
        }

        if let Some(found) = bind(&snapped, wall) {
            return Some(found);
        }
    }

    // It only touches the wall.
    let length: f64 = cut.windows(2).map(|pair| length(minus(pair[1], pair[0]))).sum();

    (length < CLOSE as f64).then(Vec::new)
}

fn bind(cut: &[Point], wall: &[Point]) -> Option<Vec<Interval>> {
    bind_corners(cut, wall).or_else(|| bind_lines(cut, wall))
}

/// By the corners of the wall that are in it.
fn bind_corners(cut: &[Point], wall: &[Point]) -> Option<Vec<Interval>> {
    let (size, count) = (cut.len(), wall.len());

    if size < 3 || size > count + 2 {
        return None;
    }

    for start in (0..count).filter(|&start| cut[1] == wall[start]) {
        for is_forward in [true, false] {
            let corner = |index: usize| {
                let steps = (index - 1) % count;

                if is_forward { (start + steps) % count } else { (start + count - steps) % count }
            };

            if (2..size - 1).any(|index| cut[index] != wall[corner(index)]) {
                continue;
            }

            let before = |corner: usize| (corner + count - 1) % count;
            let last = corner(size - 2);
            let (first_line, last_line) = if is_forward { (before(start), last) } else { (start, before(last)) };
            let first = Interval::new(cut[0], cut[1], first_line, wall);
            let end = Interval::new(cut[size - 2], cut[size - 1], last_line, wall);
            let (Some(first), Some(end)) = (first, end) else { continue };
            let mut found = vec![first];

            for index in 2..size - 1 {
                let line = corner(if is_forward { index - 1 } else { index });
                let [a, b] = [wall[line], wall[(line + 1) % count]];
                found.push(Interval { line, begin: 0.0, end: 1.0, first: a, last: b });
            }

            found.push(end);

            return Some(found);
        }
    }

    None
}

/// By the first line that it is on, and then by those that follow.
fn bind_lines(cut: &[Point], wall: &[Point]) -> Option<Vec<Interval>> {
    let count = wall.len();
    let mut found: Vec<Interval> = Vec::new();
    let mut is_forward = true;

    for pair in cut.windows(2).filter(|pair| pair[0] != pair[1]) {
        let (from, to) = (pair[0], pair[1]);

        let runs_forward = |interval: &Interval| {
            dot(minus(to, from), minus(wall[(interval.line + 1) % count], wall[interval.line])) > 0.0
        };

        let Some(last) = found.last() else {
            let first = (0..count).find_map(|line| Interval::new(from, to, line, wall))?;
            is_forward = runs_forward(&first);
            found.push(first);
            continue;
        };

        let on = |line: usize| Interval::new(from, to, line, wall).filter(|found| runs_forward(found) == is_forward);
        let end = if is_forward { last.end } else { last.begin };

        let next = match on(last.line) {
            Some(mut next) => {
                *(if is_forward { &mut next.begin } else { &mut next.end }) = end;

                Some(next)
            }
            None => {
                let corner = if is_forward { (last.line + 1) % count } else { last.line };
                let is_at_corner = end == if is_forward { 1.0 } else { 0.0 } && from == wall[corner];

                is_at_corner.then(|| on(if is_forward { corner } else { (last.line + count - 1) % count })).flatten()
            }
        };

        found.push(next?);
    }

    (!found.is_empty()).then_some(found)
}

/// An end can be a little beside a corner, and so on neither of its lines. This puts it on the corner. None if there is
/// nothing to do.
fn snap(cut: &[Point], wall: &[Point]) -> Option<Vec<Point>> {
    let count = wall.len();

    let target = |end: Point, neighbor: Point| {
        if end == neighbor || wall.contains(&end) || !wall.contains(&neighbor) {
            return None;
        }

        if is_close(end, neighbor) {
            return Some(neighbor);
        }

        let corners = (0..count).filter(|&index| wall[index] == neighbor);
        let beside = corners.flat_map(|index| [wall[(index + count - 1) % count], wall[(index + 1) % count]]);
        let mut close = beside.filter(|&corner| is_close(end, corner));
        let first = close.next()?;

        close.all(|corner| corner == first).then_some(first)
    };

    let mut snapped = cut.to_vec();
    let mut is_changed = false;

    if let [first, second, ..] = snapped[..]
        && let Some(target) = target(first, second)
    {
        if target == second {
            snapped.remove(0);
        } else {
            snapped[0] = target;
        }

        is_changed = true;
    }

    if let [.., second, last] = snapped[..]
        && let Some(target) = target(last, second)
    {
        snapped.pop();

        if target != second {
            snapped.push(target);
        }

        is_changed = true;
    }

    is_changed.then_some(snapped)
}

/// Puts a point into a line of a wall, unless a corner is as good. Gives its number.
fn insert(wall: &mut Vec<Point>, place: Point, line: usize) -> usize {
    let next = (line + 1) % wall.len();

    if let Some(corner) = [line, next].into_iter().find(|&corner| is_close(place, wall[corner])) {
        return corner;
    }

    // At the end and not at the start, so that the other numbers stay as they are.
    wall.insert(line + 1, place);

    line + 1
}

/// Puts a point right after or before another one, so that what is said of that one ends there.
fn add_beside(wall: &mut Vec<Point>, index: usize, is_after: bool) {
    let count = wall.len();
    let line = if is_after { index } else { (index + count - 1) % count };
    let (from, to) = (wall[line], wall[(line + 1) % count]);
    let along = minus(to, from);
    let length = length(along);

    if length < 2.0 * CLOSE as f64 {
        return;
    }

    let [x, y] = along.map(|value| (CLOSE as f64 * (value / length)) as i64);
    let place = if is_after { Point::new(from.x + x, from.y + y) } else { Point::new(to.x - x, to.y - y) };
    wall.insert(line + 1, place);
}

fn is_close(a: Point, b: Point) -> bool {
    squared(minus(a, b)) < (CLOSE * CLOSE) as f64
}

fn minus(a: Point, b: Point) -> [f64; 2] {
    [(a.x - b.x) as f64, (a.y - b.y) as f64]
}

fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn squared(vector: [f64; 2]) -> f64 {
    dot(vector, vector)
}

fn length(vector: [f64; 2]) -> f64 {
    squared(vector).sqrt()
}

/// From OrcaSlicer's two files with the name test_precise_seam.cpp.
#[cfg(test)]
mod tests {
    use crabslicer_geometry::Polygon;

    use super::*;

    const STRONG: [SeamKind; 3] = [SeamKind::Left, SeamKind::Center, SeamKind::Right];
    const SQUARE: [f64; 4] = [0.0, 0.0, 20.0, 20.0];
    const AROUND: [f64; 4] = [-2.0, -2.0, 22.0, 22.0];

    fn mm(x: f64, y: f64) -> Point {
        let [x, y] = [x, y].map(|value| Scale::default().scaled(value).round() as i64);

        Point::new(x, y)
    }

    fn corners([x0, y0, x1, y1]: [f64; 4]) -> Vec<Point> {
        vec![mm(x0, y0), mm(x1, y0), mm(x1, y1), mm(x0, y1)]
    }

    fn region(outline: Vec<Point>, holes: &[Vec<Point>]) -> Region {
        let hole = |hole: &Vec<Point>| Polygon { points: hole.iter().rev().copied().collect() };

        Region { outline: Polygon { points: outline }, holes: holes.iter().map(hole).collect() }
    }

    fn shape(kind: SeamKind, boxes: &[[f64; 4]]) -> SeamShape {
        SeamShape { kind, layers: vec![boxes.iter().map(|&sides| region(corners(sides), &[])).collect()] }
    }

    /// One with a hole, and another box beside it.
    fn with_hole(kind: SeamKind) -> SeamShape {
        let holed = region(corners([1.0, -3.0, 10.0, 3.0]), &[corners([4.0, -1.0, 7.0, 1.0])]);

        SeamShape { kind, layers: vec![vec![holed, region(corners([14.0, -3.0, 18.0, 3.0]), &[])]] }
    }

    fn shaped(shapes: &[SeamShape], wall: &mut Vec<Point>) -> Shaped {
        shape_wall(shapes, 0, wall, Scale::default()).unwrap()
    }

    /// Where the seam of a square wall goes.
    fn seam(shapes: &[SeamShape]) -> Shaped {
        shaped(shapes, &mut corners(SQUARE))
    }

    /// What is said of each point of a wall, after what was said before.
    fn wishes(wall: &[Point], shaped: &Shaped, before: impl Fn(Point) -> Wish) -> Vec<Wish> {
        let Shaped::Zones(zones) = shaped else { panic!("there are no zones") };
        let mut wishes: Vec<Wish> = wall.iter().map(|&point| before(point)).collect();

        for zone in zones {
            let Some(ends) = zone.ends else {
                wishes.fill(zone.wish);
                continue;
            };

            let [mut index, last] = ends.map(|end| wall.iter().position(|&point| point == end).unwrap());
            wishes[last] = zone.wish;

            while index != last {
                wishes[index] = zone.wish;
                index = (index + 1) % wall.len();
            }
        }

        wishes
    }

    #[test]
    fn a_seam_is_where_its_kind_says() {
        let row = [0.0, 2.0, 4.0, 8.0, 20.0].map(|x| mm(x, 0.0));

        for (kind, x) in STRONG.into_iter().zip([1.0, 7.0, 13.0]) {
            let mut wall = [&row[..], &[mm(20.0, 20.0), mm(0.0, 20.0)]].concat();
            let found = shaped(&[shape(kind, &[[1.0, -2.0, 13.0, 2.0]])], &mut wall);

            assert_eq!(found, Shaped::Seam(mm(x, 0.0)));
            assert!(wall.contains(&mm(x - 0.001, 0.0)) && wall.contains(&mm(x + 0.001, 0.0)));
        }
    }

    #[test]
    fn the_middle_may_be_a_corner_or_on_the_last_line() {
        let middle = |sides| seam(&[shape(SeamKind::Center, &[sides])]);

        assert_eq!(middle([-2.0, -2.0, 4.0, 4.0]), Shaped::Seam(mm(0.0, 0.0)));
        assert_eq!(middle([-2.0, 3.0, 2.0, 9.0]), Shaped::Seam(mm(0.0, 6.0)));
    }

    #[test]
    fn the_longest_part_of_a_wall_has_the_seam() {
        // The corner is 8 mm long, if one goes around it.
        for (kind, place) in STRONG.into_iter().zip([mm(0.0, 4.0), mm(0.0, 0.0), mm(4.0, 0.0)]) {
            let mut boxes = [[10.0, -2.0, 16.0, 2.0], [-2.0, -2.0, 4.0, 4.0]];

            assert_eq!(seam(&[shape(kind, &boxes)]), Shaped::Seam(place));

            boxes.reverse();

            assert_eq!(seam(&[shape(kind, &boxes)]), Shaped::Seam(place));
        }

        assert_eq!(seam(&[with_hole(SeamKind::Center)]), Shaped::Seam(mm(16.0, 0.0)));
    }

    #[test]
    fn of_two_that_are_as_long_the_one_at_the_back_has_the_seam() {
        let boxes = [[10.0, 18.0, 16.0, 22.0], [-2.0, 17.0, 3.0, 22.0]];

        for (kind, place) in STRONG.into_iter().zip([mm(3.0, 20.0), mm(0.0, 20.0), mm(10.0, 20.0)]) {
            assert_eq!(seam(&[shape(kind, &boxes)]), Shaped::Seam(place));
        }

        // A single box that goes through to the other side, and two at the same side.
        assert_eq!(seam(&[shape(SeamKind::Center, &[[8.0, -2.0, 12.0, 22.0]])]), Shaped::Seam(mm(10.0, 20.0)));

        let beside = [[12.0, -2.0, 16.0, 2.0], [2.0, -2.0, 6.0, 2.0]];

        assert_eq!(seam(&[shape(SeamKind::Center, &beside)]), Shaped::Seam(mm(4.0, 0.0)));
    }

    #[test]
    fn a_unit_makes_the_longer_one() {
        for (extra, x) in [(0, 2.0), (1, 12.0)] {
            let mut shape = shape(SeamKind::Left, &[[2.0, -2.0, 6.0, 2.0], [12.0, -2.0, 16.0, 2.0]]);
            shape.layers[0][1].outline.points[1].x += extra;
            shape.layers[0][1].outline.points[2].x += extra;

            assert_eq!(seam(&[shape]), Shaped::Seam(mm(x, 0.0)));
        }
    }

    #[test]
    fn the_first_shape_counts_if_it_crosses_the_wall() {
        let short = || shape(SeamKind::Center, &[[2.0, -2.0, 4.0, 2.0]]);
        let long = shape(SeamKind::Center, &[[1.0, 18.0, 19.0, 22.0]]);

        assert_eq!(seam(&[short(), long]), Shaped::Seam(mm(3.0, 0.0)));

        for other in [AROUND, [30.0, 30.0, 40.0, 40.0]] {
            assert_eq!(seam(&[shape(SeamKind::Center, &[other]), short()]), Shaped::Seam(mm(3.0, 0.0)));
        }

        // Others count less, wherever they are in the list.
        assert_eq!(seam(&[shape(SeamKind::Blocked, &[AROUND]), short()]), Shaped::Seam(mm(3.0, 0.0)));
    }

    #[test]
    fn zones_are_all_parts_of_a_wall_that_are_inside() {
        let mut wall = corners(SQUARE);
        let found = shaped(&[with_hole(SeamKind::Blocked)], &mut wall);
        let Shaped::Zones(zones) = &found else { panic!("there are no zones") };
        let ends: Vec<_> = zones.iter().map(|zone| zone.ends.unwrap()).collect();

        let parts = [[1.0, 4.0], [7.0, 10.0], [14.0, 18.0]];

        assert_eq!(ends, parts.map(|part| part.map(|x| mm(x, 0.0))));

        for (point, wish) in wall.iter().zip(wishes(&wall, &found, |_| Wish::Neutral)) {
            let is_inside =
                point.y == 0 && parts.iter().any(|[from, to]| (mm(*from, 0.0).x..=mm(*to, 0.0).x).contains(&point.x));

            assert_eq!(wish == Wish::Blocked, is_inside, "{point:?}");
        }
    }

    #[test]
    fn a_zone_may_be_on_the_last_line() {
        let mut wall = corners(SQUARE);
        let found = shaped(&[shape(SeamKind::Blocked, &[[-2.0, 3.0, 2.0, 9.0]])], &mut wall);

        for (point, wish) in wall.iter().zip(wishes(&wall, &found, |_| Wish::Neutral)) {
            let is_inside = point.x == 0 && (mm(0.0, 3.0).y..=mm(0.0, 9.0).y).contains(&point.y);

            assert_eq!(wish == Wish::Blocked, is_inside, "{point:?}");
        }
    }

    #[test]
    fn zones_that_meet_have_points_on_both_sides() {
        let mut wall = corners(SQUARE);

        let shapes =
            [shape(SeamKind::Neutral, &[[6.0, -2.0, 10.0, 2.0]]), shape(SeamKind::Blocked, &[[2.0, -2.0, 6.0, 2.0]])];

        shaped(&shapes, &mut wall);

        assert!(wall.contains(&mm(5.999, 0.0)) && wall.contains(&mm(6.001, 0.0)));
    }

    #[test]
    fn the_first_zone_goes_over_those_after_it() {
        for (kind, over) in [(SeamKind::Blocked, Wish::Blocked), (SeamKind::Neutral, Wish::Neutral)] {
            let mut wall = corners(SQUARE);

            let shapes =
                [shape(kind, &[[10.0, -2.0, 14.0, 22.0]]), shape(SeamKind::Wanted, &[[8.0, -2.0, 12.0, 22.0]])];

            let found = shaped(&shapes, &mut wall);
            let mut counts = [0; 2];

            for (point, wish) in wall.iter().zip(wishes(&wall, &found, |_| Wish::Neutral)) {
                let is_crossed = point.y == 0 || point.y == mm(0.0, 20.0).y;
                let is_in = |from: f64, to: f64| is_crossed && (mm(from, 0.0).x..=mm(to, 0.0).x).contains(&point.x);

                let expected = if is_in(10.0, 14.0) {
                    over
                } else if is_in(8.0, 12.0) {
                    Wish::Wanted
                } else {
                    Wish::Neutral
                };

                assert_eq!(wish, expected, "{point:?}");

                counts[usize::from(point.y > 0)] += usize::from(wish == Wish::Wanted);
            }

            // Both sides have more than the ends to choose from.
            assert!(counts.iter().all(|&count| count > 2), "{counts:?}");
        }
    }

    #[test]
    fn a_wall_that_is_all_inside_is_one_zone() {
        let expected =
            [(SeamKind::Wanted, Wish::Wanted), (SeamKind::Blocked, Wish::Blocked), (SeamKind::Neutral, Wish::Neutral)];

        // A hole that only touches the wall leaves no gap.
        let touching = vec![mm(10.0, 0.0), mm(12.0, 2.0), mm(10.0, 4.0), mm(8.0, 2.0)];

        for holes in [vec![], vec![touching]] {
            let around = |kind| SeamShape { kind, layers: vec![vec![region(corners(AROUND), &holes)]] };

            for kind in STRONG {
                assert_eq!(seam(&[around(kind)]), Shaped::Nothing);
            }

            for (kind, wish) in expected {
                let mut wall = corners(SQUARE);
                let found = shaped(&[around(kind)], &mut wall);

                assert_eq!(found, Shaped::Zones(vec![Zone { wish, ends: None }]));

                // Whatever was painted.
                let painted = |point: Point| if point.x == 0 { Wish::Wanted } else { Wish::Blocked };

                assert!(wishes(&wall, &found, painted).iter().all(|&own| own == wish));

                if wish == Wish::Wanted {
                    assert!(wall.len() >= 400);
                } else {
                    assert_eq!(wall, corners(SQUARE));
                }
            }
        }
    }

    #[test]
    fn what_does_not_cross_a_wall_says_nothing_of_it() {
        for sides in [[2.0, 2.0, 4.0, 4.0], [30.0, 30.0, 40.0, 40.0], [20.0, 20.0, 25.0, 25.0]] {
            for kind in [SeamKind::Center, SeamKind::Wanted] {
                let mut wall = corners(SQUARE);

                assert_eq!(shaped(&[shape(kind, &[sides])], &mut wall), Shaped::Nothing);
                assert_eq!(wall, corners(SQUARE));
            }
        }

        // Nor does one that is not in this layer.
        assert_eq!(seam(&[SeamShape { kind: SeamKind::Center, layers: Vec::new() }]), Shaped::Nothing);
    }

    #[test]
    fn a_gap_of_one_unit_is_one() {
        let corners = |[x0, y0, x1, y1]: [i64; 4]| {
            [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|[x, y]| Point::new(x, y)).to_vec()
        };

        let regions = [[3, -2, 8, 2], [9, -2, 14, 2]].map(|sides| region(corners(sides), &[]));
        let inside = Inside::new(&corners([0, 0, 20, 20]), &regions).unwrap();
        let ends: Vec<_> = inside.pieces.iter().map(|piece| [piece.points[0], *piece.points.last().unwrap()]).collect();

        assert_eq!(ends, [[3, 8], [9, 14]].map(|part| part.map(|x| Point::new(x, 0))));
    }
}
