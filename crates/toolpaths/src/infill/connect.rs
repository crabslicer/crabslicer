// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/FillBase.cpp (connect_infill), Geometry.hpp, Geometry/Circle.hpp and Line.hpp.

//! Joins sparse lines along the contours around them, or gives them a short piece of the contour to hold on to.

mod support;

use crabslicer_geometry::{Bounds, Point, Polygon, Scale};

use super::edge_grid::EdgeGrid;
use super::groups::Groups;
use super::lines::Path;
use crate::solid::EPSILON;

pub(super) use support::join_support_lines;

type Vector = [f64; 2];

/// Lengths in units.
#[derive(Clone, Copy, Debug)]
pub(super) struct Joining {
    /// The distance between lines beside each other.
    pub spacing: f64,
    pub anchor: f64,
    pub longest_anchor: f64,
    pub scale: Scale,

    /// Lines are joined in their own order, and not those with the closest ends first.
    pub keeps_order: bool,
}

impl Joining {
    /// How much of a contour may be between two ends that are joined along it. Where the anchors of both would meet,
    /// they are joined as well: that takes about as much.
    fn reach(&self) -> f64 {
        if self.anchor > self.scale.scaled(EPSILON) {
            self.longest_anchor.max(2.0 * (self.anchor + 0.5 * self.spacing))
        } else {
            self.longest_anchor
        }
    }
}

/// The lines end on the contours, or are left as they are. `bounds` is around all of it.
pub(super) fn join_lines(lines: Vec<Path>, contours: &[Polygon], bounds: Bounds, joining: &Joining) -> Vec<Path> {
    let mut graph = Graph::new(lines, contours, bounds, joining);

    if !joining.keeps_order {
        graph.join_nearest();
    }

    graph.join_rest();

    graph.lines.into_iter().filter(|line| !line.is_empty()).collect()
}

/// The end of a line on a contour.
#[derive(Clone, Copy, Debug)]
struct End {
    contour: usize,

    /// The number of the point on the contour.
    point: usize,

    /// How far along the contour it is from its first point.
    place: f64,

    /// The ends beside it on the same contour, or itself.
    before: usize,
    after: usize,

    /// How much of the contour is free on either side.
    free_before: f64,
    free_after: f64,
    is_used: bool,

    /// Whether the line goes on from here to another.
    is_joined: bool,

    /// Whether some of the contour up to the next end is taken.
    is_cut_before: bool,
    is_cut_after: bool,
}

impl End {
    fn use_before(&mut self) {
        (self.free_before, self.is_cut_before, self.is_used) = (0.0, true, true);
    }

    fn use_after(&mut self) {
        (self.free_after, self.is_cut_after, self.is_used) = (0.0, true, true);
    }

    fn cut_before(&mut self, left: f64) {
        if left < self.free_before {
            (self.free_before, self.is_cut_before) = (left, true);
        }
    }

    fn cut_after(&mut self, left: f64) {
        if left < self.free_after {
            (self.free_after, self.is_cut_after) = (left, true);
        }
    }
}

/// A contour with the ends of lines among its points.
#[derive(Default)]
struct Contour {
    points: Vec<Point>,

    /// How far each point is along the contour, and at last the whole length.
    places: Vec<f64>,
}

impl Contour {
    fn length(&self) -> f64 {
        self.places[self.points.len()]
    }

    /// How far it is from one place on to another.
    fn between(&self, from: f64, to: f64) -> f64 {
        let distance = to - from;

        if distance < 0.0 { distance + self.length() } else { distance }
    }

    fn next(&self, point: usize, is_back: bool) -> usize {
        let count = self.points.len();

        match (is_back, point) {
            (true, 0) => count - 1,
            (true, _) => point - 1,
            (false, _) => (point + 1) % count,
        }
    }

    /// Goes from one point to another, all the way round when that is the same one.
    fn follow(&self, path: &mut Path, start: usize, end: usize, is_back: bool) {
        let mut point = start;

        loop {
            point = self.next(point, is_back);
            path.push(self.points[point]);

            if point == end {
                return;
            }
        }
    }

