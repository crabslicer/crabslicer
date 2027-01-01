// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/FillRectilinear.cpp, Fill/FillBase.cpp and Polygon.cpp.

//! Straight lines across a region, all upright and equally far apart. For lines in another direction, the region is
//! turned first and the lines are turned back.

use std::cmp::Ordering;

use crabslicer_clipper::{ClipError, Corner, offset, offset_polygons};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale, math, signed_area};

use crate::solid::EPSILON;

pub(super) type Path = Vec<Point>;

/// Turned about the origin, counter-clockwise.
pub(super) fn turn(points: &mut [Point], angle: f64) {
    let (cos, sin) = (math::cos(angle), math::sin(angle));

    points.iter_mut().for_each(|point| *point = turned(*point, cos, sin));
}

pub(super) fn turned(point: Point, cos: f64, sin: f64) -> Point {
    let (x, y) = (point.x as f64, point.y as f64);

    Point::new((cos * x - sin * y).round() as i64, (cos * y + sin * x).round() as i64)
}

/// How far to the side a point is, turned around the origin.
pub(super) fn turned_x(point: Point, angle: f32) -> i64 {
    turned(point, math::cos(angle.into()), math::sin(angle.into())).x
}

/// A region, turned so that its lines are upright, and where those lines may go.
#[derive(Clone)]
pub(super) struct Outlines {
    source: Region,

    /// First the outer contours, where lines end, and then the inner ones, along which they are joined.
    contours: Vec<Polygon>,
    outer: usize,
}

impl Outlines {
    /// `outer` and `inner` say how far the contours are outside the region, in units. Without `inner` there are no
    /// inner ones.
    pub fn new(region: &Region, angle: f32, outer: i64, inner: Option<i64>) -> Result<Self, ClipError> {
        let mut source = region.clone();

        if angle != 0.0 {
            turn_region(&mut source, angle);
        }

        // As in OrcaSlicer, the holes are only looked at when the outline was fine.
        if !remove_spikes(&mut source.outline.points) {
            remove_all_spikes(&mut source.holes);
        }

        let mut contours = if outer == 0 {
            source.polygons().cloned().collect()
        } else {
            offset(std::slice::from_ref(&source), outer as f32, Corner::default())?
        };

        let mut inside = match inner {
            Some(inner) => offset_polygons(&contours, -((outer - inner) as f32), Corner::default())?,
            None => Vec::new(),
        };

        let inner = inner.unwrap_or(0) as f64;
        let least_area = 0.01 * inner * inner;

        for contours in [&mut contours, &mut inside] {
            contours.retain(|contour| signed_area(&contour.points).abs() >= least_area);
            remove_all_spikes(contours);
            contours.iter_mut().for_each(|contour| contour.points.dedup());
        }

        let outer = contours.len();
        contours.append(&mut inside);

        Ok(Self { source, contours, outer })
    }

    pub fn turned(&self, angle: f32) -> Self {
        let mut turned = self.clone();

        if angle != 0.0 {
            turn_region(&mut turned.source, angle);
            turned.contours.iter_mut().for_each(|contour| turn(&mut contour.points, angle.into()));
        }

        turned
    }

    /// Around the region itself.
    pub fn bounds(&self) -> Option<Bounds> {
        Bounds::of_polygons(self.source.polygons())
    }

    /// The contours on which lines end.
    pub fn outer(&self) -> &[Polygon] {
        &self.contours[..self.outer]
    }

    pub fn is_empty(&self) -> bool {
        self.contours.is_empty()
    }

    pub fn has_inner(&self) -> bool {
        self.contours.len() > self.outer
    }

    /// How many sides there are from one to another along the contour, or against it.
    fn sides_between(&self, from: &Crossing, to: &Crossing, is_along: bool) -> usize {
        let count = self.contours[from.contour].points.len();
        let (from, to) = if is_along { (from.side, to.side) } else { (to.side, from.side) };

        if to >= from { to - from } else { to + count - from }
    }

