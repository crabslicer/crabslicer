// SPDX-License-Identifier: AGPL-3.0-only
// Ported from Boost.Polygon 1.90: voronoi_builder.hpp and voronoi_diagram.hpp, by Andrii Sydorchuk
// (Boost Software License 1.0).

//! Voronoi diagrams of line segments: the plane, divided by which segment, or end of one, is nearest.
//!
//! A line sweeps over the plane from left to right (Fortune's algorithm). Behind it is the beach line: the points as
//! far from the sweep as from the nearest segment. Where an arc of the beach line shrinks to nothing, there is a vertex.

mod beach_line;
mod numbers;
mod planar;
mod predicates;

use std::cmp::Ordering;

pub use beach_line::Queue;
use beach_line::{END, Tree};
use numbers::compare;
use predicates::{Border, Circle, Site, Spot, circle_of, is_border_before, is_site_before, is_site_before_circle};

/// Stands for no vertex, and in a cell for no edge.
pub const NONE: usize = usize::MAX;

/// What a cell is around.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Start,
    End,
    Segment,
}

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    /// The number of a segment. A point where several meet has the cell of one of them.
    pub segment: usize,
    pub source: Source,

    /// One of the edges round it.
    pub edge: usize,
}

impl Cell {
    pub fn is_of_point(&self) -> bool {
        self.source != Source::Segment
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub x: f64,
    pub y: f64,

    /// One of the edges that start here.
    pub edge: usize,
}

/// One side of the border between two cells. Edges run round their cell counterclockwise.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub cell: usize,

    /// Where it starts, or [`NONE`] if it comes from infinitely far.
    pub start: usize,

    /// The other side.
    pub twin: usize,
    pub next: usize,
    pub previous: usize,

    /// Else it is part of a parabola.
    pub is_straight: bool,

    /// Else it is between a segment and its own end.
    pub is_primary: bool,
}

/// See the [crate].
#[derive(Clone, Debug, Default)]
pub struct Diagram {
    pub cells: Vec<Cell>,
    pub edges: Vec<Edge>,
    pub vertices: Vec<Vertex>,
}

impl Diagram {
    /// The diagram of segments, which may only meet at their ends. Coordinates have to fit in 32 bits.
    pub fn new(segments: impl IntoIterator<Item = (Spot, Spot)>) -> Self {
        Sweep::new(sites(segments)).run()
    }

    /// Where an edge ends, or [`NONE`].
    pub fn end(&self, edge: usize) -> usize {
        self.edges[self.edges[edge].twin].start
    }

    /// The next edge counterclockwise that starts where this one does.
    pub fn around(&self, edge: usize) -> usize {
        self.edges[self.edges[edge].previous].twin
    }

    fn around_back(&self, edge: usize) -> usize {
        self.edges[self.edges[edge].twin].next
    }

    fn add_cell(&mut self, site: &Site) {
        self.cells.push(Cell { segment: site.segment as usize, source: site.source, edge: NONE });
    }

    /// Two edges between the cells of two sites.
    fn add_edges(&mut self, a: &Site, b: &Site) -> (usize, usize) {
        let has_end = |segment: &Site, point: &Site| segment.start == point.start || segment.end == point.start;
        let is_mixed = a.is_segment() != b.is_segment();
        let is_primary = !is_mixed || !(if a.is_segment() { has_end(a, b) } else { has_end(b, a) });

        let first = self.edges.len();

        let edge = |site: &Site, twin| Edge {
            cell: site.order as usize,
            start: NONE,
            twin,
            next: NONE,
            previous: NONE,
            is_straight: !is_primary || !is_mixed,
            is_primary,
        };

        self.edges.extend([edge(a, first + 1), edge(b, first)]);

        (first, first + 1)
    }

    /// Two edges for a site that the sweep has come to.
    fn add_site(&mut self, a: &Site, b: &Site) -> (usize, usize) {
        if self.cells.is_empty() {
            self.add_cell(a);
        }

        self.add_cell(b);

        self.add_edges(a, b)
    }