    /// As [`Contour::follow`], but no further than `length`.
    fn follow_some(&self, path: &mut Path, start: usize, end: usize, is_back: bool, length: f64) {
        let (mut point, mut done) = (start, 0.0);

        loop {
            let before = point;
            point = self.next(point, is_back);

            let (from, to) = if is_back { (point, start) } else { (start, point) };
            let distance = self.between(self.places[from], self.places[to]);

            if distance >= length {
                let part = (length - done) / (distance - done);
                path.push(point_between(self.points[before], self.points[point], part));

                return;
            }

            path.push(self.points[point]);

            if point == end {
                return;
            }

            done = distance;
        }
    }
}

fn point_between(a: Point, b: Point, part: f64) -> Point {
    let between = |a: i64, b: i64| ((1.0 - part) * a as f64 + part * b as f64) as i64;

    Point::new(between(a.x, b.x), between(a.y, b.y))
}

/// End `2n` is the first point of line `n`, and `2n + 1` the last.
struct Graph<'a> {
    lines: Vec<Path>,

    /// The line each has become part of, or itself.
    joined_to: Vec<usize>,
    contours: Vec<Contour>,

    /// `None` when it is on no contour.
    ends: Vec<Option<End>>,
    joining: &'a Joining,
    nothing: f64,
}

impl<'a> Graph<'a> {
    fn new(lines: Vec<Path>, contours: &[Polygon], bounds: Bounds, joining: &'a Joining) -> Self {
        let nothing = joining.scale.scaled(EPSILON);

        let mut graph = Self {
            joined_to: (0..lines.len()).collect(),
            contours: Vec::with_capacity(contours.len()),
            ends: vec![None; 2 * lines.len()],
            lines,
            joining,
            nothing,
        };

        let mut places = graph.find_places(contours, bounds).into_iter().peekable();
        let mut on_contours = Vec::with_capacity(contours.len());

        for (number, polygon) in contours.iter().enumerate() {
            let mut contour = Contour::default();
            let mut ends = Vec::new();

            for (index, &point) in polygon.points.iter().enumerate() {
                if contour.points.last() != Some(&point) {
                    contour.points.push(point);
                }

                while let Some(place) = places.next_if(|place| place.side == (number, index)) {
                    let point = graph.point_of(place.end);
                    // The one that closes the contour is its first point.
                    let is_first = index + 1 == polygon.points.len() && point == contour.points[0];

                    if !is_first && contour.points.last() != Some(&point) {
                        contour.points.push(point);
                    }

                    ends.push((place.end, if is_first { 0 } else { contour.points.len() - 1 }));
                }
            }

            measure(&mut contour);
            graph.add_ends(number, &contour, &ends);
            graph.contours.push(contour);
            on_contours.push(ends.into_iter().map(|(end, _)| end).collect::<Vec<_>>());
        }

        graph.mark_taken(&on_contours, bounds);

        graph
    }

    fn point_of(&self, end: usize) -> Point {
        let line = &self.lines[end / 2];

        if end.is_multiple_of(2) { line[0] } else { line[line.len() - 1] }
    }

    /// Where on the contours the lines end, in order.
    fn find_places(&self, contours: &[Polygon], bounds: Bounds) -> Vec<Place> {
        let scale = self.joining.scale;
        let margin = self.nothing.round() as i64;
        let grid = EdgeGrid::new(contours, bounds.grown(margin), scale.scaled(10.0) as i64);

        let mut places: Vec<_> = (0..self.ends.len())
            .filter_map(|end| {
                let closest = grid.closest(contours, self.point_of(end), self.nothing as i64)?;

                Some(Place { side: closest.side, part: closest.part, end })
            })
            .collect();

        places.sort_by(|a, b| a.side.cmp(&b.side).then(a.part.total_cmp(&b.part)));

        places
    }

    fn add_ends(&mut self, number: usize, contour: &Contour, ends: &[(usize, usize)]) {
        let count = ends.len();
        let place = |index: usize| contour.places[ends[index % count].1];

        for (index, &(end, point)) in ends.iter().enumerate() {
            let is_only = count == 1;
            let (before, after) = (index + count - 1, index + 1);
            let distance = |from, to| if is_only { contour.length() } else { contour.between(place(from), place(to)) };

            self.ends[end] = Some(End {
                contour: number,
                point,
                place: place(index),
                before: ends[before % count].0,
                after: ends[after % count].0,
                free_before: distance(before, index),
                free_after: distance(index, after),
                is_used: false,
                is_joined: false,
                is_cut_before: false,
                is_cut_after: false,
            });
        }
    }