    /// How long the contour is between two points on it. Both lie on the sides that end in the given points.
    pub fn length_between(&self, contour: usize, (from, start): (usize, Point), (to, end): (usize, Point)) -> f64 {
        let points = &self.contours[contour].points;

        let (first, second) =
            if from <= to { (&points[from..to], &points[..0]) } else { (&points[from..], &points[..to]) };

        let mut length = 0.0;
        let mut previous = start;

        for &point in first.iter().chain(second) {
            length += previous.distance_squared(point).sqrt();
            previous = point;
        }

        length + previous.distance_squared(end).sqrt()
    }

    /// Goes on along a contour from one crossing to another, and ends there.
    pub fn follow(&self, path: &mut Path, from: &Crossing, to: &Crossing, x: i64, is_along: bool) {
        let points = &self.contours[from.contour].points;
        let (from, end) = (from.side, to.side);

        if is_along {
            if from <= end {
                path.extend_from_slice(&points[from..end]);
            } else {
                path.extend_from_slice(&points[from..]);
                path.extend_from_slice(&points[..end]);
            }
        } else if from >= end {
            path.extend(points[end..from].iter().rev());
        } else {
            path.extend(points[..from].iter().rev());
            path.extend(points[end..].iter().rev());
        }

        path.push(Point::new(x, to.y()));
    }
}

fn turn_region(region: &mut Region, angle: f32) {
    turn(&mut region.outline.points, angle.into());
    region.holes.iter_mut().for_each(|hole| turn(&mut hole.points, angle.into()));
}

/// Whether the contour turns back in `b`, so that it only gets a spike from it.
fn is_spike(a: Point, b: Point, c: Point) -> bool {
    let (first, second) = (Point::new(b.x - a.x, b.y - a.y), Point::new(c.x - b.x, c.y - b.y));
    let along = first.x * second.x + first.y * second.y;

    if along > 0 {
        return false;
    }

    let square = |side: Point| side.x as f64 * side.x as f64 + side.y as f64 * side.y as f64;
    let (length_a, length_b) = (square(first), square(second));

    if along == 0 {
        return length_a == 0.0 || length_b == 0.0;
    }

    let cross = first.x as f64 * second.y as f64 - second.x as f64 * first.y as f64;

    cross * cross / length_a.max(length_b) < EPSILON * EPSILON
}

/// Whether anything was removed, apart from the first points.
fn remove_spikes(points: &mut Vec<Point>) -> bool {
    let count = points.len();
    let mut kept = 1;

    for index in 1..count.saturating_sub(1) {
        if !is_spike(points[kept - 1], points[index], points[index + 1]) {
            points[kept] = points[index];
            kept += 1;
        }
    }

    let mut is_changed = false;

    if kept + 1 < count {
        points[kept] = points[count - 1];
        points.truncate(kept + 1);
        is_changed = true;
    }

    while let [first, .., before, last] = points[..]
        && is_spike(before, last, first)
    {
        points.pop();
        is_changed = true;
    }

    while let [first, second, .., last] = points[..]
        && is_spike(last, first, second)
    {
        points.remove(0);
    }

    is_changed
}

fn remove_all_spikes(polygons: &mut Vec<Polygon>) {
    polygons.iter_mut().for_each(|polygon| {
        remove_spikes(&mut polygon.points);
    });

    polygons.retain(|polygon| polygon.points.len() >= 3);
}

/// How a line meets a contour, going up: it enters the region through a low side and leaves it through a high one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    OuterLow,
    OuterHigh,
    InnerLow,
    InnerHigh,
}

/// From a crossing along the contour to the next one, which is on the line beside it or on the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    Across,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Quality {
    /// Another part of the region is in between.
    Blocked,
    Good,

    /// There is a way, but the lines are not to be joined.
    Apart,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Link {
    to: Option<usize>,
    way: Way,
    pub quality: Quality,
}

impl Link {
    const NONE: Self = Self { to: None, way: Way::Across, quality: Quality::Blocked };

    fn along(&self, way: Way) -> Option<usize> {
        self.to.filter(|_| self.way == way)
    }

