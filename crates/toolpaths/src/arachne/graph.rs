// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Arachne/SkeletalTrapezoidationGraph.cpp and the classes of its nodes and edges.

//! The skeleton of outlines: what is as far from two of their sides, and ribs from there to the sides. Between two ribs
//! next to each other, a side and a piece of the skeleton lies a quad; its edges are linked, from rib to rib.

use crabslicer_geometry::Point;

use super::Junction;
use super::plane::{closest_between, closest_on_endless, distance, is_within, minus};

/// Stands for no node and no edge.
pub const NONE: usize = usize::MAX;

/// Ends of edges closer together than this become one.
const SNAP_DISTANCE: i64 = 5;

/// Where along an edge the number of lines changes.
#[derive(Clone, Copy, Debug)]
pub struct Transition {
    /// Which tells it from all others.
    pub id: usize,

    /// From the start of the edge.
    pub place: i64,

    /// The number of lines on the thinner side.
    pub lines: i64,

    /// Half the thickness there.
    pub radius: i64,
}

/// Where a change has come to an end, on one side or the other.
#[derive(Clone, Copy, Debug)]
pub struct TransitionEnd {
    pub place: i64,
    pub lines: i64,
    pub is_lower: bool,
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub from: usize,
    pub to: usize,

    /// The same the other way round.
    pub twin: usize,

    /// In the same quad.
    pub next: usize,
    pub previous: usize,
    pub is_rib: bool,

    /// Whether lines lie along it, in the middle between two sides, rather than along the sides. `None` is not known.
    pub is_central: Option<bool>,
    pub transitions: Vec<Transition>,
    pub ends: Vec<TransitionEnd>,

    /// Where lines cross it, from its thicker end to its thinner.
    pub junctions: Option<Vec<Junction>>,
    is_removed: bool,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub point: Point,

    /// One of the edges from here.
    pub edge: usize,

    /// To the closest side. Negative while not known.
    pub radius: i64,

    /// How many lines are here. Negative while not known.
    pub lines: i64,

    /// How far the change to one line more has come.
    pub transition_ratio: f32,

    /// The number of its lines among those of all nodes.
    pub beading: Option<usize>,
    is_removed: bool,
}

#[derive(Default)]
pub struct Graph {
    edges: Vec<Edge>,
    nodes: Vec<Node>,

    /// How many were there when OrcaSlicer stopped putting new ones in front of all others.
    front: [usize; 2],
}

impl std::ops::Index<usize> for Graph {
    type Output = Edge;

    fn index(&self, edge: usize) -> &Edge {
        &self.edges[edge]
    }
}

impl std::ops::IndexMut<usize> for Graph {
    fn index_mut(&mut self, edge: usize) -> &mut Edge {
        &mut self.edges[edge]
    }
}

fn in_order(place: usize, front: usize) -> usize {
    if place < front { front - 1 - place } else { place }
}

impl Graph {
    pub fn node(&self, node: usize) -> &Node {
        &self.nodes[node]
    }

    pub fn node_mut(&mut self, node: usize) -> &mut Node {
        &mut self.nodes[node]
    }

    /// The node where an edge starts.
    pub fn from(&self, edge: usize) -> &Node {
        &self.nodes[self.edges[edge].from]
    }

    /// The node where an edge ends.
    pub fn to(&self, edge: usize) -> &Node {
        &self.nodes[self.edges[edge].to]
    }

    /// From now on, new edges and nodes come after all others.
    pub fn end_front(&mut self) {
        self.front = [self.edges.len(), self.nodes.len()];
    }

    pub fn edge_places(&self) -> usize {
        self.edges.len()
    }

    pub fn node_places(&self) -> usize {
        self.nodes.len()
    }

    /// The edge at a place in OrcaSlicer's order, unless it is gone.
    pub fn edge_at(&self, place: usize) -> Option<usize> {
        let edge = in_order(place, self.front[0]);
        (!self.edges[edge].is_removed).then_some(edge)
    }

    /// The node at a place in OrcaSlicer's order, unless it is gone.
    pub fn node_at(&self, place: usize) -> Option<usize> {
        let node = in_order(place, self.front[1]);
        (!self.nodes[node].is_removed).then_some(node)
    }

    /// All edges there are now, in order.
    pub fn all_edges(&self) -> Vec<usize> {
        (0..self.edges.len()).filter_map(|place| self.edge_at(place)).collect()
    }

    /// All nodes there are now, in order.
    pub fn all_nodes(&self) -> Vec<usize> {
        (0..self.nodes.len()).filter_map(|place| self.node_at(place)).collect()
    }

    pub fn is_central(&self, edge: usize) -> bool {
        self.edges[edge].is_central == Some(true)
    }

    pub fn length(&self, edge: usize) -> i64 {
        distance(self.from(edge).point, self.to(edge).point)
    }

    /// The edges that go on where this one ends, without the way back.
    pub fn onward(&self, edge: usize) -> impl Iterator<Item = usize> + '_ {
        let twin = self.edges[edge].twin;
        let is_other = move |next: &usize| *next != NONE && *next != twin;