    /// Only for ends that are on a contour, as all that others lead to are.
    fn end(&self, index: usize) -> &End {
        self.ends[index].as_ref().expect("ends beside each other are on a contour")
    }

    fn end_mut(&mut self, index: usize) -> &mut End {
        self.ends[index].as_mut().expect("ends beside each other are on a contour")
    }

    /// Finds the parts of the contours that lines run along so closely that nothing more fits there.
    fn mark_taken(&mut self, on_contours: &[Vec<usize>], bounds: Bounds) {
        let scale = self.joining.scale;
        let clipped = 1.7 * self.joining.spacing;
        let radius = 0.8 * self.joining.spacing;

        let polygons: Vec<_> = self.contours.iter().map(|contour| Polygon::new(contour.points.clone())).collect();
        let bounds = bounds.grown((radius * 1.43).round() as i64);
        let grid = EdgeGrid::new(&polygons, bounds, (clipped.max(radius) + scale.scaled(10.0)) as i64);

        for number in 0..self.lines.len() {
            for (start, end) in shortened(&self.lines[number], clipped) {
                let along = times(unit(minus(end, start)), radius);
                let across = [-along[1], along[0]];

                for side in [times(across, -1.0), across] {
                    let from = plus(minus(start, along), side);
                    let to = plus(plus(end, along), side);

                    grid.visit(cut_off(from), cut_off(to), |cell| {
                        for &(contour, index) in grid.sides(cell) {
                            self.mark_side(&on_contours[contour], contour, index, (start, end), radius);
                        }
                    });
                }
            }
        }
    }

    fn mark_side(&mut self, ends: &[usize], number: usize, side: usize, line: (Vector, Vector), radius: f64) {
        if ends.is_empty() {
            return;
        }

        let contour = &self.contours[number];
        let (a, b) = (place(contour.points[side]), place(contour.points[contour.next(side, false)]));

        if !is_near(line, (a, b), radius + self.nothing) {
            return;
        }

        let Some((start, end)) = overlap((a, b), line, radius, self.nothing) else {
            return;
        };

        let (from, to) = (contour.places[side], contour.places[side + 1]);
        let (start, end) = (to.min(from + start), to.min(from + end));

        // The last end before the overlap, and the first one after it.
        let (mut low, high) = if let [only] = ends {
            (*only, *only)
        } else {
            let first_from = |place: f64| ends.get(first_not(ends, |&end| self.end(end).place < place));

            (*first_from(start).unwrap_or(&ends[0]), *first_from(end).unwrap_or(&ends[0]))
        };

        if ends.len() > 1 && self.end(low).place != start {
            low = self.end(low).before;
        }

        let free_after = contour.between(self.end(low).place, start);
        let free_before = contour.between(end, self.end(high).place);

        if self.end(low).after != high {
            let mut between = self.end(low).after;

            while between != high {
                let end = self.end_mut(between);
                end.use_before();
                end.use_after();
                between = end.after;
            }
        }

        self.end_mut(low).cut_after(free_after);
        self.end_mut(high).cut_before(free_before);
    }

    fn line_of(&self, end: usize) -> usize {
        let mut line = end / 2;

        while self.joined_to[line] != line {
            line = self.joined_to[line];
        }

        line
    }

    fn length_to(&self, from: usize, to: usize) -> f64 {
        let (from, to) = (self.end(from), self.end(to));

        self.contours[from.contour].between(from.place, to.place)
    }

    fn can_join_after(&self, index: usize) -> bool {
        let end = self.end(index);
        let after = self.end(end.after);

        !end.is_used && end.after != index && !after.is_used && !end.is_cut_after && !after.is_cut_before
    }

    fn can_join_before(&self, index: usize) -> bool {
        let end = self.end(index);
        let before = self.end(end.before);

        !end.is_used && end.before != index && !before.is_used && !end.is_cut_before && !before.is_cut_after
    }

