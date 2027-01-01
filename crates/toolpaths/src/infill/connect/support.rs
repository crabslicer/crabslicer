// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/FillBase.cpp (connect_base_support).

//! Joins the upright lines of a support along the contours around them, so that it stands firmly: where a contour
//! reaches far from the lines, it is drawn as well.

use crabslicer_geometry::{Bounds, Point, Polygon};

use super::{Contour, Graph, Joining, Path, distance_squared, overlap, place, point_between};
use crate::shorten;

/// The lines end on the contours. `line_spacing` is how far apart they are, in units.
pub(in crate::infill) fn join_support_lines(
    lines: Vec<Path>,
    contours: &[Polygon],
    bounds: Bounds,
    joining: &Joining,
    line_spacing: f64,
) -> Vec<Path> {
    // What is taken of a contour is not limited here.
    let joining = Joining { anchor: 1e10, ..*joining };
    let half_width = 0.5 * joining.spacing;

    let mut support = Support {
        graph: Graph::new(lines, contours, bounds, &joining),
        half_width,
        line_spacing,
        trim: half_width * 0.3,
        done: Vec::new(),
    };

    support.mark_covered();
    support.draw_empty_contours();
    support.draw_between_touching_lines();
    support.extend_lines();
    support.join_upright();

    let arcs = support.measure_arcs();
    support.join_far_arcs(&arcs);
    support.join_in_zigzag();
    support.close_ends();
    support.add_branches(&arcs);
    support.add_loose_arcs(&arcs);

    let Support { graph, mut done, .. } = support;
    done.extend(graph.lines);
    done.retain(|path| path.len() > 1);

    done
}

/// The contour from the end of a line to the one beside it.
#[derive(Clone, Copy, Debug, Default)]
struct Arc {
    /// It leads to the other end of the same line.
    is_own: bool,

    /// How far it reaches from where it would be if it were straight. The further, the more it is needed.
    reach: f64,
}

/// Arc `2n` goes back from end `n`, and `2n + 1` on.
fn arc_of(end: usize, is_back: bool) -> usize {
    2 * end + usize::from(!is_back)
}

fn from_arc(arc: usize) -> (usize, bool) {
    (arc / 2, arc.is_multiple_of(2))
}

struct Support<'a> {
    graph: Graph<'a>,
    half_width: f64,
    line_spacing: f64,

    /// How much is left out where a line would run into another.
    trim: f64,

    /// Lines that are on their own.
    done: Vec<Path>,
}

