// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Arachne/SkeletalTrapezoidation.cpp.

//! Lines whose width varies, so that they fill what lies between outlines.
//!
//! The skeleton runs along the middle. Its central parts, where two sides face each other, say how many lines lie
//! beside each other; where that number changes, lines become narrower or wider over some length until one more or one
//! fewer fits as well. From the middle the lines are carried to the sides, and joined quad by quad.

use crabslicer_geometry::{Point, Polygon, math};
use crabslicer_voronoi::{Cell, Diagram, NONE as NO_VERTEX};

use super::beading::Strategy;
use super::diagram::{
    Inside, Sides, diagram_of, inside_of_corner, inside_of_side, place, points_between, points_on_parabola,
};
use super::graph::{Graph, NONE, Transition, TransitionEnd};
use super::plane::{is_within, length, minus, part_of, plus};

pub struct Settings<'a> {
    pub strategy: &'a Strategy,

    /// How long the straight pieces are that stand for a curve.
    pub step_size: i64,

    /// Changes closer together than this may go.
    pub filter_distance: i64,

    /// As long as lines become no more than this wider or narrower by that.
    pub filter_deviation: i64,
}

impl Settings<'_> {
    /// So many hundredths of a millimetre.
    pub fn hundredths(&self, count: i64) -> i64 {
        count * self.strategy.hundredth
    }
}

/// The skeleton of outlines, with how many lines lie where. It is empty if their diagram cannot be made.
pub fn skeleton_of(outlines: &[Polygon], settings: &Settings) -> Graph {
    let sides = Sides::new(outlines);

    let Some(diagram) = diagram_of(&sides) else {
        return Graph::default();
    };

    let graph = Builder::new(&sides, &diagram, settings).build();

    let mut counts = Counts { graph, settings, known: 0 };
    counts.find_central();
    counts.count_lines();
    counts.fill_short_gaps();
    counts.find_transitions();
    counts.filter_transitions();
    counts.end_transitions();
    counts.split_at_ends();

    counts.graph
}

/// Makes the graph from the diagram.
struct Builder<'a> {
    sides: &'a Sides,
    diagram: &'a Diagram,
    settings: &'a Settings<'a>,
    graph: Graph,

    /// For each edge of the diagram the last of its pieces.
    pieces: Vec<usize>,

    /// For each vertex of the diagram.
    nodes: Vec<usize>,
}

impl<'a> Builder<'a> {
    fn new(sides: &'a Sides, diagram: &'a Diagram, settings: &'a Settings<'a>) -> Self {
        Self {
            sides,
            diagram,
            settings,
            graph: Graph::default(),
            pieces: vec![NONE; diagram.edges.len()],
            nodes: vec![NONE; diagram.vertices.len()],
        }
    }

    fn build(mut self) -> Graph {
        for cell in &self.diagram.cells {
            if let Some(inside) = self.inside_of(cell) {
                self.add_cell(&inside);
            }
        }

        self.graph.end_front();
        self.separate_nodes();
        self.graph.collapse_small_edges();

        for edge in self.graph.all_edges() {
            if self.graph[edge].previous == NONE {
                let from = self.graph[edge].from;
                self.graph.node_mut(from).edge = edge;
            }
        }

        self.graph
    }

    fn inside_of(&self, cell: &Cell) -> Option<Inside> {
        if cell.edge == NO_VERTEX {
            None
        } else if cell.is_of_point() {
            inside_of_corner(self.diagram, cell, self.sides)
        } else {
            inside_of_side(self.diagram, cell, self.sides.side(cell.segment))
        }
    }

    fn add_cell(&mut self, inside: &Inside) {
        let side = (inside.start, inside.end);
        let mut last = self.add_edge(inside.first, NONE, side);
        let start = self.nodes[self.diagram.edges[inside.first].start];

        if start != NONE {
            self.graph.node_mut(start).radius = 0;
        }

        last = self.graph.add_rib(last, side);
        let mut edge = self.diagram.edges[inside.first].next;

        while edge != inside.last {
            last = self.add_edge(edge, last, side);
            last = self.graph.add_rib(last, side);
            edge = self.diagram.edges[edge].next;
        }

        last = self.add_edge(edge, last, side);
        let end = self.graph[last].to;
        self.graph.node_mut(end).radius = 0;
    }