    /// Joins the ends closest to each other first.
    fn join_nearest(&mut self) {
        let mut arcs: Vec<_> = (0..self.ends.len())
            .filter(|&end| self.ends[end].is_some() && self.can_join_after(end))
            .map(|end| (self.length_to(end, self.end(end).after), end))
            .collect();

        arcs.sort_by(|a, b| a.0.total_cmp(&b.0));

        for (length, start) in self.best_order(arcs) {
            let end = self.end(start).after;

            if self.end(start).is_used || self.end(end).is_used {
                continue;
            }

            let (first, second) = (self.line_of(start), self.line_of(end));

            if first == second {
                continue;
            }

            if length < self.joining.reach() {
                self.join(start, end, (first, second), false);
            } else if self.joining.anchor > self.nothing {
                self.hold_on(first, start, end, false);
                self.hold_on(second, end, start, true);
            }
        }
    }

    /// Arcs of about the same length along a contour pair up the ends in one of two ways, depending on where one starts.
    /// This gives the order that joins the most lines: the given one, or one way or the other along the contours.
    fn best_order(&self, arcs: Vec<Arc>) -> Vec<Arc> {
        let step = 0.5 * self.joining.spacing;
        let key = |&(length, end): &Arc| ((length / step).round() as i64, self.end(end).contour);
        let place = |&(_, end): &Arc| self.end(end).place;

        let mut along = arcs.clone();
        along.sort_by(|a, b| key(a).cmp(&key(b)).then(place(a).total_cmp(&place(b))));
        let mut back = arcs.clone();
        back.sort_by(|a, b| key(a).cmp(&key(b)).then(place(b).total_cmp(&place(a))));

        let mut best = (self.count_joins(&arcs), arcs);

        for order in [along, back] {
            let count = self.count_joins(&order);

            if count > best.0 {
                best = (count, order);
            }
        }

        best.1
    }

    /// How many lines would be joined if the arcs were taken in this order.
    fn count_joins(&self, arcs: &[Arc]) -> usize {
        let reach = self.joining.reach();
        let has_anchors = self.joining.anchor > self.nothing;
        let mut is_used: Vec<bool> = self.ends.iter().map(|end| end.is_none_or(|end| end.is_used)).collect();
        let mut groups = Groups::new(self.lines.len());
        let mut count = 0;

        for &(length, start) in arcs {
            let end = self.end(start).after;

            if is_used[start] || is_used[end] || groups.are_same(start / 2, end / 2) {
                continue;
            }

            if length < reach {
                groups.unite(start / 2, end / 2);
                count += 1;
            } else if !has_anchors {
                continue;
            }

            (is_used[start], is_used[end]) = (true, true);
        }

        // Then the ends that are left.
        for index in 0..is_used.len() {
            if is_used[index] {
                continue;
            }

            let End { before, after, is_cut_before, is_cut_after, .. } = *self.end(index);
            let is_open = |other: usize, is_cut: bool| other != index && !is_used[other] && !is_cut;

            let to_before = if is_open(before, is_cut_before || self.end(before).is_cut_after) {
                self.length_to(before, index)
            } else {
                f64::MAX
            };

            let to_after = if is_open(after, is_cut_after || self.end(after).is_cut_before) {
                self.length_to(index, after)
            } else {
                f64::MAX
            };

            is_used[index] = has_anchors;

            for length in [to_before.min(to_after), to_before.max(to_after)] {
                if length > reach {
                    break;
                }

                let other = if length == to_before { before } else { after };

                if !groups.are_same(index / 2, other / 2) {
                    groups.unite(index / 2, other / 2);
                    (is_used[index], is_used[other]) = (true, true);
                    count += 1;
                    break;
                }
            }
        }

        count
    }

    /// How far it is along the contour to the nearest end of another line that is not joined, if that is not many ends
    /// away.
    fn length_to_loose(&self, start: usize, line: usize, is_back: bool) -> f64 {
        const MOST_ENDS: usize = 64;

        let mut length = 0.0;
        let mut index = start;

        for _ in 0..MOST_ENDS {
            let other = if is_back { self.end(index).before } else { self.end(index).after };

            if other == start {
                break;
            }

            length += if is_back { self.length_to(other, index) } else { self.length_to(index, other) };

            if !self.end(other).is_joined && self.line_of(other) != line {
                return length;
            }

            index = other;
        }

        f64::MAX
    }