impl Support<'_> {
    fn ends(&self) -> Vec<usize> {
        (0..self.graph.ends.len()).filter(|&end| self.graph.ends[end].is_some()).collect()
    }

    fn point(&self, index: usize) -> Point {
        let end = self.graph.end(index);

        self.graph.contours[end.contour].points[end.point]
    }

    fn beside(&self, index: usize, is_back: bool) -> usize {
        let end = self.graph.end(index);

        if is_back { end.before } else { end.after }
    }

    fn free(&self, index: usize, is_back: bool) -> f64 {
        let end = self.graph.end(index);

        if is_back { end.free_before } else { end.free_after }
    }

    fn is_cut(&self, index: usize, is_back: bool) -> bool {
        let end = self.graph.end(index);

        if is_back { end.is_cut_before } else { end.is_cut_after }
    }

    fn cut(&mut self, index: usize, is_back: bool, left: f64) {
        let end = self.graph.end_mut(index);

        if is_back { end.cut_before(left) } else { end.cut_after(left) }
    }

    fn can_take(&self, index: usize, is_back: bool) -> bool {
        !self.graph.end(index).is_used && self.free(index, is_back) > self.graph.nothing
    }

    /// Marks contours that lie under a line all the way to the next one.
    fn mark_covered(&mut self) {
        for index in self.ends() {
            for is_back in [false, true] {
                if self.can_take(index, is_back) {
                    if !self.is_covered(index, is_back) {
                        continue;
                    }

                    if !self.is_cut(index, is_back) {
                        self.cut(self.beside(index, is_back), !is_back, 0.0);
                    }
                }

                self.cut(index, is_back, 0.0);
            }
        }
    }

    fn is_covered(&self, index: usize, is_back: bool) -> bool {
        let end = self.graph.end(index);
        let contour = &self.graph.contours[end.contour];
        let line = &self.graph.lines[index / 2];
        let line = (place(line[0]), place(line[line.len() - 1]));
        let radius = 0.5 * (self.graph.joining.spacing + self.graph.nothing);
        let free = self.free(index, is_back);
        let last = self.graph.end(self.beside(index, is_back)).point;
        let distance_to = |point: usize| contour.distance(end.point, point, is_back);
        let mut point = end.point;

        while point != last {
            let next = contour.next(point, is_back);
            let to = place(contour.points[next]);

            if distance_squared(line, to) >= radius * radius {
                let covered = overlap((place(contour.points[point]), to), line, radius, self.graph.nothing);
                let leaves_at = distance_to(point) + covered.map_or(0.0, |(_, end)| end);

                if leaves_at < free {
                    return false;
                }
            }

            if distance_to(next) >= free {
                break;
            }

            point = next;
        }

        true
    }

    /// Contours on which no line ends are walls of their own.
    fn draw_empty_contours(&mut self) {
        let mut has_ends = vec![false; self.graph.contours.len()];
        self.graph.ends.iter().flatten().for_each(|end| has_ends[end.contour] = true);

        for (contour, has_ends) in self.graph.contours.iter().zip(has_ends) {
            if has_ends || contour.length() <= self.trim + 0.5 * self.line_spacing {
                continue;
            }

            let mut path = contour.points.clone();
            path.extend(contour.points.first());
            shorten(&mut path, self.trim);

            if path.len() > 1 {
                self.done.push(path);
            }
        }
    }

    /// Where a contour touches a line, leaves it, and comes back to it or to the next one, what is between is drawn.
    fn draw_between_touching_lines(&mut self) {
        for index in self.ends() {
            let end = *self.graph.end(index);
            let after = *self.graph.end(end.after);

            if !end.is_cut_after || !after.is_cut_before {
                continue;
            }

            let x = self.point(index).x;
            let [near, far] = [self.half_width, self.line_spacing - self.half_width];

            // Cut off as sums, and not rounded.
            let moved = |by: f64| (x as f64 + by) as i64;
            let band = if index.is_multiple_of(2) { (moved(near), moved(far)) } else { (moved(-far), moved(-near)) };

            let contour = &self.graph.contours[end.contour];
            let mut from = end.place + end.free_after;
            let mut to = after.place - after.free_before;

            if from >= contour.length() {
                from -= contour.length();
            }

            if to < 0.0 {
                to += contour.length();
            }

            trace_in_band(contour, band, (from, to), 0.5 * self.line_spacing, &mut self.done);
        }
    }

    /// Lets lines run on along contours that go almost the same way.
    fn extend_lines(&mut self) {
        for index in self.ends() {
            let back = self.extension(index, true);
            let on = self.extension(index, false);

            // As in OrcaSlicer, which means to take the longer one.
            let Some((point, length, is_back)) =
                back.map(|(point, length)| (point, length, true)).or(on.map(|(point, length)| (point, length, false)))
            else {
                continue;
            };

            let end = *self.graph.end(index);
            let contour = &self.graph.contours[end.contour];
            let path = &mut self.graph.lines[index / 2];
            let is_first = index.is_multiple_of(2);

            if is_first {
                path.reverse();
            }

            contour.follow(path, end.point, point, is_back);

            if is_first {
                path.reverse();
            }

            self.graph.end_mut(index).point = point;

            let cut_other_side = |support: &mut Self| {
                support.cut(index, !is_back, 0.0);
                let other = support.beside(index, !is_back);
                let other = support.graph.end_mut(other);

                if is_back {
                    other.is_cut_before = true;
                } else {
                    other.is_cut_after = true;
                }
            };

            if !is_back {
                cut_other_side(self);
            }

            let beside = self.beside(index, is_back);

            let left = if self.is_cut(index, is_back) {
                self.free(index, is_back) - length
            } else {
                let contour = &self.graph.contours[end.contour];
                let left = contour.distance(point, self.graph.end(beside).point, is_back);
                let beside = self.graph.end_mut(beside);

                if is_back {
                    beside.free_after = left;
                } else {
                    beside.free_before = left;
                }

                left
            };

            let end = self.graph.end_mut(index);

            if is_back {
                end.free_before = left;
                cut_other_side(self);
            } else {
                end.free_after = left;
            }
        }
    }

    /// The last point that is still close to the line if that goes on, and how far that is along the contour.
    fn extension(&self, index: usize, is_back: bool) -> Option<(usize, f64)> {
        let end = self.graph.end(index);
        let beside = self.beside(index, is_back);
        let from = self.point(index);

        if from.x == self.point(beside).x {
            return None;
        }

        let most_aside = (self.line_spacing * 0.33) as i64;
        let least_length = (self.line_spacing * 0.5) as i64;
        let contour = &self.graph.contours[end.contour];
        let last = self.graph.end(beside).point;
        let mut point = end.point;
        let mut next = contour.next(point, is_back);

        while next != last && (contour.points[next].x - from.x).abs() <= most_aside {
            point = next;
            next = contour.next(next, is_back);
        }

        let up = contour.points[point].y - from.y;
        let length = if index.is_multiple_of(2) { -up } else { up };
        let along = contour.distance(end.point, point, is_back);

        (point != end.point && length > least_length && along < self.free(index, is_back)).then_some((point, along))
    }

    /// Takes the contour from an end to the next one, or from that back to this one. Where it can't be taken whole, it
    /// is added to the line that it starts at.
    fn take(&mut self, first: usize, is_from_first: bool) {
        let second = self.graph.end(first).after;
        let (start, end) = if is_from_first { (first, second) } else { (second, first) };

        if self.graph.end(start).is_used {
            return;
        }

        let (own, others) = (self.graph.line_of(first), self.graph.line_of(second));
        let mut is_limited = self.is_cut(start, !is_from_first);

        // A ring, or a line that ends on the side of another, stops right before it gets there.
        if !is_limited && (own == others || first ^ 1 == second || self.graph.end(end).is_used) {
            let length = if first == second {
                self.graph.contours[self.graph.end(first).contour].length()
            } else {
                self.graph.length_to(first, second)
            };

            let left = (length - self.trim - self.graph.nothing).max(0.0);
            self.graph.end_mut(first).cut_after(if is_from_first { left } else { 0.0 });
            self.graph.end_mut(second).cut_before(if is_from_first { 0.0 } else { left });
            is_limited = true;
        }

        if is_limited {
            self.graph.hold_on(if is_from_first { own } else { others }, start, end, !is_from_first);
        } else {
            self.graph.join(first, second, (own, others), false);
        }
    }

    /// Takes the contour on one side of an end.
    fn take_from(&mut self, index: usize, is_back: bool) {
        if is_back { self.take(self.beside(index, true), false) } else { self.take(index, true) }
    }

    /// Joins ends that are right above each other.
    fn join_upright(&mut self) {
        let least_length = 1.3 * self.line_spacing;

        for index in self.ends() {
            if self.graph.end(index).is_used {
                continue;
            }

            let is_open = |is_back: bool| {
                let beside = self.beside(index, is_back);

                self.can_take(index, is_back)
                    && self.point(index).x == self.point(beside).x
                    && !self.graph.end(beside).is_used
                    && beside != index ^ 1
            };

            let end = self.graph.end(index);

            let is_back_better =
                if end.is_cut_before == end.is_cut_after { end.free_before > end.free_after } else { end.is_cut_after };

            let is_back = match (is_open(true), is_open(false)) {
                (true, true) => is_back_better,
                (false, false) => continue,
                (can_go_back, _) => can_go_back,
            };

            if !self.is_cut(index, is_back) || self.free(index, is_back) > least_length {
                self.take_from(index, is_back);
            }
        }
    }

    fn measure_arcs(&self) -> Vec<Arc> {
        let mut arcs = vec![Arc::default(); 2 * self.graph.ends.len()];

        for index in self.ends() {
            for is_back in [true, false] {
                let free = self.free(index, is_back);

                arcs[arc_of(index, is_back)] = Arc {
                    is_own: self.beside(index, is_back) == index ^ 1,
                    reach: if free > self.graph.nothing {
                        reach(&self.arc(index, is_back, self.is_cut(index, is_back).then_some(free)))
                    } else {
                        0.0
                    },
                };
            }
        }

        arcs
    }

    /// From an end along the contour to the one beside it, or no further than `length`.
    fn arc(&self, index: usize, is_back: bool, length: Option<f64>) -> Path {
        let (start, end) = (self.graph.end(index), self.graph.end(self.beside(index, is_back)));
        let contour = &self.graph.contours[start.contour];
        let mut path = vec![contour.points[start.point]];

        match length {
            Some(length) => contour.follow_some(&mut path, start.point, end.point, is_back, length),
            None => contour.follow(&mut path, start.point, end.point, is_back),
        }

        path
    }

    /// Joins lines along contours that reach far out, where the other way would not.
    fn join_far_arcs(&mut self, arcs: &[Arc]) {
        let [low, high] = [1.3, 2.0].map(|times| self.line_spacing * times);
        let mut chosen = Vec::new();

        for index in self.ends() {
            if self.graph.end(index).is_used {
                continue;
            }

            let sides = [true, false].map(|is_back| arc_of(index, is_back));
            let [before, after] = sides.map(|arc| arcs[arc].reach);
            let (least, most) = (before.min(after), before.max(after));

            // Either of them will do.
            if most < low || least > high || (most - least) / most < 0.25 {
                continue;
            }

            chosen.extend(sides.into_iter().filter(|&arc| arcs[arc].reach > low));
        }

        chosen.sort_by(|&a, &b| arcs[b].reach.total_cmp(&arcs[a].reach));

        for (index, is_back) in chosen.into_iter().map(from_arc) {
            if !self.graph.end(index).is_used {
                self.take_from(index, is_back);
            }
        }
    }

    fn are_joined(&self, index: usize, is_back: bool) -> bool {
        self.graph.line_of(index) == self.graph.line_of(self.beside(index, is_back))
    }

    /// Joins what is left from one line to the next, there and back.
    fn join_in_zigzag(&mut self) {
        for index in self.ends() {
            let is_back = !index.is_multiple_of(2);

            if !self.graph.end(index).is_used && !self.are_joined(index, is_back) {
                self.take_from(index, is_back);
            }
        }
    }

    /// Goes round from one end of a line to its other one.
    fn close_ends(&mut self) {
        for index in self.ends() {
            for is_back in [true, false] {
                if self.beside(index, is_back) == index ^ 1 && self.can_take(index, is_back) {
                    self.take_from(index, is_back);
                }
            }
        }
    }

    /// Lets lines end on the side of others, those with the furthest way around first.
    fn add_branches(&mut self, arcs: &[Arc]) {
        let far = self.line_spacing * 2.0;
        let sides = self.ends().into_iter().flat_map(|index| [(index, true), (index, false)]);
        let mut open: Vec<_> = sides.filter(|&(index, is_back)| self.can_take(index, is_back)).collect();
        let reach = |&(index, is_back): &(usize, bool)| arcs[arc_of(index, is_back)].reach;
        open.sort_by(|a, b| reach(b).total_cmp(&reach(a)));

        for (index, is_back) in open {
            let is_far = reach(&(index, is_back)) > far;

            if self.can_take(index, is_back) && (is_far || !self.are_joined(index, is_back)) {
                self.take_from(index, is_back);
            }
        }
    }

    /// Draws contours that reach very far out, or around the end of a line, also where the lines are joined already.
    fn add_loose_arcs(&mut self, arcs: &[Arc]) {
        for index in self.ends() {
            for is_back in [true, false] {
                let arc = arcs[arc_of(index, is_back)];
                let least = if arc.is_own { 0.5 } else { 3.0 } * self.line_spacing;
                let is_free = |support: &Self| support.free(index, is_back) > support.graph.nothing;

                if !is_free(self) || arc.reach <= least {
                    continue;
                }

                if !self.is_cut(index, is_back) {
                    self.cut(index, is_back, self.free(index, is_back) - self.half_width);
                    self.cut(self.beside(index, is_back), !is_back, 0.0);
                }

                if !is_free(self) {
                    continue;
                }

                let mut path = self.arc(index, is_back, Some(self.free(index, is_back)));
                self.cut(index, is_back, 0.0);
                path.reverse();
                shorten(&mut path, self.half_width);
                path.reverse();
                self.done.push(path);
            }
        }
    }
}

