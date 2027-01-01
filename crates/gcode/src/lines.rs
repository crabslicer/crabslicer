// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ExtrusionEntity.cpp (ExtrusionLoop), Polyline.cpp and Point.cpp.

//! Lines as they are printed, and rings of them that can be opened anywhere.

use crabslicer_geometry::{Point, Scale, path_length};
use crabslicer_toolpaths::{FillKind, Flow, LoopKind, WallKind, WallLoop};

/// What a line is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    InnerWall,
    OuterWall,
    OverhangWall,
    Sparse,
    Solid,
    Top,
    Bottom,
    Bridge,
    InternalBridge,
    Skirt,
    Brim,
}

impl Role {
    pub fn is_wall(self) -> bool {
        matches!(self, Role::InnerWall | Role::OuterWall | Role::OverhangWall)
    }

    pub fn is_bridge(self) -> bool {
        matches!(self, Role::OverhangWall | Role::Bridge | Role::InternalBridge)
    }

    /// Programs that show G-code know the kinds of lines by these names.
    pub fn name(self) -> &'static str {
        match self {
            Role::InnerWall => "Inner wall",
            Role::OuterWall => "Outer wall",
            Role::OverhangWall => "Overhang wall",
            Role::Sparse => "Sparse infill",
            Role::Solid => "Internal solid infill",
            Role::Top => "Top surface",
            Role::Bottom => "Bottom surface",
            Role::Bridge => "Bridge",
            Role::InternalBridge => "Internal Bridge",
            Role::Skirt => "Skirt",
            Role::Brim => "Brim",
        }
    }
}

impl From<WallKind> for Role {
    fn from(kind: WallKind) -> Self {
        match kind {
            WallKind::Outer => Role::OuterWall,
            WallKind::Inner => Role::InnerWall,
            WallKind::Overhang => Role::OverhangWall,
        }
    }
}

impl From<FillKind> for Role {
    fn from(kind: FillKind) -> Self {
        match kind {
            FillKind::Sparse => Role::Sparse,
            FillKind::Solid => Role::Solid,
            FillKind::Top => Role::Top,
            FillKind::Bottom => Role::Bottom,
            FillKind::Bridge => Role::Bridge,
            FillKind::InternalBridge => Role::InternalBridge,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub role: Role,
    pub points: Vec<Point>,

    /// In millimetres.
    pub width: f32,
    pub height: f32,

    /// In mm³ for each millimetre.
    pub volume: f64,
}

impl Line {
    pub fn new(role: Role, points: Vec<Point>, flow: &Flow) -> Self {
        Self { role, points, width: flow.width(), height: flow.height(), volume: flow.area() }
    }

    fn with(&self, points: Vec<Point>) -> Self {
        Self { points, ..*self }
    }
}

/// Lines from end to end, and the last back to the first if it is closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Loop {
    pub lines: Vec<Line>,
    pub is_closed: bool,
    pub is_hole: bool,

    /// Whether no other wall is outside of it, as of a wall that hangs over all around too.
    pub is_outermost: bool,
}

/// A place on a loop: on which line, on which of its segments, and where.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub line: usize,
    pub segment: usize,
    pub point: Point,
}

/// In millimetres. Closer to a point of the loop than this, that point is taken.
const SNAP: f64 = 0.001;

impl Loop {
    pub fn new(wall: &WallLoop) -> Self {
        let lines = wall.paths.iter().map(|path| Line::new(path.kind.into(), path.points.clone(), &path.flow));

        Self {
            lines: lines.collect(),
            is_closed: wall.kind != LoopKind::Open,
            is_hole: wall.kind == LoopKind::Hole,
            is_outermost: wall.depth == 0,
        }
    }

    pub fn length(&self) -> f64 {
        self.lines.iter().map(|line| path_length(&line.points)).sum()
    }