        std::iter::successors(Some(self.edges[edge].next).filter(is_other), move |&next| {
            Some(self.after(next)).filter(is_other)
        })
    }

    /// The next edge from the same node, if there is one.
    pub fn after(&self, edge: usize) -> usize {
        match self.edges[edge].twin {
            NONE => NONE,
            twin => self.edges[twin].next,
        }
    }

    pub fn add_node(&mut self, point: Point) -> usize {
        self.nodes.push(Node {
            point,
            edge: NONE,
            radius: -1,
            lines: -1,
            transition_ratio: 0.0,
            beading: None,
            is_removed: false,
        });

        self.nodes.len() - 1
    }

    /// Adds the same node again, for one edge from it alone.
    pub fn split_node(&mut self, edge: usize) {
        let node = self.nodes.len();
        self.nodes.push(Node { edge, ..self.from(edge).clone() });
        self.edges[edge].from = node;

        let twin = self.edges[edge].twin;
        self.edges[twin].to = node;
    }

    pub fn add_edge(&mut self, from: usize, to: usize) -> usize {
        self.edges.push(Edge {
            from,
            to,
            twin: NONE,
            next: NONE,
            previous: NONE,
            is_rib: false,
            is_central: None,
            transitions: Vec::new(),
            ends: Vec::new(),
            junctions: None,
            is_removed: false,
        });

        self.edges.len() - 1
    }

    /// Makes `next` come after `edge` in its quad, if there is an edge.
    pub fn link(&mut self, edge: usize, next: usize) {
        if edge != NONE {
            self.edges[edge].next = next;
        }

        if next != NONE {
            self.edges[next].previous = edge;
        }
    }

    pub fn join(&mut self, edge: usize, twin: usize) {
        self.edges[edge].twin = twin;
        self.edges[twin].twin = edge;
    }

    /// Goes from the end of `edge` to the side from `start` to `end`. Gives the way back, which starts the next quad.
    pub fn add_rib(&mut self, edge: usize, (start, end): (Point, Point)) -> usize {
        let top = self.edges[edge].to;
        let point = self.nodes[top].point;
        let foot = closest_on_endless(point, start, end).0;
        self.nodes[top].radius = distance(foot, point);

        let node = self.add_node(foot);
        self.nodes[node].radius = 0;

        let (down, up) = (self.add_edge(top, node), self.add_edge(node, top));
        self.edges[down].is_rib = true;
        self.edges[up].is_rib = true;
        self.link(edge, down);
        self.join(down, up);
        self.nodes[node].edge = up;

        up
    }

    /// Splits an edge at `point`, with a rib on both sides. Gives the second part.
    pub fn insert_node(&mut self, edge: usize, point: Point, lines: i64) -> usize {
        let node = self.add_node(point);
        let twin = self.edges[edge].twin;

        let second = self.insert_rib(edge, node);
        let second_of_twin = self.insert_rib(twin, node);
        self.join(edge, second_of_twin);
        self.join(second, twin);
        self.nodes[node].lines = lines;

        second
    }

    fn insert_rib(&mut self, first: usize, node: usize) -> usize {
        let Edge { to: last, next: after, .. } = self.edges[first];
        let (before, start) = (self.edges[first].previous, self.edges[first].from);
        let point = self.nodes[node].point;

        let (side_start, side_end) = self.side_of(first);
        let foot = closest_between(point, side_start, side_end);
        self.nodes[node].radius = distance(foot, point);
        self.nodes[node].transition_ratio = 0.0;
        let foot = self.add_node(foot);
        self.nodes[foot].radius = 0;

        let second = self.add_edge(node, last);
        let down = self.add_edge(node, foot);
        let up = self.add_edge(foot, node);
        self.edges[first].to = node;

        self.link(before, first);
        self.link(first, down);
        self.link(up, second);
        self.link(second, after);
        self.join(down, up);

        self.nodes[start].edge = first;
        self.nodes[node].edge = down;
        self.nodes[foot].edge = up;

        if after != NONE {
            self.nodes[last].edge = after;
        }

        for (edge, is_central) in [(first, true), (second, true), (down, false), (up, false)] {
            self.edges[edge].is_central = Some(is_central);
        }

        second
    }

    pub fn first_of_quad(&self, mut edge: usize) -> usize {
        while self.edges[edge].previous != NONE {
            edge = self.edges[edge].previous;
        }

        edge
    }

    pub fn last_of_quad(&self, mut edge: usize) -> usize {
        while self.edges[edge].next != NONE {
            edge = self.edges[edge].next;
        }

        edge
    }

    /// The part of an outline's side that an edge's quad lies at.
    fn side_of(&self, edge: usize) -> (Point, Point) {
        (self.from(self.first_of_quad(edge)).point, self.to(self.last_of_quad(edge)).point)
    }

    /// Whether there is a way from the end of an edge to where the outlines are further away.
    pub fn can_go_up(&self, edge: usize, is_strict: bool) -> bool {
        let (from, to) = (self.from(edge).radius, self.to(edge).radius);

        if to != from || is_strict {
            return to > from;
        }

        for next in self.onward(edge) {
            if self.can_go_up(next, false) {
                return true;
            }

            if self.after(next) == NONE {
                return self.edges[next].twin != NONE;
            }
        }

        false
    }

    /// How far it is along edges of the same radius until one goes up.
    pub fn distance_to_go_up(&self, edge: usize) -> Option<i64> {
        let (from, to) = (self.from(edge).radius, self.to(edge).radius);

        if to != from {
            return (to > from).then_some(0);
        }

        let mut least: Option<i64> = None;

        for next in self.onward(edge) {
            if let Some(distance) = self.distance_to_go_up(next) {
                least = Some(least.map_or(distance, |least| least.min(distance)));
            }

            if self.after(next) == NONE {
                return (self.edges[next].twin != NONE).then_some(0);
            }
        }

        least.map(|least| least + self.length(edge))
    }

    /// Whether an edge goes away from the outlines. Of an edge and its twin, one always does.
    pub fn is_upward(&self, edge: usize) -> bool {
        let (from, to) = (self.from(edge), self.to(edge));

        if to.radius != from.radius {
            return to.radius > from.radius;
        }

        match (self.distance_to_go_up(edge), self.distance_to_go_up(self.edges[edge].twin)) {
            (Some(forward), Some(backward)) => forward < backward,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => to.point < from.point,
        }
    }

    /// The edges from a node, and whether one of them is at the border, so that there are more.
    pub fn around(&self, node: usize) -> (Vec<usize>, bool) {
        let first = self.nodes[node].edge;
        let (mut edges, mut edge) = (Vec::new(), first);

        while edge != NONE {
            edges.push(edge);
            edge = self.after(edge);

            if edge == first {
                return (edges, false);
            }
        }

        (edges, true)
    }

    /// Whether more than two edges with lines along them meet here.
    pub fn is_crossing(&self, node: usize) -> bool {
        let (edges, is_at_border) = self.around(node);
        !is_at_border && edges.iter().filter(|&&edge| self.is_central(edge)).count() > 2
    }

    pub fn is_node_central(&self, node: usize) -> bool {
        self.around(node).0.iter().any(|&edge| self.is_central(edge))
    }

    /// Whether the outlines are nowhere further away around here.
    pub fn is_peak(&self, node: usize, is_strict: bool) -> bool {
        if self.nodes[node].radius == 0 {
            return false;
        }

        let (edges, is_at_border) = self.around(node);

        !is_at_border && !edges.iter().any(|&edge| self.can_go_up(edge, is_strict))
    }

    fn are_close(&self, a: usize, b: usize) -> bool {
        is_within(minus(self.nodes[a].point, self.nodes[b].point), SNAP_DISTANCE)
    }

    /// Takes an edge that is about to go away from its node, which needs another.
    fn replace_edge_of(&mut self, node: usize, edge: usize) {
        if self.nodes[node].edge == edge {
            self.nodes[node].edge = match self.after(edge) {
                NONE => self.edges[self.edges[edge].previous].twin,
                after => after,
            };
        }
    }

    /// Takes out edges with no length to speak of.
    pub fn collapse_small_edges(&mut self) {
        /// So that it ends, whatever is wrong.
        const MOST: usize = 1000;

        for place in 0..self.edges.len() {
            let Some(first) = self.edge_at(place).filter(|&edge| self.edges[edge].previous == NONE) else {
                continue;
            };

            let last = self.last_of_quad(first);
            let middle = self.edges[first].next;

            if middle != last && middle != NONE && self.are_close(self.edges[middle].from, self.edges[middle].to) {
                let Edge { from, to, twin, next, previous, .. } = self.edges[middle];
                let mut edge = last;

                // Everything that started at the one end now starts at the other.
                for _ in 0..=MOST {
                    if edge == NONE || edge == twin {
                        break;
                    }

                    self.edges[edge].from = from;
                    let back = self.edges[edge].twin;
                    self.edges[back].to = from;
                    edge = self.after(edge);
                }

                self.replace_edge_of(from, middle);
                self.nodes[to].is_removed = true;
                self.link(previous, next);
                let (before_twin, after_twin) = (self.edges[twin].previous, self.edges[twin].next);
                self.link(before_twin, after_twin);
                self.edges[twin].is_removed = true;
                self.edges[middle].is_removed = true;
            }

            let (start, end) = (self.edges[first].from, self.edges[last].to);

            // The whole quad is gone.
            if self.are_close(start, end) && self.are_close(self.edges[first].to, self.edges[last].from) {
                let (first_twin, last_twin) = (self.edges[first].twin, self.edges[last].twin);
                self.edges[first_twin].to = end;
                self.nodes[end].edge = last_twin;
                self.replace_edge_of(self.edges[last].from, last);
                self.nodes[start].is_removed = true;
                self.join(first_twin, last_twin);
                self.edges[first].is_removed = true;
                self.edges[last].is_removed = true;
            }
        }
    }
}