    pub fn is_along(&self, way: Way) -> bool {
        self.along(way).is_some()
    }
}

/// Where a line meets a contour.
#[derive(Clone, Debug)]
pub(super) struct Crossing {
    pub contour: usize,

    /// The number of the point where the side of the contour ends.
    side: usize,

    /// The height, as an exact fraction.
    numerator: i64,
    denominator: u32,
    pub kind: Kind,
    pub left: Link,
    pub right: Link,

    /// Whether the line from here to the next crossing above is drawn.
    pub is_used_up: bool,

    /// Whether the contour from here to the next line is drawn.
    pub is_used_right: bool,
}

impl Crossing {
    fn new(contour: usize, side: usize, numerator: i64, denominator: i64) -> Self {
        Self {
            contour,
            side,
            numerator,
            denominator: denominator as u32,
            kind: Kind::OuterLow,
            left: Link { quality: Quality::Good, ..Link::NONE },
            right: Link { quality: Quality::Good, ..Link::NONE },
            is_used_up: false,
            is_used_right: false,
        }
    }

    /// One that is on no contour.
    fn loose(kind: Kind, y: i64) -> Self {
        Self { kind, left: Link::NONE, right: Link::NONE, ..Self::new(usize::MAX, usize::MAX, y, 1) }
    }

    pub fn y(&self) -> i64 {
        let half = i64::from(self.denominator >> 1);
        let rounded = if self.numerator < 0 { self.numerator - half } else { self.numerator + half };

        rounded / i64::from(self.denominator)
    }

    pub fn is_inner(&self) -> bool {
        matches!(self.kind, Kind::InnerLow | Kind::InnerHigh)
    }

    pub fn is_low(&self) -> bool {
        matches!(self.kind, Kind::OuterLow | Kind::InnerLow)
    }

    fn compare(&self, other: &Self) -> Ordering {
        let scaled = |a: &Self, b: &Self| i128::from(a.numerator) * i128::from(b.denominator);

        scaled(self, other).cmp(&scaled(other, self))
    }

    fn link(&self, is_right: bool) -> &Link {
        if is_right { &self.right } else { &self.left }
    }

    /// The crossing on the line beside this one that the contour leads to.
    pub fn beside(&self, is_right: bool) -> Option<usize> {
        self.link(is_right).along(Way::Across)
    }

    /// The crossing on the same line that the contour leads to.
    pub fn along(&self, way: Way) -> Option<(usize, Quality)> {
        [self.left, self.right].iter().find_map(|link| link.along(way).map(|to| (to, link.quality)))
    }