    /// Opens the loop at the point of it closest to `point`, if that is less than `reach` units away.
    pub fn open_at_point(&mut self, point: Point, reach: f64) -> bool {
        let closest = |points: &[Point]| {
            let mut best = (None, f64::MAX);

            for (index, other) in points.iter().enumerate() {
                let distance = other.distance_squared(point);

                if distance < best.1 {
                    best = (Some(index), distance);
                }
            }

            best.0.filter(|_| best.1 < reach * reach)
        };

        let lines = &mut self.lines;
        let found = lines.iter().enumerate().find_map(|(line, Line { points, .. })| Some((line, closest(points)?)));

        let Some((number, index)) = found else {
            return false;
        };

        let (before, after) = split_at_index(&lines[number].points, index);

        if lines.len() == 1 {
            if before.len() > 1 && after.len() > 1 {
                lines[0].points = joined(after, before);
            }

            return true;
        }

        let [before, after] = [before, after].map(|points| lines[number].with(points));
        let rest = lines[number + 1..].iter().chain(&lines[..number]).cloned();

        *lines = std::iter::once(after).chain(rest).chain([before]).filter(|line| line.points.len() > 1).collect();

        // The rest always counts, however short.
        true
    }

    /// The place on the loop closest to `point`: not on an overhang if `avoids_overhangs` and there is another.
    pub fn closest(&self, point: Point, avoids_overhangs: bool) -> Place {
        let nothing = Place { line: 0, segment: 0, point: Point::default() };
        let mut best = (nothing, f64::MAX);
        let mut best_supported = (nothing, f64::MAX);

        for (number, line) in self.lines.iter().enumerate() {
            let (segment, foot) = closest_on_path(&line.points, point);
            let distance = foot.distance_squared(point);
            let place = Place { line: number, segment, point: foot };

            if distance < best.1 {
                best = (place, distance);
            }

            if !line.role.is_bridge() && distance < best_supported.1 {
                best_supported = (place, distance);
            }
        }

        if avoids_overhangs && best_supported.1 < f64::MAX { best_supported.0 } else { best.0 }
    }

    /// Opens the loop at the place closest to `point`.
    pub fn open_near(&mut self, point: Point, avoids_overhangs: bool, scale: Scale) {
        if self.lines.is_empty() {
            return;
        }

        let reach = scale.scaled(SNAP);
        let Place { line: number, segment, point: mut place } = self.closest(point, avoids_overhangs);
        let points = &self.lines[number].points;
        let ends = [points[segment], points[segment + 1]].map(|end| (end, point.distance_squared(end)));
        let nearer = if ends[0].1 < ends[1].1 { ends[0] } else { ends[1] };

        if nearer.1 < reach * reach {
            place = nearer.0;
        }

        let (before, after) = split_at_point(points, place);
        let is_line = |points: &[Point]| points.len() > 1;

        if self.lines.len() == 1 {
            self.lines[0].points = match (is_line(&before), is_line(&after)) {
                (false, _) => after,
                (_, false) => before,
                _ => joined(after, before),
            };
        } else {
            let line = self.lines.remove(number);
            let parts = [before, after].into_iter().filter(|points| is_line(points)).map(|points| line.with(points));
            self.lines.splice(number..number, parts);
        }

        self.open_at_point(place, reach);
    }

    /// The lines without the last `length` units.
    pub fn shortened(&self, mut length: f64) -> Vec<Line> {
        let mut lines = self.lines.clone();

        while length > 0.0
            && let Some(last) = lines.last_mut()
        {
            let whole = path_length(&last.points);

            if whole > length {
                shorten(&mut last.points, length);
                break;
            }

            lines.pop();
            length -= whole;
        }

        lines
    }
}

/// Both parts have the point at `index`.
fn split_at_index(points: &[Point], index: usize) -> (Vec<Point>, Vec<Point>) {
    (points[..=index].to_vec(), points[index..].to_vec())
}

/// Splits at `point`, which is on the path but for rounding. Both parts have it.
fn split_at_point(points: &[Point], point: Point) -> (Vec<Point>, Vec<Point>) {
    let index_of = |point: Point| points.iter().position(|&other| other == point);

    if let Some(index) = index_of(point) {
        return split_at_index(points, index);
    }

    let mut best = (points[0], 0, points[0].distance_squared(point).sqrt());

    for (index, pair) in points.windows(2).enumerate() {
        let foot = closest_on_segment(point, pair[0], pair[1]);
        let distance = foot.distance_squared(point).sqrt();

        if distance < best.2 {
            best = (foot, index, distance);
        }
    }

    let (mut before, mut after) = match index_of(best.0) {
        Some(index) => split_at_index(points, index),
        None => (points[..=best.1].to_vec(), points[best.1 + 1..].to_vec()),
    };

    before.push(point);
    after.insert(0, point);

    (before, after)
}