    /// Joins what is still loose, or else gives it something to hold on to.
    fn join_rest(&mut self) {
        for index in 0..self.ends.len() {
            if self.ends[index].is_none_or(|end| end.is_used) {
                continue;
            }

            let End { before, after, .. } = *self.end(index);
            let to_before = if self.can_join_before(index) { self.length_to(before, index) } else { f64::MAX };
            let to_after = if self.can_join_after(index) { self.length_to(index, after) } else { f64::MAX };
            let line = self.line_of(index);
            let mut is_joined = false;

            for length in [to_before.min(to_after), to_before.max(to_after)] {
                if length == f64::MAX || length > self.joining.reach() {
                    break;
                }

                let is_back = length == to_before;
                let other = if is_back { before } else { after };
                let other_line = self.line_of(other);

                if line != other_line {
                    self.join(index, other, (line, other_line), is_back);
                    is_joined = true;
                    break;
                }
            }

            let End { free_before, free_after, .. } = *self.end(index);

            if is_joined || self.joining.anchor <= self.nothing {
                continue;
            }

            // Towards the nearest loose end, where the next line is likely to start.
            let to_before = self.length_to_loose(index, line, true);
            let to_after = self.length_to_loose(index, line, false);

            let is_back = if to_before < to_after && free_before > self.nothing {
                true
            } else if to_after < to_before && free_after > self.nothing {
                false
            } else {
                free_before > free_after
            };

            if (if is_back { free_before } else { free_after }) > self.nothing {
                self.hold_on(line, index, if is_back { before } else { after }, is_back);
            }
        }
    }

    /// Goes on from the end of one line along the contour to another.
    fn join(&mut self, start: usize, end: usize, (first, second): (usize, usize), is_back: bool) {
        let contour = &self.contours[self.end(start).contour];
        let (from, to) = (self.end(start).point, self.end(end).point);
        let mut path = std::mem::take(&mut self.lines[first]);
        let mut rest = std::mem::take(&mut self.lines[second]);

        if path.first() == Some(&contour.points[from]) {
            path.reverse();
        }

        if rest.last() == Some(&contour.points[to]) {
            rest.reverse();
        }

        contour.follow(&mut path, from, to, is_back);
        path.extend(rest.into_iter().skip(1));

        let (kept, joined) = (first.min(second), first.max(second));
        self.lines[kept] = path;
        self.joined_to[joined] = kept;

        // The ends in between cannot be used any more. As in OrcaSlicer, but for the last one.
        let (low, high) = if is_back { (end, start) } else { (start, end) };
        let mut between = self.end(low).after;

        if between != high {
            while self.end(between).after != high {
                let end = self.end_mut(between);
                end.use_before();
                end.use_after();
                between = end.after;
            }
        }

        self.end_mut(low).use_after();
        self.end_mut(high).use_before();
        self.end_mut(low).is_joined = true;
        self.end_mut(high).is_joined = true;
    }