    /// Two edges from a vertex, where those between `a` and the lost site and between that and `b` end.
    fn add_vertex(&mut self, a: &Site, b: &Site, circle: &Circle, edge_a: usize, edge_b: usize) -> usize {
        let vertex = self.vertices.len();
        self.vertices.push(Vertex { x: circle.x, y: circle.y, edge: NONE });
        self.edges[edge_a].start = vertex;
        self.edges[edge_b].start = vertex;

        let (first, second) = self.add_edges(a, b);
        self.edges[second].start = vertex;

        let (twin_a, twin_b) = (self.edges[edge_a].twin, self.edges[edge_b].twin);
        self.connect(first, edge_a);
        self.connect(twin_a, edge_b);
        self.connect(twin_b, second);

        first
    }

    fn connect(&mut self, edge: usize, next: usize) {
        self.edges[edge].next = next;
        self.edges[next].previous = edge;
    }

    /// Leaves out edges without a length, and closes the cells that reach infinitely far.
    fn finish(mut self) -> Self {
        let mut last = 0;

        for edge in (0..self.edges.len()).step_by(2) {
            let (start, end) = (self.edges[edge].start, self.end(edge));

            if start != NONE && end != NONE && self.is_same_place(start, end) {
                self.remove_edge(edge);
                continue;
            }

            if edge != last {
                let (first, second) = (last, last + 1);
                self.edges[first] = Edge { twin: second, ..self.edges[edge] };
                self.edges[second] = Edge { twin: first, ..self.edges[edge + 1] };

                if self.edges[first].previous != NONE {
                    let (previous, next) = (self.edges[first].previous, self.edges[second].next);
                    self.edges[previous].next = first;
                    self.edges[next].previous = second;
                }

                if self.edges[second].previous != NONE {
                    let (next, previous) = (self.edges[first].next, self.edges[second].previous);
                    self.edges[next].previous = first;
                    self.edges[previous].next = second;
                }
            }

            last += 2;
        }

        self.edges.truncate(last);

        for (index, edge) in self.edges.iter().enumerate() {
            self.cells[edge.cell].edge = index;

            if edge.start != NONE {
                self.vertices[edge.start].edge = index;
            }
        }

        let mut last = 0;

        for index in 0..self.vertices.len() {
            let vertex = self.vertices[index];

            if vertex.edge == NONE {
                continue;
            }

            if index != last {
                self.vertices[last] = vertex;
                let mut edge = vertex.edge;

                loop {
                    self.edges[edge].start = last;
                    edge = self.around(edge);

                    if edge == vertex.edge {
                        break;
                    }
                }
            }

            last += 1;
        }

        self.vertices.truncate(last);

        if self.vertices.is_empty() {
            self.close_parallel();
        } else {
            self.close_open();
        }

        self
    }

    /// Without vertices there are only parallel lines.
    fn close_parallel(&mut self) {
        let Some(last) = self.edges.len().checked_sub(1) else {
            return;
        };

        self.connect(0, 0);

        for edge in (1..last).step_by(2) {
            self.connect(edge, edge + 1);
            self.connect(edge + 1, edge);
        }

        self.connect(last, last);
    }

    fn close_open(&mut self) {
        for cell in 0..self.cells.len() {
            let any = self.cells[cell].edge;

            if any == NONE {
                continue;
            }

            let mut first = any;

            while self.edges[first].previous != NONE {
                first = self.edges[first].previous;

                if first == any {
                    break;
                }
            }

            if self.edges[first].previous != NONE {
                continue;
            }

            let mut last = any;

            while self.edges[last].next != NONE {
                last = self.edges[last].next;
            }

            self.connect(last, first);
        }
    }

    fn is_same_place(&self, a: usize, b: usize) -> bool {
        /// Further apart than this many of the smallest steps, they are two.
        const TOLERANCE: u64 = 128;

        let (a, b) = (self.vertices[a], self.vertices[b]);

        compare(a.x, b.x, TOLERANCE) == Ordering::Equal && compare(a.y, b.y, TOLERANCE) == Ordering::Equal
    }

    fn remove_edge(&mut self, edge: usize) {
        let vertex = self.edges[edge].start;
        let twin = self.edges[edge].twin;
        let mut other = self.around(twin);

        while other != twin {
            self.edges[other].start = vertex;
            other = self.around(other);
        }

        let (previous, next) = (self.around_back(edge), self.around(edge));
        let (twin_previous, twin_next) = (self.around_back(twin), self.around(twin));

        self.connect(self.edges[next].twin, twin_previous);
        self.connect(self.edges[twin_next].twin, previous);
    }
}

