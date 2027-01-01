// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Arachne/SkeletalTrapezoidation.cpp (generateSegments and what it calls).

//! From how many lines lie where on the skeleton to the lines themselves.

use std::cmp::Reverse;
use std::f64::consts::PI;

use crabslicer_geometry::{Point, math};
use crabslicer_voronoi::Queue;

use super::beading::{Beading, Strategy};
use super::graph::{Graph, NONE};
use super::plane::{is_within, minus, part_of, plus};
use super::skeleton::Settings;
use super::{Junction, Line};

/// The lines in pieces, by how many lie between them and the closest outline.
pub fn lines_of(graph: Graph, settings: &Settings) -> Vec<Vec<Line>> {
    let mut beads = Beads { graph, settings, all: Vec::new(), lines: Vec::new() };
    let upward = beads.upward_edges();

    beads.start();
    beads.carry_up(&upward);
    beads.carry_down(&upward);
    beads.cross_edges();
    beads.connect();
    beads.add_dots();

    beads.lines
}

/// The lines at a node, and how far they have been carried to get there.
#[derive(Clone)]
struct Carried {
    beading: Beading,
    from_below: i64,
    from_above: i64,
}

impl From<Beading> for Carried {
    fn from(beading: Beading) -> Self {
        Self { beading, from_below: 0, from_above: 0 }
    }
}

struct Beads<'a> {
    graph: Graph,
    settings: &'a Settings<'a>,
    all: Vec<Carried>,
    lines: Vec<Vec<Line>>,
}