    /// Adds the pieces of an edge of the diagram after `last`, with ribs between them.
    fn add_edge(&mut self, edge: usize, mut last: usize, side: (Point, Point)) -> usize {
        let end = self.diagram.end(edge);
        let mut twin = self.pieces[self.diagram.edges[edge].twin];

        if twin != NONE {
            // The same pieces as on the other side, backwards.
            loop {
                let (from, to) = (self.graph[twin].to, self.graph[twin].from);
                let piece = self.graph.add_edge(from, to);
                self.graph.join(piece, twin);
                self.graph.node_mut(from).edge = piece;
                self.link(last, piece);
                last = piece;

                if to == self.nodes[end] {
                    return last;
                }

                // Back over the two ribs between this piece and the one before it.
                let rib = self.graph[twin].previous;
                let next = if rib == NONE { NONE } else { self.graph[self.graph[rib].twin].previous };

                if next == NONE {
                    return last;
                }

                last = self.graph.add_rib(last, side);
                twin = next;
            }
        }

        let points = self.points_along(edge);
        let start = self.diagram.edges[edge].start;
        let mut from = if last == NONE { self.node_of(start) } else { self.graph[last].to };

        for (index, &point) in points.iter().enumerate().skip(1) {
            let is_last = index + 1 == points.len();
            let to = if is_last { self.node_of(end) } else { self.graph.add_node(point) };
            let piece = self.graph.add_edge(from, to);
            self.graph.node_mut(from).edge = piece;
            self.link(last, piece);
            last = piece;
            from = to;

            if !is_last {
                last = self.graph.add_rib(last, side);
            }
        }

        self.pieces[edge] = last;

        last
    }

    fn link(&mut self, last: usize, piece: usize) {
        if last != NONE {
            self.graph.link(last, piece);
        }
    }

    fn node_of(&mut self, vertex: usize) -> usize {
        if self.nodes[vertex] == NONE {
            self.nodes[vertex] = self.graph.add_node(place(self.diagram, vertex));
        }

        self.nodes[vertex]
    }

    fn points_along(&self, edge: usize) -> Vec<Point> {
        let Diagram { cells, edges, .. } = self.diagram;
        let (left, right) = (&cells[edges[edge].cell], &cells[edges[edges[edge].twin].cell]);
        let ends = (place(self.diagram, edges[edge].start), place(self.diagram, self.diagram.end(edge)));
        let (step_size, angle) = (self.settings.step_size, self.settings.strategy.angle);

        match (left.is_of_point(), right.is_of_point()) {
            _ if !edges[edge].is_primary => vec![ends.0, ends.1],
            (false, false) => vec![ends.0, ends.1],
            (true, true) => {
                let points = (self.sides.point_of(left), self.sides.point_of(right));

                points_between(points, ends, step_size, angle.into())
            }
            (is_left, _) => {
                let (point, side) = if is_left { (left, right) } else { (right, left) };
                let side = self.sides.side(side.segment);

                points_on_parabola(self.sides.point_of(point), side, ends, step_size, angle)
            }
        }
    }

    /// Gives every quad that starts where others do its own node.
    fn separate_nodes(&mut self) {
        let mut is_known = vec![false; self.graph.node_places()];

        for edge in self.graph.all_edges() {
            let from = self.graph[edge].from;

            if self.graph[edge].previous == NONE && std::mem::replace(&mut is_known[from], true) {
                self.graph.split_node(edge);
            }
        }
    }
}

/// Finds out how many lines lie where.
struct Counts<'a> {
    graph: Graph,
    settings: &'a Settings<'a>,

    /// How many transitions there have been.
    known: usize,
}