fn joined(mut first: Vec<Point>, second: Vec<Point>) -> Vec<Point> {
    let is_same = first.last() == second.first();
    first.extend(second.into_iter().skip(is_same.into()));

    first
}

/// The segment closest to `point`, and where on it.
fn closest_on_path(points: &[Point], point: Point) -> (usize, Point) {
    let mut best = (0, Point::default(), f64::MAX);

    for (index, pair) in points.windows(2).enumerate() {
        let foot = closest_on_segment(point, pair[0], pair[1]);
        let distance = foot.distance_squared(point);

        if distance < best.2 {
            best = (index, foot, distance);
        }
    }

    (best.0, best.1)
}

fn closest_on_segment(point: Point, a: Point, b: Point) -> Point {
    if a == b {
        return a;
    }

    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let share = ((b.x - point.x) as f64 * dx + (b.y - point.y) as f64 * dy) / (dx * dx + dy * dy);

    if (0.0..=1.0).contains(&share) {
        let between = |a: i64, b: i64| (share * a as f64 + (1.0 - share) * b as f64) as i64;

        return Point::new(between(a.x, b.x), between(a.y, b.y));
    }

    if a.distance_squared(point) < b.distance_squared(point) { a } else { b }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn line(role: Role, points: &[(i64, i64)]) -> Line {
        let flow = Flow::new(0.45, 0.2).unwrap();
        Line::new(role, points.iter().map(|&(x, y)| Point::new(x, y)).collect(), &flow)
    }

    fn square() -> Loop {
        let corners = [(0, 0), (10_000, 0), (10_000, 10_000), (0, 10_000), (0, 0)];

        Loop { lines: vec![line(Role::OuterWall, &corners)], is_closed: true, is_hole: false, is_outermost: true }
    }

    fn ends(ring: &Loop) -> (Point, Point) {
        (ring.lines[0].points[0], *ring.lines.last().unwrap().points.last().unwrap())
    }

    #[test]
    fn opens_at_a_corner_or_beside_one() {
        let mut ring = square();

        assert!(ring.open_at_point(Point::new(10_100, 9_900), 1_000.0));
        assert_eq!(ends(&ring), (Point::new(10_000, 10_000), Point::new(10_000, 10_000)));
        assert_eq!(ring.length(), 40_000.0);
        assert!(!ring.open_at_point(Point::new(5_000, 5_000), 1_000.0));

        let mut ring = square();
        ring.open_near(Point::new(5_000, -300), false, Scale::STANDARD);

        assert_eq!(ends(&ring), (Point::new(5_000, 0), Point::new(5_000, 0)));
        assert_eq!((ring.length(), ring.lines[0].points.len()), (40_000.0, 6));
    }

    #[test]
    fn stays_off_overhangs_when_it_can() {
        let overhang = line(Role::OverhangWall, &[(0, 0), (10_000, 0)]);
        let rest = line(Role::OuterWall, &[(10_000, 0), (10_000, 10_000), (0, 10_000), (0, 0)]);
        let mut ring = Loop { lines: vec![overhang, rest], ..square() };
        let below = Point::new(8_000, -5_000);

        ring.open_near(below, false, Scale::STANDARD);

        assert_eq!(ends(&ring).0, Point::new(8_000, 0));
        assert_eq!(ring.lines.len(), 3);

        ring.open_near(below, true, Scale::STANDARD);

        assert_eq!(ends(&ring).0, Point::new(10_000, 0));
        assert_eq!(ring.length(), 40_000.0);
    }

    #[test]
    fn shortens_from_the_end() {
        let ring = square();
        let shortened = ring.shortened(12_500.0);

        assert_eq!(shortened[0].points.last(), Some(&Point::new(2_500, 10_000)));
        assert!(ring.shortened(40_000.0).is_empty());
        assert_eq!(ring.shortened(0.0), ring.lines);
    }
}