impl Beads<'_> {
    fn strategy(&self) -> &Strategy {
        self.settings.strategy
    }

    /// The edges that go up between two ribs, with those that end furthest from the outlines first.
    fn upward_edges(&self) -> Vec<usize> {
        let graph = &self.graph;

        let is_upward =
            |&edge: &usize| graph[edge].previous != NONE && graph[edge].next != NONE && graph.is_upward(edge);

        let mut edges: Vec<usize> = graph.all_edges().into_iter().filter(is_upward).collect();

        // Of those with the same end, first those that are flat, and of them those closest to going up.
        edges.sort_by_cached_key(|&edge| {
            let (from, to) = (graph.from(edge).radius, graph.to(edge).radius);
            let is_flat = from == to;
            let distance = |edge| graph.distance_to_go_up(edge).unwrap_or(i64::MAX);
            let left = if is_flat { distance(edge).min(distance(graph[edge].twin)) - graph.length(edge) } else { 0 };

            (Reverse(to), !is_flat, left)
        });

        edges
    }

    fn keep(&mut self, node: usize, carried: Carried) -> usize {
        self.graph.node_mut(node).beading = Some(self.all.len());
        self.all.push(carried);

        self.all.len() - 1
    }

    /// Puts lines wherever it is known how many there are.
    fn start(&mut self) {
        for node in self.graph.all_nodes() {
            let (thickness, lines) = (self.graph.node(node).radius * 2, self.graph.node(node).lines);
            let ratio = self.graph.node(node).transition_ratio;

            if lines <= 0 {
                continue;
            }

            let mut beading = self.strategy().beading(thickness, lines);

            if ratio != 0.0 {
                let more = self.strategy().beading(thickness, lines + 1);
                beading = between(&beading, 1.0 - f64::from(ratio), &more);
            }

            self.keep(node, beading.into());
        }
    }

    fn carry_up(&mut self, upward: &[usize]) {
        for &edge in upward.iter().rev() {
            let to = self.graph.to(edge);

            if to.lines >= 0 || to.beading.is_some() {
                continue;
            }

            if let Some(lower) = self.graph.from(edge).beading {
                let mut carried = self.all[lower].clone();
                carried.from_below += self.graph.length(edge);
                self.keep(self.graph[edge].to, carried);
            }
        }
    }

    fn carry_down(&mut self, upward: &[usize]) {
        for &edge in upward.iter().filter(|&&edge| !self.graph.is_central(edge)).collect::<Vec<_>>() {
            let (from, to) = (self.graph.from(edge), self.graph.to(edge));
            let is_other_way = from.radius == to.radius && from.beading.is_some() && to.beading.is_none();
            self.carry_down_along(if is_other_way { self.graph[edge].twin } else { edge });
        }
    }

    fn carry_down_along(&mut self, edge: usize) {
        let length = self.graph.length(edge);
        let top = self.beading_at(self.graph[edge].to);
        let mut carried = self.all[top].clone();
        carried.from_above += length;

        let Some(bottom) = self.graph.from(edge).beading else {
            self.keep(self.graph[edge].from, carried);

            return;
        };

        // Those from below go over into those from above.
        let Carried { beading, from_below, .. } = &self.all[bottom];
        let whole = (carried.from_above + from_below).min(self.strategy().transition_length);
        let ratio = f64::from(*from_below as f32 / whole as f32).max(0.0);

        self.all[bottom] = if ratio >= 1.0 {
            carried
        } else {
            between_up_to(&carried.beading, ratio, beading, self.graph.from(edge).radius).into()
        };
    }

    /// The number of the lines at a node, which are made if need be.
    fn beading_at(&mut self, node: usize) -> usize {
        if let Some(beading) = self.graph.node(node).beading {
            return beading;
        }

        if self.graph.node(node).lines == -1 {
            if let Some(nearest) = self.nearest_beading(node, self.settings.hundredths(10)) {
                return nearest;
            }

            let (edges, _) = self.graph.around(node);
            let distances = edges.iter().map(|&edge| self.graph.to(edge).radius + self.graph.length(edge));
            let radius = distances.min().unwrap_or(0);
            self.graph.node_mut(node).lines = self.strategy().best_count(radius * 2);
        }

        let Node { radius, lines } = Node::of(&self.graph, node);
        let beading = self.strategy().beading(radius * 2, lines);

        self.keep(node, beading.into())
    }

    fn nearest_beading(&self, node: usize, most: i64) -> Option<usize> {
        const MOST_STEPS: usize = 1000;

        let mut further = Queue::new(|a: &(usize, i64), b: &(usize, i64)| a.1 < b.1);

        for edge in self.graph.around(node).0 {
            further.push((edge, self.graph.length(edge)));
        }

        for _ in 0..MOST_STEPS {
            let &(edge, distance) = further.first()?;
            further.pop();

            if distance > most {
                return None;
            }

            if let Some(beading) = self.graph.to(edge).beading {
                return Some(beading);
            }

            for next in self.graph.onward(edge) {
                further.push((next, distance + self.graph.length(next)));
            }
        }

        None
    }

    /// Finds where lines cross each edge: at the places that the lines at its upper end have.
    fn cross_edges(&mut self) {
        let snap = self.strategy().hundredth / 2;

        for edge in self.graph.all_edges() {
            let (from, to) = (self.graph.from(edge), self.graph.to(edge));
            let (start, end) = (to.radius, from.radius);

            if end >= start || (from.lines == to.lines && from.lines >= 0) {
                continue;
            }

            let (top, along) = (to.point, minus(from.point, to.point));
            let number = self.beading_at(self.graph[edge].to);
            let Beading { thickness, widths, places } = &self.all[number].beading;

            // From the middle line outwards.
            let count = places.len();

            let mut next =
                (0..=(count.max(1) - 1) / 2).rev().find(|&index| index < count && places[index] <= start + 1);

            let following = next.map_or(0, |next| next + 1);

            if following < count && places[following] <= start + snap && *thickness < start + snap {
                next = Some(following);
            }

            let mut junctions = Vec::new();

            for index in (0..next.map_or(0, |next| next + 1)).rev() {
                let place = places[index];

                if place < end {
                    break;
                }

                let is_at_top = place > start - snap;
                let point = if is_at_top { top } else { plus(top, part_of(along, place - start, end - start)) };
                junctions.push(Junction { point, width: widths[index], inset: index });
            }

            self.graph[edge].junctions = Some(junctions);
        }
    }

    /// The edge of a quad that ends where it is furthest from the outline.
    fn highest_of_quad(&self, first: usize) -> usize {
        let snap = self.strategy().hundredth / 2;
        let (mut highest, mut edge, mut radius) = (first, first, -1);

        while edge != NONE {
            if self.graph.to(edge).radius > radius {
                radius = self.graph.to(edge).radius;
                highest = edge;
            }

            edge = self.graph[edge].next;
        }

        let is_flat = self.graph.to(highest).radius - snap < self.graph.from(highest).radius;

        if self.graph[highest].next == NONE && is_flat { self.graph[highest].previous } else { highest }
    }

    /// Where lines cross two edges one after the other, the first of which is the higher.
    fn crossings(&self, upper: usize, lower: usize) -> Vec<Junction> {
        let junctions = |edge: usize| match edge {
            NONE => &[],
            edge => self.graph[edge].junctions.as_deref().unwrap_or_default(),
        };

        let (mut upper, lower) = (junctions(upper).to_vec(), junctions(lower));

        if let Some(first) = lower.first() {
            while upper.last().is_some_and(|last| last.inset <= first.inset) {
                upper.pop();
            }
        }

        upper.extend(lower);

        upper
    }

    /// Joins the crossings on both sides of each quad, and goes on to the next quad round the same outline.
    fn connect(&mut self) {
        let mut left = Left::new(&self.graph);
        let mut has_middle_line = vec![false; self.graph.edge_places()];

        while let Some(start) = left.first() {
            let mut first = start;
            let mut is_new = true;

            loop {
                left.remove(first);
                self.connect_quad(first, is_new, &mut has_middle_line);
                is_new = false;

                let last = self.graph.last_of_quad(first);
                first = self.graph[last].twin;

                if first == start || first == NONE {
                    break;
                }
            }
        }
    }

    fn connect_quad(&mut self, first: usize, is_new: bool, has_middle_line: &mut [bool]) {
        let graph = &self.graph;
        let (last, up) = (graph.last_of_quad(first), self.highest_of_quad(first));
        let down = graph[up].next;
        let twin_of = |edge: usize| if edge == NONE { NONE } else { graph[edge].twin };

        let from = self.crossings(up, graph[up].previous);
        let to = self.crossings(twin_of(down), twin_of(graph[down].next));
        let count = from.len().min(to.len());

        let (start, end) = (graph[first].to, graph[last].from);
        let snap = self.strategy().hundredth / 2;

        let is_in_middle = |node: usize, junction: &Junction| {
            let here = graph.node(node);

            here.lines > 0
                && here.lines % 2 == 1
                && here.transition_ratio == 0.0
                && is_within(minus(junction.point, here.point), snap)
        };

        let middle = graph[first].next;
        let mut pieces = Vec::new();

        for index in 0..count {
            let (from, to) = (from[from.len() - 1 - index], to[to.len() - 1 - index]);
            let is_last = index + 1 == count;
            let is_start_middle = is_last && is_in_middle(start, &from);
            let is_end_middle = is_last && is_in_middle(end, &to);
            let is_odd = is_start_middle && is_end_middle;

            // The quad on the other side has the same one.
            if is_odd && has_middle_line[twin_of(middle)] {
                continue;
            }

            has_middle_line[middle] = true;
            let crosses = (is_start_middle && graph.is_crossing(start), is_end_middle && graph.is_crossing(end));
            pieces.push((from, to, is_odd, crosses));
        }

        for (from, to, is_odd, crosses) in pieces {
            self.add_piece(from, to, is_odd, is_new, crosses);
        }
    }

    /// Adds a piece to the last line if it goes on from there, and else starts a new line.
    fn add_piece(
        &mut self,
        from: Junction,
        to: Junction,
        is_odd: bool,
        is_new: bool,
        (is_start_crossing, is_end_crossing): (bool, bool),
    ) {
        if from == to {
            return;
        }

        let near = self.strategy().hundredth;
        let inset = from.inset;
        let lines = self.lines_at(inset);

        if let Some(line) = lines.last_mut().filter(|line| !is_new && line.is_odd == is_odd)
            && let Some(&last) = line.junctions.last().filter(|last| last.inset == inset)
        {
            let is_next = |junction: &Junction| {
                is_within(minus(last.point, junction.point), near) && (last.width - junction.width).abs() < near
            };

            if !is_start_crossing && is_next(&from) {
                line.junctions.push(to);

                return;
            }

            // Turning a line of two sides would join two outlines into one that cannot be closed.
            if is_odd && !is_end_crossing && is_next(&to) {
                line.junctions.push(from);

                return;
            }
        }

        lines.push(Line { junctions: vec![from, to], inset, is_odd, is_closed: false });
    }

    fn lines_at(&mut self, inset: usize) -> &mut Vec<Line> {
        if inset >= self.lines.len() {
            self.lines.resize(inset + 1, Vec::new());
        }

        &mut self.lines[inset]
    }

    /// Where the middle line would have no length, as in the middle of a circle, it becomes a small ring.
    fn add_dots(&mut self) {
        const SIDES: i32 = 6;

        for node in self.graph.all_nodes() {
            let here = self.graph.node(node);

            let Some(beading) = here.beading.map(|number| &self.all[number].beading) else {
                continue;
            };

            if beading.widths.len() % 2 == 0 || !self.graph.is_peak(node, true) || self.graph.is_node_central(node) {
                continue;
            }

            let (center, inset) = (here.point, beading.widths.len() / 2);
            let width = beading.widths[inset];
            let radius = (width / 8) as f32;

            let junctions = (0..SIDES).map(|side| {
                let angle = (2.0 * PI / f64::from(SIDES) * f64::from(side)) as f32;
                let [x, y] = [math::cosf(angle), math::sinf(angle)].map(|part| f64::from(radius * part).round() as i64);

                Junction { point: plus(center, Point::new(x, y)), width, inset }
            });

            let line = Line { junctions: junctions.collect(), inset, is_odd: true, is_closed: false };

            self.lines_at(inset).push(line);
        }
    }
}