impl Counts<'_> {
    fn strategy(&self) -> &Strategy {
        self.settings.strategy
    }

    /// Edges are central where the outlines go apart less than in a corner.
    fn find_central(&mut self) {
        let least = self.strategy().transition_thickness(0) / 2;
        let cap = math::sin(self.strategy().angle() * 0.5) as f32;

        for edge in self.graph.all_edges() {
            let twin = self.graph[edge].twin;
            let (from, to) = (self.graph.from(edge).radius, self.graph.to(edge).radius);

            let is_central = match self.graph[twin].is_central {
                Some(is_central) => is_central,
                None => {
                    !self.graph[edge].is_rib
                        && from.max(to) >= least
                        && ((to - from).abs() as f32) < self.graph.length(edge) as f32 * cap
                }
            };

            self.graph[edge].is_central = Some(is_central);
        }

        // OrcaSlicer would now leave out short ends, but never does: it only looks for them where there is both a peak
        // and none.
    }

    fn best_count(&self, node: usize) -> i64 {
        self.strategy().best_count(self.graph.node(node).radius * 2)
    }

    fn count_lines(&mut self) {
        for edge in self.graph.all_edges() {
            if self.graph.is_central(edge) {
                let to = self.graph[edge].to;
                self.graph.node_mut(to).lines = self.best_count(to);
            }
        }

        for node in self.graph.all_nodes() {
            if self.graph.is_peak(node, false) {
                self.graph.node_mut(node).lines = self.best_count(node);
            }
        }
    }

    fn is_end_of_central(&self, edge: usize) -> bool {
        self.graph.is_central(edge) && !self.graph.onward(edge).any(|next| self.graph.is_central(next))
    }

    /// Makes short ways between central parts central as well.
    fn fill_short_gaps(&mut self) {
        let most = self.settings.hundredths(40);

        for edge in self.graph.all_edges() {
            if self.is_end_of_central(edge) {
                self.fill_gap(edge, self.graph.to(edge).lines, 0, most);
            }
        }
    }

    fn fill_gap(&mut self, edge: usize, lines: i64, travelled: i64, most: i64) -> bool {
        let radius = self.graph.to(edge).radius;
        let least = self.settings.hundredths(1);

        let upward = self.graph.onward(edge).find(|&next| {
            let (from, to) = (self.graph.from(next), self.graph.to(next));

            to.radius >= radius || is_within(minus(to.point, from.point), least)
        });

        let Some(next) = upward else {
            return false;
        };

        let travelled = travelled + self.graph.length(next);
        let (to, lines_there) = (self.graph[next].to, self.graph.to(next).lines);

        let is_filled = if lines_there == lines {
            true
        } else if lines_there < 0 {
            self.fill_gap(next, lines, travelled, most)
        } else {
            travelled < most && (lines_there - lines).abs() == 1
        };

        if is_filled {
            let (twin, lines) = (self.graph[next].twin, self.best_count(to));
            self.graph[next].is_central = Some(true);
            self.graph[twin].is_central = Some(true);
            let node = self.graph.node_mut(to);
            node.lines = lines;
            node.transition_ratio = 0.0;
        }

        is_filled
    }

    /// Finds where along central edges the number of lines changes.
    fn find_transitions(&mut self) {
        for edge in self.graph.all_edges() {
            let (from, to) = (self.graph.from(edge), self.graph.to(edge));
            let (start, end, lower, upper) = (from.radius, to.radius, from.lines, to.lines);

            if !self.graph.is_central(edge) || start >= end {
                continue;
            }

            let length = self.graph.length(edge);

            for lines in lower..upper {
                let thickness = self.strategy().transition_thickness(lines);
                let radius = (thickness / 2).min(end).max(start);
                let place = length * (radius - start) / (end - start);

                self.graph[edge].transitions.push(Transition { id: self.known, place, lines, radius });
                self.known += 1;
            }
        }
    }

    /// Leaves out changes that are soon undone.
    fn filter_transitions(&mut self) {
        for edge in self.graph.all_edges() {
            let length = self.graph.length(edge);
            let twin = self.graph[edge].twin;
            let most = self.settings.filter_distance;

            let Some(&last) = self.graph[edge].transitions.last() else {
                continue;
            };

            let undone = self.undone_near(edge, last, length - last.place, most, true);
            let mut is_undone = !undone.is_empty();

            for (other, id) in undone {
                self.change_lines(edge, last.lines + 1, last.lines);
                self.graph[other].transitions.retain(|transition| transition.id != id);
            }

            let rest = 1.0 - f64::from(self.strategy().anchor(last.lines));
            let most_rest = (rest * self.strategy().transitioning_length(last.lines) as f64) as i64;
            is_undone |= self.ends_soon(edge, length - last.place, most_rest, last.lines);

            if is_undone {
                self.graph[edge].transitions.pop();
            }

            let Some(&first) = self.graph[edge].transitions.first() else {
                continue;
            };

            let undone = self.undone_near(twin, first, first.place, most, false);
            let mut is_undone = !undone.is_empty();

            for (other, id) in undone {
                self.change_lines(twin, first.lines, first.lines + 1);
                self.graph[other].transitions.retain(|transition| transition.id != id);
            }

            let length = self.strategy().transitioning_length(first.lines);
            let most_rest = (self.strategy().anchor(first.lines) * length as f32) as i64;
            is_undone |= self.ends_soon(twin, first.place, most_rest, first.lines + 1);

            if is_undone && !self.graph[edge].transitions.is_empty() {
                self.graph[edge].transitions.remove(0);
            }
        }
    }

    /// The transitions after `edge` that undo `origin`, if they do so in every direction.
    fn undone_near(
        &self,
        edge: usize,
        origin: Transition,
        travelled: i64,
        most: i64,
        is_upward: bool,
    ) -> Vec<(usize, usize)> {
        let mut undone = Vec::new();

        if travelled > most {
            return undone;
        }

        for next in self.graph.onward(edge).filter(|&next| self.graph.is_central(next)) {
            let length = self.graph.length(next);
            let is_aligned = self.graph.is_upward(next);
            let aligned = if is_aligned { next } else { self.graph[next].twin };
            let count = undone.len();

            // It is spread over one line or over two.
            let deviation = (origin.radius - self.graph.from(next).radius).abs() * 2;
            let is_odd = (origin.lines % 2 != 0) == is_upward;
            let deviation = if is_odd { deviation } else { deviation / 2 };

            // OrcaSlicer looks at the others all the same, but keeps none.
            if deviation > self.settings.filter_deviation {
                return Vec::new();
            }

            for transition in &self.graph[aligned].transitions {
                let place = if is_aligned { transition.place } else { length - transition.place };

                if travelled + place < most && transition.lines == origin.lines {
                    undone.push((aligned, transition.id));
                }
            }

            if undone.len() == count {
                let further = self.undone_near(next, origin, travelled + length, most, is_upward);

                if further.is_empty() {
                    return Vec::new();
                }

                undone.extend(further);
            }
        }

        undone
    }

    /// Changes the number of lines from here on, as far as it is `from`.
    fn change_lines(&mut self, edge: usize, from: i64, to: i64) {
        let node = self.graph[edge].to;

        if self.graph.node(node).lines != from {
            return;
        }

        self.graph.node_mut(node).lines = to;
        let central: Vec<usize> = self.graph.onward(edge).filter(|&next| self.graph.is_central(next)).collect();

        for next in central {
            self.change_lines(next, from, to);
        }
    }

    /// Whether the central part ends before a change would. Then it has `lines` lines up to there.
    fn ends_soon(&mut self, edge: usize, travelled: i64, most: i64, lines: i64) -> bool {
        if travelled > most {
            return false;
        }

        let central: Vec<usize> = self.graph.onward(edge).filter(|&next| self.graph.is_central(next)).collect();
        let mut does_end = central.is_empty() && travelled < most;

        for next in central {
            does_end |= self.ends_soon(next, travelled + self.graph.length(next), most, lines);
        }

        if does_end {
            let to = self.graph[edge].to;
            self.graph.node_mut(to).lines = lines;
        }

        does_end
    }

    /// Finds where each change starts and ends.
    fn end_transitions(&mut self) {
        for edge in self.graph.all_edges() {
            for Transition { place, lines, .. } in self.graph[edge].transitions.clone() {
                let twin = self.graph[edge].twin;
                let whole = self.strategy().transitioning_length(lines);
                let anchor = self.strategy().anchor(lines);
                let (start, half) = (self.graph.length(edge) - place, (anchor * whole as f32) as i64);
                let ratio = anchor.into();

                self.end_transition(twin, (start, start + half), half, (ratio, 0.0), lines);

                let half = ((1.0 - f64::from(anchor)) * whole as f64) as i64;

                self.end_transition(edge, (place, place + half), half, (ratio, 1.0), lines);
            }
        }
    }

    /// Goes on from `start` to `end` along an edge and those after it. Gives whether it only went down.
    fn end_transition(
        &mut self,
        edge: usize,
        (start, end): (i64, i64),
        half: i64,
        (from_ratio, to_ratio): (f64, f64),
        lines: i64,
    ) -> bool {
        if !self.graph.is_central(edge) {
            return false;
        }

        let length = self.graph.length(edge);
        let is_upward = to_ratio > from_ratio;

        if end <= length {
            let (upward, place) =
                if self.graph.is_upward(edge) { (edge, end) } else { (self.graph[edge].twin, length - end) };

            let ends = &mut self.graph[upward].ends;
            let is_first = ends.first().is_none_or(|first| place < first.place);

            ends.insert(
                if is_first { 0 } else { ends.len() },
                TransitionEnd { place, lines, is_lower: to_ratio == 0.0 },
            );

            return false;
        }

        let left = end - length;
        let ratio = (to_ratio - (from_ratio - to_ratio) * left as f64 / (start - end) as f64) as f32;
        let central: Vec<usize> = self.graph.onward(edge).filter(|&next| self.graph.is_central(next)).collect();
        let (mut only_goes_down, mut has_gone_on) = (true, false);

        for &next in &central {
            // After a junction of several, this may be back in the direction of fewer lines.
            if central.len() > 1 && is_upward && self.goes_down(next, 0, left + half, lines) {
                continue;
            }

            only_goes_down &= self.end_transition(next, (0, left), half, (ratio.into(), to_ratio), lines);
            has_gone_on = true;
        }

        if !is_upward || (has_gone_on && !only_goes_down) {
            let to = self.graph[edge].to;
            let node = self.graph.node_mut(to);
            node.transition_ratio = ratio;
            node.lines = lines;
        }

        only_goes_down
    }

    /// Whether there are only fewer lines along an edge and those after it.
    fn goes_down(&self, edge: usize, travelled: i64, most: i64, lines: i64) -> bool {
        let (from, to) = (self.graph.from(edge), self.graph.to(edge));

        if to.radius == 0 {
            return true;
        }

        if to.lines > lines + 1 {
            return false;
        }

        let is_upward = to.radius >= from.radius;
        let length = self.graph.length(edge);
        let transitions = &self.graph[if is_upward { edge } else { self.graph[edge].twin }].transitions;

        if let Some(nearest) = if is_upward { transitions.first() } else { transitions.last() } {
            let place = if is_upward { nearest.place } else { length - nearest.place };

            if nearest.lines == lines && place + travelled < most {
                return true;
            }
        }

        if travelled + length > most {
            return false;
        }

        if to.lines < lines || (to.lines == lines && to.transition_ratio <= 0.0) {
            return true;
        }

        let central = self.graph.onward(edge).filter(|&next| self.graph.is_central(next));
        let down = central.map(|next| self.goes_down(next, travelled + length, most, lines));

        down.reduce(|all, down| all && down).unwrap_or(false)
    }

    /// Splits edges where changes start and end.
    fn split_at_ends(&mut self) {
        let edges = self.graph.all_edges();

        for &edge in &edges {
            let twin = self.graph[edge].twin;
            let length = self.graph.length(edge);
            let ends = std::mem::take(&mut self.graph[twin].ends);
            self.graph[edge].ends.extend(ends.iter().map(|end| TransitionEnd { place: length - end.place, ..*end }));
        }

        let snap = self.settings.hundredths(2);

        for &edge in &edges {
            let mut ends = std::mem::take(&mut self.graph[edge].ends);

            if ends.is_empty() {
                continue;
            }

            ends.sort_by_key(|end| end.place);

            let (from, to) = (self.graph[edge].from, self.graph[edge].to);
            let start = self.graph.node(from).point;
            let along = minus(self.graph.node(to).point, start);
            let size = length(along);
            let mut last = edge;

            for end in ends {
                let lines = end.lines + i64::from(!end.is_lower);
                let close = if end.place < size / 2 { from } else { to };

                if (end.place < snap || end.place > size - snap) && self.graph.node(close).lines == lines {
                    self.graph.node_mut(close).transition_ratio = 0.0;
                    continue;
                }

                let offset = if size < 1 { Point::new(end.place, 0) } else { part_of(along, end.place, size) };
                last = self.graph.insert_node(last, plus(start, offset), lines);
            }
        }
    }
}