    /// Draws a line on along the contour, as far as the anchor is long and the contour is free.
    fn hold_on(&mut self, line: usize, start: usize, end: usize, is_back: bool) {
        let half_width = 0.5 * self.joining.spacing;
        let first = *self.end(start);
        let free = if is_back { first.free_before } else { first.free_after };

        if first.is_used || free <= self.nothing {
            return;
        }

        let contour = &self.contours[first.contour];
        let is_at_start = self.lines[line].first() == Some(&contour.points[first.point]);
        let mut path = if is_at_start { Vec::new() } else { std::mem::take(&mut self.lines[line]) };
        let mut left = self.joining.anchor;

        if start == end {
            left = left.min(contour.length() - half_width).max(0.0).min(free);

            if left > self.nothing {
                contour.follow_some(&mut path, first.point, first.point, is_back, left);
            }

            self.end_mut(start).use_before();
            self.end_mut(start).use_after();
        } else {
            self.end_mut(start).is_used = true;
            let mut index = start;

            while index != end {
                let from = *self.end(index);
                let next = if is_back { from.before } else { from.after };
                let to = *self.end(next);
                let contour = &self.contours[first.contour];

                let length =
                    if is_back { contour.between(to.place, from.place) } else { contour.between(from.place, to.place) };

                left = left.min(if is_back { from.free_before } else { from.free_after });
                left = left.min(length - half_width).max(0.0);

                let is_last = length >= left;

                if !is_last {
                    contour.follow(&mut path, from.point, to.point, is_back);
                } else if left > self.nothing {
                    contour.follow_some(&mut path, from.point, to.point, is_back, left);
                }

                let rest = if is_last { length - left } else { 0.0 };
                let is_cut = !is_last || left > self.nothing;

                if is_back {
                    self.end_mut(index).use_before();
                } else {
                    self.end_mut(index).use_after();
                }

                if is_cut && is_back {
                    self.end_mut(next).cut_after(rest);
                } else if is_cut {
                    self.end_mut(next).cut_before(rest);
                }

                if is_last {
                    break;
                }

                left -= length;
                index = next;
            }
        }

        if is_at_start {
            path.reverse();
            path.append(&mut self.lines[line]);
        }

        self.lines[line] = path;
    }
}

/// A piece of a contour between an end and the next one: how long it is, and the end it starts at.
type Arc = (f64, usize);

struct Place {
    side: (usize, usize),
    part: f64,
    end: usize,
}

fn measure(contour: &mut Contour) {
    let points = &contour.points;
    let mut place = 0.0;
    contour.places = Vec::with_capacity(points.len() + 1);
    contour.places.push(place);

    for (index, point) in points.iter().enumerate() {
        place += point.distance_squared(points[(index + 1) % points.len()]).sqrt();
        contour.places.push(place);
    }
}

/// As a binary search, but on a list that need not be in order. OrcaSlicer's own way through it decides.
fn first_not<T>(items: &[T], is_before: impl Fn(&T) -> bool) -> usize {
    let (mut first, mut count) = (0, items.len());

    while count > 0 {
        let step = count / 2;

        if is_before(&items[first + step]) {
            first += step + 1;
            count -= step + 1;
        } else {
            count = step;
        }
    }

    first
}

/// The sides of a line without `length` at both of its ends.
fn shortened(line: &[Point], length: f64) -> Vec<(Vector, Vector)> {
    let Some((first, start, start_part)) = place_along(line.iter().copied(), length) else {
        return Vec::new();
    };

    let Some((last, end, end_part)) = place_along(line.iter().rev().copied(), length) else {
        return Vec::new();
    };

    let last = line.len() - 2 - last;
    let end_part = 1.0 - end_part;

    if first > last || (first == last && start_part >= end_part) {
        return Vec::new();
    }

    (first..=last)
        .map(|side| {
            (
                if side == first { start } else { place(line[side]) },
                if side == last { end } else { place(line[side + 1]) },
            )
        })
        .collect()
}

/// The side that is `distance` along a path, the place there, and how far along the side that is.
fn place_along(points: impl Iterator<Item = Point>, mut distance: f64) -> Option<(usize, Vector, f64)> {
    let mut before: Option<Vector> = None;

    for (index, point) in points.map(place).enumerate() {
        if let Some(before) = before {
            let along = minus(point, before);
            let length = square(along).sqrt();

            if length > distance {
                let part = distance / length;

                return Some((index - 1, plus(before, times(along, part)), part));
            }

            distance -= length;
        }

        before = Some(point);
    }

    None
}

/// Whether the boxes around both overlap, that around the line being larger by `margin`.
fn is_near(line: (Vector, Vector), side: (Vector, Vector), margin: f64) -> bool {
    [0, 1].into_iter().all(|axis| {
        let (low, high) = (line.0[axis].min(line.1[axis]) - margin, line.0[axis].max(line.1[axis]) + margin);

        !(high < side.0[axis].min(side.1[axis]) || low > side.0[axis].max(side.1[axis]))
    })
}