/// The ends of the segments and the segments themselves, in the order in which the sweep comes to them.
fn sites(segments: impl IntoIterator<Item = (Spot, Spot)>) -> Vec<Site> {
    let mut sites = Vec::new();

    for (segment, (start, end)) in segments.into_iter().enumerate() {
        let site =
            |start, end, source, is_swapped| Site { start, end, order: 0, segment: segment as u32, source, is_swapped };

        sites.push(site(start, start, Source::Start, false));
        sites.push(site(end, end, Source::End, false));
        sites.push(site(start.min(end), start.max(end), Source::Segment, false));
    }

    sites.sort_by(|a, b| {
        if is_site_before(a, b) {
            Ordering::Less
        } else if is_site_before(b, a) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    });

    sites.dedup_by(|a, b| a.start == b.start && a.end == b.end);

    for (order, site) in sites.iter_mut().enumerate() {
        site.order = order as u32;
    }

    sites
}

/// What the beach line knows of the place between two arcs.
struct Place {
    border: Border,

    /// The edge that it draws. The place between the two sides of a segment draws none.
    edge: usize,

    /// The circle at which the arc above ends, in `Sweep::circles`.
    circle: usize,
}

struct CircleEvent {
    circle: Circle,
    place: usize,
    is_active: bool,
}

#[derive(Clone, Copy)]
struct CircleKey {
    right: f64,
    y: f64,
    event: usize,
}

type Before<T> = fn(&T, &T) -> bool;

struct Sweep {
    sites: Vec<Site>,
    next_site: usize,
    circles: Vec<CircleEvent>,
    circle_queue: Queue<CircleKey, Before<CircleKey>>,

    /// The far ends of segments, and the places between their two sides.
    ends: Queue<(Spot, usize), Before<(Spot, usize)>>,
    beach: Tree<Place>,
    diagram: Diagram,
}

fn is_place_before(a: &Place, b: &Place) -> bool {
    is_border_before(&a.border, &b.border)
}

impl Sweep {
    fn new(sites: Vec<Site>) -> Self {
        let is_circle_before =
            |a: &CircleKey, b: &CircleKey| if a.right != b.right { a.right < b.right } else { a.y < b.y };

        Self {
            sites,
            next_site: 0,
            circles: Vec::new(),
            circle_queue: Queue::new(is_circle_before),
            ends: Queue::new(|a, b| a.0 < b.0),
            beach: Tree::new(),
            diagram: Diagram::default(),
        }
    }

    fn run(mut self) -> Diagram {
        self.start();

        loop {
            let circle = self.circle_queue.first().map(|key| key.event);

            match (self.sites.get(self.next_site), circle) {
                (None, None) => break,
                (Some(_), None) => self.add_sites(),
                (Some(site), Some(event)) if is_site_before_circle(site, &self.circles[event].circle) => {
                    self.add_sites()
                }
                (_, Some(event)) => self.end_arc(event),
            }

            while self.circle_queue.first().is_some_and(|key| !self.circles[key.event].is_active) {
                self.circle_queue.pop();
            }
        }

        self.diagram.finish()
    }

    fn start(&mut self) {
        let Some(&first) = self.sites.first() else {
            return;
        };

        if self.sites.len() == 1 {
            self.diagram.add_cell(&first);
            self.next_site = 1;

            return;
        }

        let is_on_first_line = |site: &&Site| site.start[0] == first.start[0] && site.is_vertical();
        let count = self.sites.iter().take_while(is_on_first_line).count();

        if count == 1 {
            self.add_arc(first, first, self.sites[1], END);
            self.next_site = 2;

            return;
        }

        self.next_site = count;

        for index in 1..count {
            let (below, above) = (self.sites[index - 1], self.sites[index]);
            let edge = self.diagram.add_site(&below, &above).0;
            self.beach.insert(END, Place { border: Border { below, above }, edge, circle: NONE }, is_place_before);
        }
    }