impl Contour {
    /// How far it is from one point to another, on or back.
    fn distance(&self, from: usize, to: usize, is_back: bool) -> f64 {
        let (from, to) = if is_back { (to, from) } else { (from, to) };

        self.between(self.places[from], self.places[to])
    }
}

/// How far a path goes above or below both of its ends, or away from the line between them.
fn reach(path: &[Point]) -> f64 {
    let (first, last) = (path[0], path[path.len() - 1]);
    let (low, high) = (first.y.min(last.y), first.y.max(last.y));
    let line = (place(first), place(last));

    path.iter().fold(0.0, |reach: f64, point| {
        reach.max(distance_squared(line, place(*point)).sqrt()).max((point.y - high).max(low - point.y) as f64)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Within,
}

/// Draws the parts of a contour between two places that are inside an upright band, and longer than `least_length`.
fn trace_in_band(contour: &Contour, band: (i64, i64), (from, to): (f64, f64), least_length: f64, done: &mut Vec<Path>) {
    let (points, places) = (&contour.points, &contour.places);
    let count = points.len();
    let first_from = |place: f64| places.partition_point(|&other| other < place).min(count);

    let mut first = first_from(from);

    if places[first] != from {
        first = first.saturating_sub(1);
    }

    let (first, last) = (first % count, first_from(to) % count);

    let start = {
        let (low, high) = (places[first], places[first + 1]);

        point_between(points[first], points[(first + 1) % count], (from - low) / (high - low))
    };

    // Before the first place is the last one, which is the whole length, as in OrcaSlicer.
    let end = {
        let before = if last == 0 { count } else { last - 1 };
        let previous = if last == 0 { count - 1 } else { last - 1 };
        let (low, high) = (places[last], places[before]);

        point_between(points[last], points[previous], (to - low) / (high - low))
    };

    let side = |point: Point| match point.x {
        x if x < band.0 => Side::Left,
        x if x > band.1 => Side::Right,
        _ => Side::Within,
    };

    let mut trace = Trace { band, least_length, path: Vec::new(), left_at: 0, done };
    let (mut point, mut own_side) = (start, side(start));

    if own_side == Side::Within {
        trace.path.push(start);
    }

    let mut index = first;

    while index != last {
        index = (index + 1) % count;

        let next = if index == last { end } else { points[index] };
        let next_side = side(next);

        match (own_side, next_side) {
            (Side::Within, Side::Within) => trace.path.push(next),
            (Side::Within, _) => {
                trace.leave(point, next, next_side);
                trace.add_outside(next);
            }
            (_, Side::Within) => {
                trace.enter(point, next, own_side);
                trace.path.push(next);
            }
            _ if own_side == next_side => trace.add_outside(next),
            _ => {
                trace.enter(point, next, own_side);
                trace.leave(point, next, next_side);
            }
        }

        (point, own_side) = (next, next_side);
    }

    trace.finish();
}

struct Trace<'a> {
    band: (i64, i64),
    least_length: f64,
    path: Path,

    /// How many points there were when the contour last left the band, or 0 inside it.
    left_at: usize,
    done: &'a mut Vec<Path>,
}

impl Trace<'_> {
    fn on_border(&self, a: Point, b: Point, side: Side) -> Point {
        let x = if side == Side::Left { self.band.0 } else { self.band.1 };
        let up = (x - a.x) as f64 * (b.y - a.y) as f64 / (b.x - a.x) as f64;

        Point::new(x, a.y + up as i64)
    }

    fn add_outside(&mut self, point: Point) {
        if self.left_at > 0 {
            self.path.push(point);
        }
    }

    fn leave(&mut self, a: Point, b: Point, side: Side) {
        self.left_at = self.path.len();
        self.path.push(self.on_border(a, b, side));
    }

    fn enter(&mut self, a: Point, b: Point, side: Side) {
        let point = self.on_border(a, b, side);

        if self.left_at == 0 {
            self.path.push(point);

            return;
        }

        if (side == Side::Left) == (point.y < self.path[self.left_at].y) {
            self.path.remove(self.left_at);
        } else {
            self.finish();
            self.path.push(point);
        }

        self.left_at = 0;
    }

    /// Ends the path where the contour left the band. As in OrcaSlicer, one that ends inside it is dropped.
    fn finish(&mut self) {
        /// In units, squared. Closer than this, one path goes on from another.
        const CLOSE: f64 = 100.0;

        let mut path = std::mem::take(&mut self.path);
        path.truncate(self.left_at);

        let Some(&first) = path.first() else {
            return;
        };

        match self.done.last_mut() {
            Some(last) if last.last().is_some_and(|last| last.distance_squared(first) < CLOSE) => {
                last.extend_from_slice(&path[1..]);
            }
            _ if crabslicer_geometry::path_length(&path) > self.least_length => self.done.push(path),
            _ => {}
        }
    }
}