    /// As [`Crossing::along`], when nothing is in between and the lines are to be joined.
    pub fn joined_along(&self, way: Way) -> Option<usize> {
        self.along(way).filter(|&(_, quality)| quality == Quality::Good).map(|(to, _)| to)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Line {
    pub x: i64,
    pub crossings: Vec<Crossing>,
}

/// Cuts `count` lines out of the contours, the first at `x` and the others `spacing` apart. `None` when the contours
/// are not proper ones, so that a line does not leave as often as it enters.
pub(super) fn cut_lines(outlines: &Outlines, count: usize, x: i64, spacing: i64) -> Option<Vec<Line>> {
    let mut lines: Vec<Line> =
        (0..count).map(|index| Line { x: x + index as i64 * spacing, crossings: Vec::new() }).collect();

    for (contour, polygon) in outlines.contours.iter().enumerate().filter(|(_, polygon)| polygon.points.len() >= 2) {
        cut_contour(&mut lines, contour, &polygon.points, x, spacing);
    }

    for line in &mut lines {
        line.crossings.sort_by(Crossing::compare);
        name_crossings(line, outlines);
    }

    lines.iter().all(is_proper).then_some(lines)
}

fn cut_contour(lines: &mut [Line], contour: usize, points: &[Point], x: i64, spacing: i64) {
    let count = points.len();

    for side in 0..count {
        let before = if side == 0 { count } else { side } - 1;
        let (a, b) = (points[before], points[side]);
        let (left, right) = (a.x.min(b.x), a.x.max(b.x));

        let first = -(x - left).div_euclid(spacing);
        let last = (right - x).div_euclid(spacing);

        if last < 0 {
            continue;
        }

        for line in lines.iter_mut().take(last as usize + 1).skip(first.max(0) as usize) {
            let at = line.x;

            // A line through a corner that it does not cross there does not count.
            let crossing = if a.x == at {
                let previous = points[if before == 0 { count } else { before } - 1];

                if b.x == at || (previous.x - a.x) * (b.x - a.x) > 0 {
                    continue;
                }

                Crossing::new(contour, side, a.y, 1)
            } else if b.x == at {
                let next = points[(side + 1) % count];

                if (next.x - b.x) * (a.x - b.x) > 0 {
                    continue;
                }

                Crossing::new(contour, side, b.y, 1)
            } else {
                let width = (b.x - a.x).abs();

                Crossing::new(contour, side, (at - a.x).abs() * (b.y - a.y) + a.y * width, width)
            };

            line.crossings.push(crossing);
        }
    }
}

/// Finds out how the line meets each contour, and takes together the crossings with an upright side.
fn name_crossings(line: &mut Line, outlines: &Outlines) {
    let mut kept: Vec<Crossing> = Vec::with_capacity(line.crossings.len());

    for mut crossing in line.crossings.drain(..) {
        let points = &outlines.contours[crossing.contour].points;
        let before = if crossing.side == 0 { points.len() } else { crossing.side } - 1;
        let is_low = points[crossing.side].x > points[before].x;

        crossing.kind = match (crossing.contour < outlines.outer, is_low) {
            (true, true) => Kind::OuterLow,
            (true, false) => Kind::OuterHigh,
            (false, true) => Kind::InnerLow,
            (false, false) => Kind::InnerHigh,
        };

        if let Some(last) = kept.last_mut()
            && last.contour == crossing.contour
            && last.denominator == 1
            && crossing.denominator == 1
        {
            if last.numerator == crossing.numerator {
                continue;
            }

            if last.kind == crossing.kind {
                if !is_low {
                    *last = crossing;
                }

                continue;
            }
        }

        kept.push(crossing);
    }

    line.crossings = kept;
}

/// Whether the line goes in and out of the outer contours in turn, with the inner ones inside them.
fn is_proper(line: &Line) -> bool {
    let kinds = |index: usize| line.crossings.get(index).map(|crossing| crossing.kind);
    let mut start = 0;

    while let Some(kind) = kinds(start) {
        let inside = line.crossings[start + 1..].iter().take_while(|crossing| crossing.is_inner()).count();
        let end = start + 1 + inside;

        if kind != Kind::OuterLow
            || kinds(end) != Some(Kind::OuterHigh)
            || inside % 2 != 0
            || (inside > 0 && (kinds(start + 1) != Some(Kind::InnerLow) || kinds(end - 1) != Some(Kind::InnerHigh)))
        {
            return false;
        }

        start = end + 1;
    }

    true
}

/// Finds the next crossing along the contour from each, both ways.
pub(super) fn link_crossings(outlines: &Outlines, lines: &mut [Line], is_joined: bool) {
    for index in 0..lines.len() {
        let links: Vec<_> =
            (0..lines[index].crossings.len()).map(|number| links_of(outlines, lines, index, number)).collect();

        let crossings = &mut lines[index].crossings;

        for (crossing, [left, right]) in crossings.iter_mut().zip(links) {
            (crossing.left, crossing.right) = (left, right);

            if !is_joined {
                for link in [&mut crossing.left, &mut crossing.right] {
                    if link.quality == Quality::Good {
                        link.quality = Quality::Apart;
                    }
                }
            }
        }

        // What is blocked from one end is blocked from the other.
        for number in 0..crossings.len() {
            let upright = |link: Link| link.to.filter(|_| link.way != Way::Across && link.quality == Quality::Blocked);
            let (left, right) = (upright(crossings[number].left), upright(crossings[number].right));

            if let Some(other) = left {
                crossings[other].left.quality = Quality::Blocked;
            }

            if let Some(other) = right {
                crossings[other].right.quality = Quality::Blocked;
            }
        }
    }
}

fn links_of(outlines: &Outlines, lines: &[Line], index: usize, number: usize) -> [Link; 2] {
    let crossings = &lines[index].crossings;
    let crossing = &crossings[number];
    let is_along = crossing.is_low();

    let mut nearest = [(None, usize::MAX); 2];
    let mut is_same_line = [false; 2];

    let distance = |other: &Crossing, is_right: bool| {
        if is_right {
            outlines.sides_between(crossing, other, is_along)
        } else {
            outlines.sides_between(other, crossing, is_along)
        }
    };

    for (is_right, line) in [(false, index.checked_sub(1)), (true, Some(index + 1))] {
        let beside = line.and_then(|line| lines.get(line)).map_or(&[][..], |line| &line.crossings);

        for (number, other) in beside.iter().enumerate() {
            if other.contour == crossing.contour && other.kind == crossing.kind {
                let distance = distance(other, is_right);

                if distance < nearest[usize::from(is_right)].1 {
                    nearest[usize::from(is_right)] = (Some(number), distance);
                }
            }
        }
    }

    for (other_number, other) in crossings.iter().enumerate() {
        if other_number != number && other.contour == crossing.contour && other.kind != crossing.kind {
            for is_right in [false, true] {
                let distance = distance(other, is_right);

                if distance < nearest[usize::from(is_right)].1 {
                    nearest[usize::from(is_right)] = (Some(other_number), distance);
                    is_same_line[usize::from(is_right)] = true;
                }
            }
        }
    }

    let mut links = [0, 1].map(|side| {
        let to = nearest[side].0;

        match to {
            Some(other) if is_same_line[side] => {
                // Only past parts of the outer contours.
                let between = number.min(other) + 1..number.max(other);
                let is_blocked = crossings[between].iter().any(Crossing::is_inner);

                Link {
                    to,
                    way: if other < number { Way::Down } else { Way::Up },
                    quality: if is_blocked { Quality::Blocked } else { Quality::Good },
                }
            }
            _ => Link { to, way: Way::Across, quality: Quality::Good },
        }
    });

    // The contour comes from one side and turns back to it.
    if links[0].way != Way::Across && links[0].way == links[1].way {
        links.iter_mut().for_each(|link| link.quality = Quality::Blocked);
    }

    links
}

/// Joins the lines along the inner contours where that is possible, always going on to the nearest one.
pub(super) fn follow_lines(outlines: &Outlines, lines: &mut [Line], scale: Scale) -> Option<Vec<Path>> {
    for line in &mut *lines {
        for index in 1..line.crossings.len() {
            if line.crossings[index - 1].kind == Kind::OuterLow && line.crossings[index].kind == Kind::OuterHigh {
                line.crossings[index - 1].is_used_up = true;
            }
        }
    }

    let mut paths = Vec::new();
    let mut steps = lines.iter().map(|line| line.crossings.len()).sum::<usize>() * 4;
    let mut start = (0, 0);

    while let Some((mut index, mut number)) = find_unused(lines, &mut start) {
        let mut path = vec![Point::new(lines[index].x, lines[index].crossings[number].y())];

        loop {
            steps = steps.checked_sub(1)?;

            let line = &mut lines[index];
            let x = line.x;
            let is_up = line.crossings[number].is_low();
            let end = use_line(line, &mut number, is_up)?;

            if !line.crossings[number].is_inner() {
                path.push(Point::new(x, line.crossings[end].y()));
                break;
            }

            // At the end of the line within the inner contours: go on to another, if there is one.
            let crossing = lines[index].crossings[number].clone();
            let (left, right) = (crossing.beside(false), crossing.beside(true));
            let can_go = [false, true].map(|is_right| can_go_beside(lines, index, number, is_right));

            if let Some(left) = left {
                lines[index.checked_sub(1)?].crossings.get_mut(left)?.is_used_right = true;
            }

            if right.is_some() {
                lines[index].crossings[number].is_used_right = true;
            }

            if can_go != [false, false] {
                let go_right = match can_go {
                    [true, true] => {
                        length_beside(outlines, lines, index, number, right?)?
                            < length_beside(outlines, lines, index - 1, left?, number)?
                    }
                    [_, can_go_right] => can_go_right,
                };

                let (next_index, next) = if go_right { (index + 1, right?) } else { (index - 1, left?) };
                let line = &lines[next_index];

                path.push(Point::new(x, crossing.y()));
                outlines.follow(&mut path, &crossing, &line.crossings[next], line.x, crossing.is_low() == go_right);
                (index, number) = (next_index, next);
                continue;
            }

            let crossings = &mut lines[index].crossings;

            let link = crossing.along(if is_up { Way::Up } else { Way::Down }).filter(|&(next, quality)| {
                quality != Quality::Blocked && !crossings[if is_up { next } else { next - 1 }].is_used_up
            });

            if let Some((next, quality)) = link {
                path.push(Point::new(x, crossing.y()));

                if quality == Quality::Good {
                    let way = if is_up { crossing.left.is_along(Way::Up) } else { crossing.right.is_along(Way::Down) };

                    outlines.follow(&mut path, &crossing, &crossings[next], x, way);
                } else {
                    paths.push(std::mem::take(&mut path));
                    path.push(Point::new(x, crossings[next].y()));
                }

                crossings[number.min(next)..number.max(next)].iter_mut().for_each(|between| between.is_used_up = true);
                crossings[number].is_used_right = true;
                crossings[if is_up { number + 1 } else { number - 1 }].is_used_right = true;
                number = next;
                continue;
            }

            path.push(Point::new(x, crossings[end].y()));
            break;
        }

        paths.extend(finished(path, scale));
    }

    Some(paths)
}

/// The end of a line that is not drawn yet, and that no path has come to by itself. What is used stays so, and the
/// search goes on from `start`.
fn find_unused(lines: &[Line], start: &mut (usize, usize)) -> Option<(usize, usize)> {
    while let Some(line) = lines.get(start.0) {
        while let Some(crossing) = line.crossings.get(start.1) {
            let below = if crossing.is_low() { start.1 } else { start.1 - 1 };

            if !crossing.is_inner() && !line.crossings[below].is_used_up {
                return Some(*start);
            }

            start.1 += 1;
        }

        *start = (start.0 + 1, 0);
    }

    None
}

/// Draws a line to its other end, from the crossing `number` on. Gives the crossing with the outer contour, and moves
/// `number` to the last inner one if there is any.
fn use_line(line: &mut Line, number: &mut usize, is_up: bool) -> Option<usize> {
    let crossings = &mut line.crossings;

    if is_up {
        let start = if crossings[*number].is_inner() { number.checked_sub(1)? } else { *number };
        let end = start + 1 + crossings[start + 1..].iter().position(|crossing| crossing.kind == Kind::OuterHigh)?;

        crossings[start..end].iter_mut().for_each(|crossing| crossing.is_used_up = true);
        *number = if crossings[end - 1].is_inner() { end - 1 } else { end };

        Some(end)
    } else {
        let start = *number;
        let end = crossings[..start].iter().rposition(|crossing| crossing.kind == Kind::OuterLow)?;
        let last = if crossings[start].is_inner() { start + 1 } else { start };

        crossings[end..last].iter_mut().for_each(|crossing| crossing.is_used_up = true);
        *number = if crossings[end + 1].is_inner() { end + 1 } else { end };

        Some(end)
    }
}

/// Whether a path can go on along the contour to the line beside it.
fn can_go_beside(lines: &[Line], index: usize, number: usize, is_right: bool) -> bool {
    let crossing = &lines[index].crossings[number];
    let link = crossing.link(is_right);
    let beside = if is_right { lines.get(index + 1) } else { index.checked_sub(1).map(|index| &lines[index]) };

    let (Some(other_number), Some(beside)) = (link.along(Way::Across), beside) else {
        return false;
    };

    let other = &beside.crossings[other_number];
    // The end of that line, which must be next to it.
    let end = if other.is_low() { other_number - 1 } else { other_number + 1 };
    let is_used = if is_right { crossing.is_used_right } else { other.is_used_right };
    let is_line_used = if other.is_low() { other.is_used_up } else { beside.crossings[other_number - 1].is_used_up };

    !beside.crossings[end].is_inner() && link.quality == Quality::Good && !is_used && !is_line_used
}

/// The length of the contour between a crossing and one on the next line to the right.
pub(super) fn length_beside(
    outlines: &Outlines,
    lines: &[Line],
    index: usize,
    left: usize,
    right: usize,
) -> Option<f64> {
    let place = |index: usize, number: usize| {
        let line = lines.get(index)?;
        let crossing = line.crossings.get(number)?;

        Some((crossing.side, Point::new(line.x, crossing.y())))
    };

    let crossing = &lines[index].crossings[left];
    let (left, right) = (place(index, left)?, place(index + 1, right)?);
    let (from, to) = if crossing.is_low() { (left, right) } else { (right, left) };

    Some(outlines.length_between(crossing.contour, from, to))
}

/// Without doubled points, and not at all when there is next to nothing left.
pub(super) fn finished(mut path: Path, scale: Scale) -> Option<Path> {
    path.dedup();

    let is_dot = match path[..] {
        [] | [_] => true,
        [a, b] => is_same_place(a, b, scale),
        _ => false,
    };

    (!is_dot).then_some(path)
}

pub(super) fn is_same_place(a: Point, b: Point, scale: Scale) -> bool {
    let nothing = scale.scaled(EPSILON);

    ((a.x - b.x).abs() as f64) < nothing && ((a.y - b.y).abs() as f64) < nothing
}

/// Parts the line where two inner contours touch between it and the line before, as if an outer contour were there, so
/// that no line is seen as one that is not.
pub(super) fn split_at_pinches(lines: &mut [Line]) -> Option<()> {
    for index in 1..lines.len() {
        let crossings = &lines[index].crossings;
        let mut splits = Vec::new();
        let mut number = 1;

        while number + 1 < crossings.len() {
            if crossings[number].kind == Kind::OuterHigh {
                number += 2;
                continue;
            }

            let (high, low) = (number + 1, number + 2);

            if crossings.get(low)?.kind == Kind::InnerLow {
                let up = crossings[high].along(Way::Up).map(|(to, _)| to);
                let down = crossings[low].along(Way::Down).map(|(to, _)| to);

                if up != Some(down.map_or(0, |down| down + 1)) {
                    splits.push(high);
                }
            }

            number = low;
        }

        if splits.is_empty() {
            continue;
        }

        let mut parted = Vec::with_capacity(crossings.len() + 2 * splits.len());
        let mut moved = Vec::with_capacity(crossings.len());

        for (number, crossing) in crossings.iter().enumerate() {
            moved.push(parted.len());
            parted.push(crossing.clone());

            if splits.binary_search(&number).is_ok() {
                let y = (crossing.y() + crossings[number + 1].y()) / 2;
                parted.push(Crossing::loose(Kind::OuterHigh, y));
                parted.push(Crossing::loose(Kind::OuterLow, y));
            }
        }

        let follow = |link: &mut Link| link.to = link.to.map(|to| moved[to]);

        for crossing in &mut parted {
            [&mut crossing.left, &mut crossing.right]
                .into_iter()
                .filter(|link| link.way != Way::Across)
                .for_each(follow);
        }

        lines[index].crossings = parted;

        let before = lines[index - 1].crossings.iter_mut().map(|crossing| &mut crossing.right);
        before.filter(|link| link.way == Way::Across).for_each(follow);

        if let Some(after) = lines.get_mut(index + 1) {
            let after = after.crossings.iter_mut().map(|crossing| &mut crossing.left);
            after.filter(|link| link.way == Way::Across).for_each(follow);
        }
    }

    Some(())
}