    /// Splits the arc between `arc_below` and `arc_above`, the same or the two sides of one place, by that of `site`.
    fn add_arc(&mut self, arc_below: Site, arc_above: Site, site: Site, position: usize) -> usize {
        let place = |below, above, edge| Place { border: Border { below, above }, edge, circle: NONE };
        let far_side = if site.is_segment() { site.swapped() } else { site };
        let (first, second) = self.diagram.add_site(&arc_above, &site);

        let mut position = self.beach.insert(position, place(far_side, arc_above, second), is_place_before);

        if site.is_segment() {
            position = self.beach.insert(position, place(site, site.swapped(), NONE), is_place_before);
            self.ends.push((site.end, position));
        }

        self.beach.insert(position, place(arc_below, site, first), is_place_before)
    }

    /// The next site, and the segments that start at the same point as it.
    fn add_sites(&mut self) {
        let site = self.sites[self.next_site];
        let mut last = self.next_site + 1;

        if site.is_segment() {
            while self.sites.get(last).is_some_and(|other| other.is_segment() && other.start == site.start) {
                last += 1;
            }
        } else {
            while let Some(&(_, place)) = self.ends.first().filter(|(end, _)| *end == site.start) {
                self.ends.pop();
                self.beach.remove(place);
            }
        }

        let new = Place { border: Border { below: site, above: site }, edge: NONE, circle: NONE };
        let mut above = self.beach.lower_bound(&new, is_place_before);

        while self.next_site < last {
            let site = self.sites[self.next_site];
            let far_side = if site.is_segment() { site.swapped() } else { site };

            if above == END {
                let below = self.beach.previous(above);
                let arc = self.beach.get(below).border;
                above = self.add_arc(arc.above, arc.above, site, above);
                self.watch(&arc.below, &arc.above, &site, above);
            } else if above == self.beach.first() {
                let arc = self.beach.get(above).border;
                let new = self.add_arc(arc.below, arc.below, site, above);
                self.watch(&far_side, &arc.below, &arc.above, above);
                above = new;
            } else {
                let arc_above = self.beach.get(above).border;
                self.forget(above);
                let arc_below = self.beach.get(self.beach.previous(above)).border;
                let new = self.add_arc(arc_below.above, arc_above.below, site, above);
                self.watch(&arc_below.below, &arc_below.above, &site, new);
                self.watch(&far_side, &arc_above.below, &arc_above.above, above);
                above = new;
            }

            self.next_site += 1;
        }
    }

    /// The arc below the circle's place has shrunk to a point.
    fn end_arc(&mut self, event: usize) {
        let CircleEvent { circle, place: last, .. } = self.circles[event];
        let first = self.beach.previous(last);
        let (edge_a, edge_b) = (self.beach.get(first).edge, self.beach.get(last).edge);
        let (a, mut b) = (self.beach.get(first).border.below, self.beach.get(last).border.above);

        if !a.is_segment() && b.is_segment() && b.end == a.start {
            b = b.swapped();
        }

        let edge = self.diagram.add_vertex(&a, &b, &circle, edge_a, edge_b);
        let place = self.beach.get_mut(first);
        place.border.above = b;
        place.edge = edge;
        self.beach.remove(last);
        self.circle_queue.pop();

        if first != self.beach.first() {
            self.forget(first);
            let below = self.beach.get(self.beach.previous(first)).border.below;
            self.watch(&below, &a, &b, first);
        }

        let next = self.beach.next(first);

        if next != END {
            self.forget(next);
            let above = self.beach.get(next).border.above;
            self.watch(&a, &b, &above, next);
        }
    }

    fn forget(&mut self, place: usize) {
        let circle = std::mem::replace(&mut self.beach.get_mut(place).circle, NONE);

        if circle != NONE {
            self.circles[circle].is_active = false;
        }
    }

    /// Notes where the arc of `b` will end, if it does.
    fn watch(&mut self, a: &Site, b: &Site, c: &Site, place: usize) {
        if let Some(circle) = circle_of(a, b, c) {
            let event = self.circles.len();
            self.circles.push(CircleEvent { circle, place, is_active: true });
            self.circle_queue.push(CircleKey { right: circle.right, y: circle.y, event });
            self.beach.get_mut(place).circle = event;
        }
    }
}