/// The part of a side that is within `radius` of a line, from its start on.
fn overlap(side: (Vector, Vector), line: (Vector, Vector), radius: f64, nothing: f64) -> Option<(f64, f64)> {
    let along = minus(side.1, side.0);
    let length = square(along);
    let line_along = minus(line.1, line.0);
    let line_length = square(line_along).sqrt();
    let middle = |(a, b): (Vector, Vector)| times(plus(a, b), 0.5);

    if length < nothing * nothing {
        let center = middle(side);

        let distance =
            if line_length > nothing { distance_squared(line, center) } else { square(minus(middle(line), center)) };

        return (distance < radius * radius).then(|| (0.0, length.sqrt()));
    }

    let (mut start, mut end) = (f64::MAX, -f64::MAX);

    let mut extend = |part: Option<(f64, f64)>| {
        if let Some((low, high)) = part {
            start = start.min(low);
            end = end.max(high);
        }
    };

    if line_length > nothing {
        extend(in_circle(line.0, radius * radius, side.0, along));
        extend(in_circle(line.1, radius * radius, side.0, along));

        let x = [line_along[0] / line_length, line_along[1] / line_length];
        let y = [-x[1], x[0]];
        let from = minus(side.0, line.0);

        extend(in_box([dot(from, x), dot(from, y)], [dot(along, x), dot(along, y)], line_length, radius));
    } else {
        // As in OrcaSlicer, which forgets to square it.
        extend(in_circle(middle(line), radius, side.0, along));
    }

    let length = length.sqrt();

    (start <= end).then_some((start * length, end * length))
}

/// The part of a line inside a circle.
fn in_circle(center: Vector, radius_squared: f64, start: Vector, along: Vector) -> Option<(f64, f64)> {
    let from = minus(start, center);
    let length = square(along);
    let (a, b) = (along[1], -along[0]);
    let c = -along[1] * from[0] + along[0] * from[1];
    let (x, y) = (-a * c, -b * c);
    let inside = radius_squared * length - c * c;

    if inside < 0.0 {
        return None;
    }

    let inside = inside.sqrt();
    let first = [(x + b * inside) / length, (y - a * inside) / length];
    let second = [(x - b * inside) / length, (y + a * inside) / length];
    let [first, second] = [first, second].map(|point| dot(minus(point, from), along) / length);
    let (low, high) = (first.min(second).max(0.0), first.max(second).min(1.0));

    (low <= high).then_some((low, high))
}

/// The part of a line inside a box from (0, -half) to (width, half).
fn in_box(start: Vector, along: Vector, width: f64, half: f64) -> Option<(f64, f64)> {
    let (mut first, mut last) = (0.0, 1.0);

    let sides = [
        (-along[0], -0.0 + start[0]),
        (along[0], width - start[0]),
        (-along[1], half + start[1]),
        (along[1], half - start[1]),
    ];

    for (speed, distance) in sides {
        if speed == 0.0 {
            if distance < 0.0 {
                return None;
            }

            continue;
        }

        let part = distance / speed;

        if speed < 0.0 {
            if part > last {
                return None;
            }

            first = part.max(first);
        } else {
            if part < first {
                return None;
            }

            last = part.min(last);
        }
    }

    Some((first, last))
}

fn distance_squared((a, b): (Vector, Vector), point: Vector) -> f64 {
    let (along, to) = (minus(b, a), minus(point, a));
    let length = square(along);
    let part = if length == 0.0 { 0.0 } else { dot(to, along) / length };

    if part <= 0.0 {
        square(to)
    } else if part >= 1.0 {
        square(minus(point, b))
    } else {
        square(minus(times(along, part), to))
    }
}

fn place(point: Point) -> Vector {
    [point.x as f64, point.y as f64]
}

fn cut_off(place: Vector) -> Point {
    Point::new(place[0] as i64, place[1] as i64)
}

fn plus(a: Vector, b: Vector) -> Vector {
    [a[0] + b[0], a[1] + b[1]]
}

fn minus(a: Vector, b: Vector) -> Vector {
    [a[0] - b[0], a[1] - b[1]]
}

fn times(a: Vector, factor: f64) -> Vector {
    [a[0] * factor, a[1] * factor]
}

fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn square(a: Vector) -> f64 {
    dot(a, a)
}

fn unit(a: Vector) -> Vector {
    let length = square(a);

    if length > 0.0 { a.map(|side| side / length.sqrt()) } else { a }
}