struct Node {
    radius: i64,
    lines: i64,
}

impl Node {
    fn of(graph: &Graph, node: usize) -> Self {
        let node = graph.node(node);
        Self { radius: node.radius, lines: node.lines }
    }
}

/// The quads that no line has been through yet, in the order of a hash table that fills gaps with its last item.
struct Left {
    edges: Vec<usize>,
    places: Vec<usize>,
}

impl Left {
    fn new(graph: &Graph) -> Self {
        let edges: Vec<usize> = graph.all_edges().into_iter().filter(|&edge| graph[edge].previous == NONE).collect();
        let mut places = vec![NONE; graph.edge_places()];

        for (place, &edge) in edges.iter().enumerate() {
            places[edge] = place;
        }

        Self { edges, places }
    }

    fn first(&self) -> Option<usize> {
        self.edges.first().copied()
    }

    fn remove(&mut self, edge: usize) {
        let place = std::mem::replace(&mut self.places[edge], NONE);

        if place != NONE {
            self.edges.swap_remove(place);

            if let Some(&moved) = self.edges.get(place) {
                self.places[moved] = place;
            }
        }
    }
}

/// Lines between `left` and `right`, as thick as the thicker.
fn between(left: &Beading, ratio: f64, right: &Beading) -> Beading {
    let rest = (1.0 - ratio) as f32;
    let mut beading = if left.thickness > right.thickness { left.clone() } else { right.clone() };
    let mix = |left: i64, right: i64| (ratio * left as f64 + f64::from(rest * right as f32)) as i64;

    for index in 0..left.widths.len().min(right.widths.len()) {
        let (left_width, right_width) = (left.widths[index], right.widths[index]);
        // Marks stay marks.
        beading.widths[index] = if left_width == 0 || right_width == 0 { 0 } else { mix(left_width, right_width) };
        beading.places[index] = mix(left.places[index], right.places[index]);
    }

    beading
}

/// As [`between`], but a line that lies within `radius` on the left does so in the result.
fn between_up_to(left: &Beading, ratio: f64, right: &Beading, radius: i64) -> Beading {
    let beading = between(left, ratio, right);
    let next = left.places.iter().rposition(|&place| radius > place);

    if let Some(next) = next.filter(|&next| next + 1 < left.places.len())
        && beading.places.get(next).is_some_and(|&place| place > radius)
        && let Some(&right_place) = right.places.get(next)
    {
        let ratio = (radius - right_place) as f32 / (left.places[next] - right_place) as f32;
        let ratio = (f64::from(ratio) + 0.1).min(1.0) as f32;

        return between(left, ratio.into(), right);
    }

    beading
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From OrcaSlicer's test_arachne_walls.cpp.
    #[test]
    fn the_thicker_side_may_have_fewer_lines() {
        let beading = |thickness: i64, places: &[i64]| Beading {
            thickness,
            widths: vec![420_000; places.len()],
            places: places.to_vec(),
        };

        let left = beading(1_000_000, &[100_000, 300_000, 500_000, 700_000]);
        let right = beading(2_000_000, &[100_000, 300_000]);
        // The line on the left that is next lies beyond the last on the right.
        let (mixed, plain) = (between_up_to(&left, 0.5, &right, 600_000), between(&left, 0.5, &right));

        assert_eq!((mixed.widths, mixed.places), (plain.widths, plain.places));
    }
}
