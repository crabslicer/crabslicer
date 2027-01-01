// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: clipper.engine.cpp, clipper.engine.h and clipper.core.h in deps_src/clipper2, which are
// Angus Johnson's Clipper2 2.0.1 (https://www.angusj.com, Boost Software License 1.0), and ClipperZUtils.

//! Unites, intersects and subtracts polygons, by Vatti's algorithm.
//!
//! A line sweeps over the polygons from the largest y to the smallest, so "bottom" is where y is largest. The edges it
//! crosses are the *active* edges, kept from left to right. Where an edge starts, ends or crosses another, its winding
//! count says whether it bounds the result, and if so a point is added to an output ring.
//!
//! The original links edges, points and rings with pointers. Here they are numbers into lists. The steps, and their
//! order, are the original's, because the order decides where each ring of the result starts.

use std::collections::BinaryHeap;
use std::fmt;
use std::ops::{Index, IndexMut};

use crabslicer_geometry::Point;

use crate::ring::{
    Place, Rectangle, area_of_triangle, closest_on, cross, cross_to, distance_to_line, do_cross, is_path_in_path,
    turns_back,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Intersection,
    Union,
    Difference,
    Xor,
}

/// Which points are inside, by how many times the outlines run round them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillRule {
    EvenOdd,
    #[default]
    NonZero,
    Positive,
    Negative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Subject,
    Clip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipError {
    /// The sweep met polygons it could not resolve.
    Failed,

    /// A coordinate is beyond ±2^61.
    OutOfRange,
}

impl fmt::Display for ClipError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            ClipError::Failed => "the polygons could not be clipped",
            ClipError::OutOfRange => "a polygon reaches too far from the origin",
        })
    }
}

impl std::error::Error for ClipError {}

/// Rings by what they lie in: the outermost, their holes, the islands in those, and so on.
///
/// Now and then a ring is beside the one it lies in instead of under it. The way it runs tells: holes run clockwise.
#[derive(Clone, Debug, Default)]
pub struct Tree<P = Point> {
    pub nodes: Vec<Node<P>>,

    /// The outermost rings, as numbers into `nodes`.
    pub roots: Vec<usize>,

    /// What is left of open paths, which lie in nothing.
    pub open: Vec<Vec<P>>,
}

#[derive(Clone, Debug, Default)]
pub struct Node<P = Point> {
    pub points: Vec<P>,
    pub children: Vec<usize>,
}

/// A point that tells which contour it is from, or where two crossed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spot<M> {
    pub x: i64,
    pub y: i64,
    pub mark: M,
}

impl<M: Mark> Spot<M> {
    pub(crate) fn new(x: i64, y: i64) -> Self {
        Self { x, y, mark: M::default() }
    }

    /// Whether both are in the same place, whatever their marks.
    pub(crate) fn is_at(self, other: Self) -> bool {
        (self.x, self.y) == (other.x, other.y)
    }
}

impl<M> From<Spot<M>> for Point {
    fn from(spot: Spot<M>) -> Self {
        Point::new(spot.x, spot.y)
    }
}

/// What points carry besides their place: nothing, or a number.
pub trait Mark: Copy + Default + Eq {
    const IS_USED: bool;

    /// The mark of `point`, where an edge between the first two ends crosses one between the others.
    fn of_crossing(ends: [Spot<Self>; 4], point: Spot<Self>, crossings: &mut Vec<(Self, Self)>) -> Self;
}

impl Mark for () {
    const IS_USED: bool = false;

    fn of_crossing(_: [Spot<Self>; 4], _: Spot<Self>, _: &mut Vec<(Self, Self)>) {}
}

impl Mark for i64 {
    const IS_USED: bool = true;

    /// Where a contour crosses itself, its own. For two contours, their marks are added to `crossings`, and the mark
    /// is that place counted from -1 downwards.
    fn of_crossing(ends: [Spot<Self>; 4], _: Spot<Self>, crossings: &mut Vec<(Self, Self)>) -> Self {
        let mut ends = ends.map(|end| end.mark);
        ends.sort_unstable();
        let first = ends[0];

        let Some(&second) = ends.iter().find(|&&mark| mark != first) else {
            return first;
        };

        crossings.push((first, second));

        -(crossings.len() as i64)
    }
}

/// How wide a line is at a point. What cuts it has no width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Width(pub i64);

impl Mark for Width {
    const IS_USED: bool = true;

    /// Between those at the ends of the line.
    fn of_crossing(
        [start, end, other_start, other_end]: [Spot<Self>; 4],
        point: Spot<Self>,
        _: &mut Vec<(Self, Self)>,
    ) -> Self {
        let is_line = start.mark.0 > 0 || end.mark.0 > 0;
        let (start, end) = if is_line { (start, end) } else { (other_start, other_end) };

        // The original takes the width for a third dimension, in which the point is at zero.
        let squared_distance = |spot: Spot<Self>| {
            [spot.x - start.x, spot.y - start.y, spot.mark.0 - start.mark.0]
                .map(|side| side as f64 * side as f64)
                .iter()
                .fold(0.0, |sum, square| sum + square)
        };

        let share = (squared_distance(point) / squared_distance(end)).sqrt();

        Self(start.mark.0 + ((end.mark.0 - start.mark.0) as f64 * share) as i64)
    }
}

/// Clips polygons without marks.
pub type Clipper = Sweep<()>;

type Id = u32;
const NONE: Id = u32::MAX;

/// Sums and differences of two coordinates still fit.
pub(crate) const MAX_COORDINATE: i64 = i64::MAX / 4;

pub(crate) fn is_in_range(points: &[Point]) -> bool {
    let is_near = |value: i64| (-MAX_COORDINATE..=MAX_COORDINATE).contains(&value);
    points.iter().all(|point| is_near(point.x) && is_near(point.y))
}

struct Arena<T>(Vec<T>);

impl<T> Arena<T> {
    fn push(&mut self, value: T) -> Id {
        self.0.push(value);
        self.0.len() as Id - 1
    }
}

impl<T> Index<Id> for Arena<T> {
    type Output = T;

    fn index(&self, id: Id) -> &T {
        &self.0[id as usize]
    }
}

impl<T> IndexMut<Id> for Arena<T> {
    fn index_mut(&mut self, id: Id) -> &mut T {
        &mut self.0[id as usize]
    }
}

/// A point of the input.
#[derive(Clone, Copy)]
struct Vertex<M> {
    point: Spot<M>,
    next: Id,
    prev: Id,
    starts_open: bool,
    ends_open: bool,
    is_maximum: bool,
    is_minimum: bool,
}

impl<M> Vertex<M> {
    fn is_open_end(&self) -> bool {
        self.starts_open || self.ends_open
    }
}

/// Where two bounds start, the bottom of a valley.
#[derive(Clone, Copy)]
struct Minimum {
    vertex: Id,
    role: Role,
    is_open: bool,
}

/// The neighbour that an edge runs along with. Neither bounds the result meanwhile.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joined {
    No,
    Left,
    Right,
}

#[derive(Clone, Copy)]
struct Edge<M> {
    bottom: Spot<M>,
    top: Spot<M>,

    /// Where it crosses the sweep line.
    x: i64,

    /// Change of x for each y. A horizontal edge has the smallest number when it heads right, else the largest.
    slope: f64,

    /// 1 or -1, by whether it runs upwards in the input.
    direction: i32,
    wind: i32,

    /// The winding count of the other role's polygons.
    other_wind: i32,

    /// The output ring this edge bounds.
    ring: Id,
    prev: Id,
    next: Id,
    sorted_prev: Id,
    sorted_next: Id,

    /// Where the next run of sorted edges starts.
    jump: Id,

    /// The input point at its top.
    vertex: Id,
    minimum: Id,
    role: Role,
    is_open: bool,
    is_left: bool,
    joined: Joined,
}

impl<M: Mark> Edge<M> {
    fn is_horizontal(&self) -> bool {
        self.top.y == self.bottom.y
    }

    fn bounds_result(&self) -> bool {
        self.ring != NONE
    }

    fn x_at(&self, y: i64) -> i64 {
        if y == self.top.y || self.top.x == self.bottom.x {
            self.top.x
        } else if y == self.bottom.y {
            self.bottom.x
        } else {
            self.bottom.x.wrapping_add((self.slope * (y - self.bottom.y) as f64).round_ties_even() as i64)
        }
    }

    fn set_slope(&mut self) {
        let (bottom, top) = (self.bottom, self.top);
        let height = (top.y - bottom.y) as f64;

        self.slope = if height != 0.0 {
            (top.x - bottom.x) as f64 / height
        } else if top.x > bottom.x {
            -f64::MAX
        } else {
            f64::MAX
        };
    }
}

#[derive(Clone, Copy)]
struct Crossing<M> {
    first: Id,
    second: Id,
    point: Spot<M>,
}

#[derive(Clone, Copy)]
struct OutPoint<M> {
    point: Spot<M>,
    next: Id,
    prev: Id,
    ring: Id,

    /// Whether a horizontal run starts here.
    starts_run: bool,
}

struct Ring<M> {
    /// The ring it may lie in.
    owner: Id,
    front: Id,
    back: Id,
    points: Id,
    node: Option<usize>,

    /// Rings that were once one with this.
    splits: Option<Vec<Id>>,

    /// The ring whose owner was last looked for among the splits, so that none is visited twice.
    searched_for: Id,
    bounds: Rectangle,
    path: Vec<Spot<M>>,
    is_open: bool,
}

/// Output points beside each other at one height, where rings may have to be joined.
#[derive(Clone, Copy)]
struct Run {
    left: Id,
    right: Id,
    is_left_to_right: bool,
}

/// What is left of the polygons and of the open paths.
type Parts<P> = (Vec<Vec<P>>, Vec<Vec<P>>);

/// The same, and the marks of the pairs that crossed.
type Traced<M> = (Parts<Spot<M>>, Vec<(M, M)>);

/// Polygons to clip, whose points carry marks.
pub struct Sweep<M> {
    vertices: Arena<Vertex<M>>,
    minima: Arena<Minimum>,
    edges: Arena<Edge<M>>,
    points: Arena<OutPoint<M>>,
    rings: Arena<Ring<M>>,

    /// The leftmost active edge.
    first: Id,

    /// The first sorted edge, or the first horizontal one that waits.
    first_sorted: Id,
    next_minimum: Id,
    scanlines: BinaryHeap<i64>,
    crossings: Vec<Crossing<M>>,
    runs: Vec<Run>,
    joins: Vec<(Id, Id)>,
    marks: Vec<(M, M)>,
    bottom_y: i64,
    operation: Operation,
    rule: FillRule,
    makes_tree: bool,
    has_open_paths: bool,
    keeps_collinear: bool,
    is_reversed: bool,
    error: Option<ClipError>,
}

impl<M: Mark> Default for Sweep<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl Sweep<()> {
    /// Adds closed contours. Those with fewer than three points are left out.
    pub fn add<'a>(&mut self, paths: impl IntoIterator<Item = &'a [Point]>, role: Role) {
        paths.into_iter().for_each(|path| self.add_path(path, (), role, true));
    }

    /// Adds open paths, which are cut but do not enclose anything.
    pub fn add_open<'a>(&mut self, paths: impl IntoIterator<Item = &'a [Point]>) {
        paths.into_iter().for_each(|path| self.add_path(path, (), Role::Subject, false));
    }

    /// The outlines and holes of the result, which run opposite ways.
    pub fn execute(self, operation: Operation, rule: FillRule) -> Result<Vec<Vec<Point>>, ClipError> {
        Ok(self.execute_all(operation, rule)?.0)
    }

    /// What is left of the polygons and, apart from them, of the open paths.
    pub fn execute_all(self, operation: Operation, rule: FillRule) -> Result<Parts<Point>, ClipError> {
        let ((closed, open), _) = self.execute_marked(operation, rule)?;
        Ok((without_marks(closed), without_marks(open)))
    }

    /// The result with every ring under the one it lies in.
    pub fn execute_tree(mut self, operation: Operation, rule: FillRule) -> Result<Tree, ClipError> {
        self.run(operation, rule, true)?;
        let Tree { nodes, roots, open } = self.build_tree()?;
        let nodes = nodes.into_iter().map(|node| Node { points: to_points(node.points), children: node.children });

        Ok(Tree { nodes: nodes.collect(), roots, open: without_marks(open) })
    }
}

fn to_points<M>(path: Vec<Spot<M>>) -> Vec<Point> {
    path.into_iter().map(Point::from).collect()
}

fn without_marks<M>(paths: Vec<Vec<Spot<M>>>) -> Vec<Vec<Point>> {
    paths.into_iter().map(to_points).collect()
}

impl<M: Mark> Sweep<M> {
    pub fn new() -> Self {
        Self {
            vertices: Arena(Vec::new()),
            minima: Arena(Vec::new()),
            edges: Arena(Vec::new()),
            points: Arena(Vec::new()),
            rings: Arena(Vec::new()),
            first: NONE,
            first_sorted: NONE,
            next_minimum: 0,
            scanlines: BinaryHeap::new(),
            crossings: Vec::new(),
            runs: Vec::new(),
            joins: Vec::new(),
            marks: Vec::new(),
            bottom_y: 0,
            operation: Operation::Union,
            rule: FillRule::NonZero,
            makes_tree: false,
            has_open_paths: false,
            keeps_collinear: false,
            is_reversed: false,
            error: None,
        }
    }

    /// Keeps points in the middle of straight sides.
    pub fn keeping_collinear(mut self) -> Self {
        self.keeps_collinear = true;
        self
    }

    /// Makes outlines run clockwise and holes counter-clockwise.
    pub fn reversed(mut self) -> Self {
        self.is_reversed = true;
        self
    }

    pub fn add_path(&mut self, points: &[Point], mark: M, role: Role, is_closed: bool) {
        self.add_marked(points, |_| mark, role, is_closed);
    }

    /// Adds a path whose points each have a mark.
    pub fn add_marked(&mut self, points: &[Point], mark: impl Fn(usize) -> M, role: Role, is_closed: bool) {
        if !is_in_range(points) {
            self.error = Some(ClipError::OutOfRange);

            return;
        }

        self.has_open_paths |= !is_closed;

        let first = self.vertices.0.len() as Id;

        for (index, &Point { x, y }) in points.iter().enumerate() {
            let point = Spot { x, y, mark: mark(index) };

            if index > 0 && self.vertices.0.last().is_some_and(|last| last.point.is_at(point)) {
                continue;
            }

            let id = self.vertices.0.len() as Id;

            self.vertices.push(Vertex {
                point,
                next: id + 1,
                prev: id.wrapping_sub(1),
                starts_open: false,
                ends_open: false,
                is_maximum: false,
                is_minimum: false,
            });
        }

        let count = self.vertices.0.len() as Id - first;

        if count < 2 || count == 2 && is_closed {
            self.vertices.0.truncate(first as usize);

            return;
        }

        let mut last = first + count - 1;

        if is_closed && self.vertices[last].point.is_at(self.vertices[first].point) {
            last -= 1;
        }

        self.vertices[last].next = first;
        self.vertices[first].prev = last;
        self.find_minima(first, role, !is_closed);
    }

    fn find_minima(&mut self, first: Id, role: Role, is_open: bool) {
        let first_y = self.vertices[first].point.y;
        let was_going_up;

        if is_open {
            let mut vertex = self.vertices[first].next;

            while vertex != first && self.vertices[vertex].point.y == first_y {
                vertex = self.vertices[vertex].next;
            }

            was_going_up = self.vertices[vertex].point.y <= first_y;
            self.vertices[first].starts_open = true;

            if was_going_up {
                self.add_minimum(first, role, true);
            } else {
                self.vertices[first].is_maximum = true;
            }
        } else {
            let mut vertex = self.vertices[first].prev;

            while vertex != first && self.vertices[vertex].point.y == first_y {
                vertex = self.vertices[vertex].prev;
            }

            // Only open paths can be flat.
            if vertex == first {
                return;
            }

            was_going_up = self.vertices[vertex].point.y > first_y;
        }

        let mut is_going_up = was_going_up;
        let mut before = first;
        let mut vertex = self.vertices[first].next;

        while vertex != first {
            let (y, y_before) = (self.vertices[vertex].point.y, self.vertices[before].point.y);

            if y > y_before && is_going_up {
                self.vertices[before].is_maximum = true;
                is_going_up = false;
            } else if y < y_before && !is_going_up {
                is_going_up = true;
                self.add_minimum(before, role, is_open);
            }

            before = vertex;
            vertex = self.vertices[vertex].next;
        }

        if is_open {
            self.vertices[before].ends_open = true;

            if is_going_up {
                self.vertices[before].is_maximum = true;
            } else {
                self.add_minimum(before, role, is_open);
            }
        } else if is_going_up != was_going_up {
            if was_going_up {
                self.add_minimum(before, role, false);
            } else {
                self.vertices[before].is_maximum = true;
            }
        }
    }

    fn add_minimum(&mut self, vertex: Id, role: Role, is_open: bool) {
        if !self.vertices[vertex].is_minimum {
            self.vertices[vertex].is_minimum = true;
            self.minima.push(Minimum { vertex, role, is_open });
        }
    }

    /// As `execute_all`, with the marks of the points and of the pairs that crossed.
    pub fn execute_marked(mut self, operation: Operation, rule: FillRule) -> Result<Traced<M>, ClipError> {
        self.run(operation, rule, false)?;
        let parts = self.build_paths();

        Ok((parts, self.marks))
    }

    fn run(&mut self, operation: Operation, rule: FillRule, makes_tree: bool) -> Result<(), ClipError> {
        (self.operation, self.rule, self.makes_tree) = (operation, rule, makes_tree);

        if let Some(error) = self.error {
            return Err(error);
        }

        let vertices = &self.vertices;
        let place = |minimum: &Minimum| vertices[minimum.vertex].point;
        self.minima.0.sort_by_key(|minimum| (-place(minimum).y, place(minimum).x));
        self.scanlines.extend(self.minima.0.iter().map(|minimum| place(minimum).y));

        let Some(mut y) = self.pop_scanline() else {
            return Ok(());
        };

        while self.error.is_none() {
            self.start_edges(y);
            self.do_horizontals();

            if !self.runs.is_empty() {
                self.pair_runs();
                self.runs.clear();
            }

            self.bottom_y = y;

            match self.pop_scanline() {
                Some(next) => y = next,
                None => break,
            }

            if self.find_crossings(y) {
                self.do_crossings();
            }

            self.do_tops(y);
            self.do_horizontals();
        }

        match self.error {
            Some(error) => Err(error),
            None => {
                self.join_runs();

                Ok(())
            }
        }
    }

    fn pop_scanline(&mut self) -> Option<i64> {
        let y = self.scanlines.pop()?;

        while self.scanlines.peek() == Some(&y) {
            self.scanlines.pop();
        }

        Some(y)
    }

    fn fail(&mut self) {
        self.error = Some(ClipError::Failed);
    }

    // ---- Edges ----

    fn next_vertex(&self, edge: Id) -> Id {
        let edge = &self.edges[edge];
        let vertex = &self.vertices[edge.vertex];

        if edge.direction > 0 { vertex.next } else { vertex.prev }
    }

    fn next_point(&self, edge: Id) -> Spot<M> {
        self.vertices[self.next_vertex(edge)].point
    }

    /// The top of the other edge that starts where this one does.
    fn other_top(&self, edge: Id) -> Spot<M> {
        let edge = &self.edges[edge];
        let vertex = &self.vertices[edge.vertex];
        let vertex = if edge.direction > 0 { self.vertices[vertex.prev].prev } else { self.vertices[vertex.next].next };

        self.vertices[vertex].point
    }

    fn is_maximum(&self, edge: Id) -> bool {
        self.vertices[self.edges[edge].vertex].is_maximum
    }

    fn is_open_end(&self, edge: Id) -> bool {
        self.vertices[self.edges[edge].vertex].is_open_end()
    }

    fn is_front(&self, edge: Id) -> bool {
        self.rings[self.edges[edge].ring].front == edge
    }

    /// The nearest edge to the left that bounds the result.
    fn bounding_before(&self, edge: Id) -> Id {
        let mut before = self.edges[edge].prev;

        while before != NONE && (self.edges[before].is_open || !self.edges[before].bounds_result()) {
            before = self.edges[before].prev;
        }

        before
    }

    /// Where a horizontal edge and those that follow it at the same height end, if that is a maximum.
    fn level_maximum(&self, edge: Id) -> Id {
        let Edge { vertex: mut id, direction, is_open, .. } = self.edges[edge];

        loop {
            let vertex = &self.vertices[id];
            let next = if direction > 0 { vertex.next } else { vertex.prev };

            if self.vertices[next].point.y != vertex.point.y || is_open && (vertex.ends_open || vertex.is_maximum) {
                break;
            }

            id = next;
        }

        if self.vertices[id].is_maximum { id } else { NONE }
    }

    fn contributes_closed(&self, edge: Id) -> bool {
        let Edge { wind, other_wind, role, .. } = self.edges[edge];

        let is_boundary = match self.rule {
            FillRule::EvenOdd => true,
            FillRule::NonZero => wind.abs() == 1,
            FillRule::Positive => wind == 1,
            FillRule::Negative => wind == -1,
        };

        if !is_boundary {
            return false;
        }

        let is_in_other = match self.rule {
            FillRule::Positive => other_wind > 0,
            FillRule::Negative => other_wind < 0,
            _ => other_wind != 0,
        };

        match self.operation {
            Operation::Intersection => is_in_other,
            Operation::Union => !is_in_other,
            Operation::Difference => is_in_other == (role == Role::Clip),
            Operation::Xor => true,
        }
    }

    fn contributes_open(&self, edge: Id) -> bool {
        let Edge { wind, other_wind, .. } = self.edges[edge];

        let is_in = |wind: i32| match self.rule {
            FillRule::Positive => wind > 0,
            FillRule::Negative => wind < 0,
            _ => wind != 0,
        };

        match self.operation {
            Operation::Intersection => is_in(other_wind),
            Operation::Union => !is_in(wind) && !is_in(other_wind),
            _ => !is_in(other_wind),
        }
    }

    /// An edge's winding count is the higher one of the areas on its two sides.
    fn count_closed(&mut self, id: Id) {
        let Edge { role, direction, .. } = self.edges[id];
        let mut before = self.edges[id].prev;

        while before != NONE && (self.edges[before].role != role || self.edges[before].is_open) {
            before = self.edges[before].prev;
        }

        let mut wind = direction;
        let mut other_wind = self.edges[id].other_wind;

        let mut other = if before == NONE {
            self.first
        } else {
            let neighbour = &self.edges[before];

            if self.rule != FillRule::EvenOdd {
                let is_outside = neighbour.wind * neighbour.direction < 0;

                // Outside the polygon to the left and in no other, it is the first one's edge.
                if !is_outside || neighbour.wind.abs() > 1 {
                    let is_opposite = neighbour.direction * direction < 0;
                    wind = if is_opposite { neighbour.wind } else { neighbour.wind + direction };
                }
            }

            other_wind = neighbour.other_wind;

            neighbour.next
        };

        while other != id {
            let edge = &self.edges[other];

            if edge.role != role && !edge.is_open {
                if self.rule == FillRule::EvenOdd {
                    other_wind = i32::from(other_wind == 0);
                } else {
                    other_wind += edge.direction;
                }
            }

            other = edge.next;
        }

        let edge = &mut self.edges[id];
        (edge.wind, edge.other_wind) = (wind, other_wind);
    }

    fn count_open(&mut self, id: Id) {
        let (mut wind, mut other_wind) = (self.edges[id].wind, self.edges[id].other_wind);
        let is_even_odd = self.rule == FillRule::EvenOdd;
        let mut other = self.first;

        while other != id {
            let edge = &self.edges[other];
            let step = if is_even_odd { 1 } else { edge.direction };

            if edge.role == Role::Clip {
                other_wind += step;
            } else if !edge.is_open {
                wind += step;
            }

            other = edge.next;
        }

        if is_even_odd {
            (wind, other_wind) = (wind & 1, other_wind & 1);
        }

        let edge = &mut self.edges[id];
        (edge.wind, edge.other_wind) = (wind, other_wind);
    }

    /// Whether the new edge belongs to the right of the other one.
    fn is_right_of(&self, resident: Id, newcomer: Id) -> bool {
        let (old, new) = (&self.edges[resident], &self.edges[newcomer]);

        if new.x != old.x {
            return new.x > old.x;
        }

        let turn = cross(old.top, new.bottom, new.top);

        if turn != 0 {
            return turn < 0;
        }

        // They run along each other. What follows decides.
        if !self.is_maximum(resident) && old.top.y > new.top.y {
            return cross(new.bottom, old.top, self.next_point(resident)) <= 0;
        }

        if !self.is_maximum(newcomer) && new.top.y > old.top.y {
            return cross(new.bottom, new.top, self.next_point(newcomer)) >= 0;
        }

        let y = new.bottom.y;
        let start = self.vertices[self.minima[old.minimum].vertex].point.y;

        if old.bottom.y != y || start != y || old.is_left != new.is_left {
            return new.is_left;
        }

        let other_top = self.other_top(resident);

        if cross(other_top, old.bottom, old.top) == 0 {
            return true;
        }

        (cross(other_top, new.bottom, self.other_top(newcomer)) > 0) == new.is_left
    }

    fn insert_left(&mut self, id: Id) {
        let first = self.first;

        if first == NONE || !self.is_right_of(first, id) {
            self.edges[id].prev = NONE;
            self.edges[id].next = first;

            if first != NONE {
                self.edges[first].prev = id;
            }

            self.first = id;

            return;
        }

        let mut before = first;

        loop {
            let next = self.edges[before].next;

            if next == NONE || !self.is_right_of(next, id) {
                break;
            }

            before = next;
        }

        // Two joined edges stay together.
        if self.edges[before].joined == Joined::Right {
            before = self.edges[before].next;
        }

        self.insert_after(before, id);
    }

    fn insert_after(&mut self, before: Id, id: Id) {
        let next = self.edges[before].next;
        self.edges[id].next = next;
        self.edges[id].prev = before;
        self.edges[before].next = id;

        if next != NONE {
            self.edges[next].prev = id;
        }
    }

    fn new_edge(&mut self, minimum: Id, direction: i32) -> Id {
        let Minimum { vertex, role, is_open } = self.minima[minimum];
        let bottom = self.vertices[vertex].point;
        let vertex = if direction > 0 { self.vertices[vertex].next } else { self.vertices[vertex].prev };

        let mut edge = Edge {
            bottom,
            top: self.vertices[vertex].point,
            x: bottom.x,
            slope: 0.0,
            direction,
            wind: 0,
            other_wind: 0,
            ring: NONE,
            prev: NONE,
            next: NONE,
            sorted_prev: NONE,
            sorted_next: NONE,
            jump: NONE,
            vertex,
            minimum,
            role,
            is_open,
            is_left: false,
            joined: Joined::No,
        };

        edge.set_slope();

        self.edges.push(edge)
    }

    /// Starts the two edges of every valley at this height.
    fn start_edges(&mut self, y: i64) {
        while (self.next_minimum as usize) < self.minima.0.len() {
            let minimum = self.next_minimum;
            let vertex = self.vertices[self.minima[minimum].vertex];

            if vertex.point.y != y {
                break;
            }

            self.next_minimum += 1;

            let mut left = if vertex.starts_open { NONE } else { self.new_edge(minimum, -1) };
            let mut right = if vertex.ends_open { NONE } else { self.new_edge(minimum, 1) };

            if left == NONE {
                (left, right) = (right, NONE);
            } else if right != NONE {
                let (a, b) = (&self.edges[left], &self.edges[right]);

                let is_swapped = if a.is_horizontal() {
                    a.slope == -f64::MAX
                } else if b.is_horizontal() {
                    b.slope == f64::MAX
                } else {
                    a.slope < b.slope
                };

                if is_swapped {
                    (left, right) = (right, left);
                }
            }

            self.edges[left].is_left = true;
            self.insert_left(left);

            let contributes = if self.edges[left].is_open {
                self.count_open(left);

                self.contributes_open(left)
            } else {
                self.count_closed(left);

                self.contributes_closed(left)
            };

            if right != NONE {
                self.start_right(left, right, contributes);
            } else if contributes {
                self.start_open_path(left, self.edges[left].bottom);
            }

            self.queue(left);
        }
    }

    fn start_right(&mut self, left: Id, right: Id, contributes: bool) {
        let Edge { bottom, wind, other_wind, .. } = self.edges[left];

        let edge = &mut self.edges[right];
        (edge.is_left, edge.wind, edge.other_wind) = (false, wind, other_wind);
        self.insert_after(left, right);

        if contributes {
            self.start_ring(left, right, bottom, true);

            if !self.edges[left].is_horizontal() {
                self.join_left(left, bottom, false);
            }
        }

        loop {
            let next = self.edges[right].next;

            if next == NONE || !self.is_right_of(next, right) {
                break;
            }

            self.cross_edges(right, next, bottom);
            self.swap(right, next);
        }

        if !self.edges[right].is_horizontal() {
            self.join_right(right, bottom, false);
        }

        self.queue(right);
    }

    /// Horizontal edges wait until all others at this height have started or ended.
    fn queue(&mut self, id: Id) {
        if self.edges[id].is_horizontal() {
            self.push_horizontal(id);
        } else {
            self.scanlines.push(self.edges[id].top.y);
        }
    }

    fn push_horizontal(&mut self, id: Id) {
        self.edges[id].sorted_next = self.first_sorted;
        self.first_sorted = id;
    }

    /// Swaps an edge with the one to its right.
    fn swap(&mut self, left: Id, right: Id) {
        let next = self.edges[right].next;
        let prev = self.edges[left].prev;

        if next != NONE {
            self.edges[next].prev = left;
        }

        if prev == NONE {
            self.first = right;
        } else {
            self.edges[prev].next = right;
        }

        (self.edges[right].prev, self.edges[right].next) = (prev, left);
        (self.edges[left].prev, self.edges[left].next) = (right, next);
    }

    fn remove(&mut self, id: Id) {
        let Edge { prev, next, .. } = self.edges[id];

        if prev == NONE && next == NONE && id != self.first {
            return;
        }

        if prev == NONE {
            self.first = next;
        } else {
            self.edges[prev].next = next;
        }

        if next != NONE {
            self.edges[next].prev = prev;
        }
    }

    /// Goes on with the edge that follows this one upwards.
    fn advance(&mut self, id: Id) {
        let vertex = self.next_vertex(id);
        let top = self.vertices[vertex].point;

        let edge = &mut self.edges[id];
        edge.bottom = edge.top;
        edge.vertex = vertex;
        edge.top = top;
        edge.x = edge.bottom.x;
        edge.set_slope();

        let bottom = edge.bottom;

        if edge.joined != Joined::No {
            self.split(id, bottom);
        }

        if self.edges[id].is_horizontal() {
            if !self.edges[id].is_open {
                self.trim_horizontal(id);
            }

            return;
        }

        self.scanlines.push(top.y);
        self.join_left(id, bottom, false);
        self.join_right(id, bottom, true);
    }

    /// Takes the horizontal edges that follow one into it.
    fn trim_horizontal(&mut self, id: Id) {
        let mut is_trimmed = false;

        loop {
            let point = self.next_point(id);
            let Edge { bottom, top, .. } = self.edges[id];

            if point.y != top.y || self.keeps_collinear && (point.x < top.x) != (bottom.x < top.x) {
                break;
            }

            let vertex = self.next_vertex(id);
            (self.edges[id].vertex, self.edges[id].top) = (vertex, point);
            is_trimmed = true;

            if self.is_maximum(id) {
                break;
            }
        }

        if is_trimmed {
            self.edges[id].set_slope();
        }
    }

    // ---- Output rings ----

    fn new_ring(&mut self) -> Id {
        self.rings.push(Ring {
            owner: NONE,
            front: NONE,
            back: NONE,
            points: NONE,
            node: None,
            splits: None,
            searched_for: NONE,
            bounds: Rectangle::default(),
            path: Vec::new(),
            is_open: false,
        })
    }

    /// A point linked only to itself.
    fn new_point(&mut self, point: Spot<M>, ring: Id) -> Id {
        let id = self.points.0.len() as Id;
        self.points.push(OutPoint { point, next: id, prev: id, ring, starts_run: false })
    }

    fn link(&mut self, before: Id, after: Id) {
        self.points[before].next = after;
        self.points[after].prev = before;
    }

    fn next(&self, point: Id) -> Id {
        self.points[point].next
    }

    fn prev(&self, point: Id) -> Id {
        self.points[point].prev
    }

    fn at(&self, point: Id) -> Spot<M> {
        self.points[point].point
    }

    /// The ring itself, or the one it became part of.
    fn real_ring(&self, mut ring: Id) -> Id {
        while ring != NONE && self.rings[ring].points == NONE {
            ring = self.rings[ring].owner;
        }

        ring
    }

    fn is_owned_by(&self, mut ring: Id, owner: Id) -> bool {
        while ring != NONE && ring != owner {
            ring = self.rings[ring].owner;
        }

        ring != NONE
    }

    fn set_owner(&mut self, ring: Id, owner: Id) {
        self.rings[owner].owner = self.real_ring(self.rings[owner].owner);

        if self.is_owned_by(owner, ring) {
            self.rings[owner].owner = self.rings[ring].owner;
        }

        self.rings[ring].owner = owner;
    }

    fn set_sides(&mut self, ring: Id, front: Id, back: Id) {
        (self.rings[ring].front, self.rings[ring].back) = (front, back);
    }

    fn swap_sides(&mut self, ring: Id) {
        let next = self.next(self.rings[ring].points);
        let ring = &mut self.rings[ring];
        std::mem::swap(&mut ring.front, &mut ring.back);
        ring.points = next;
    }

    /// Lets go of an edge's ring, which the edge was one side of.
    fn leave_ring(&mut self, edge: Id) {
        let ring = self.edges[edge].ring;

        if self.rings[ring].front == edge {
            self.rings[ring].front = NONE;
        } else {
            self.rings[ring].back = NONE;
        }

        self.edges[edge].ring = NONE;
    }

    fn start_ring(&mut self, left: Id, right: Id, point: Spot<M>, is_new: bool) -> Id {
        let ring = self.new_ring();
        self.edges[left].ring = ring;
        self.edges[right].ring = ring;

        let is_left_front = if self.edges[left].is_open {
            self.rings[ring].is_open = true;

            self.edges[left].direction > 0
        } else {
            let before = self.bounding_before(left);

            if before == NONE {
                is_new
            } else {
                if self.makes_tree {
                    self.set_owner(ring, self.edges[before].ring);
                }

                self.is_front(before) != is_new
            }
        };

        if is_left_front {
            self.set_sides(ring, left, right);
        } else {
            self.set_sides(ring, right, left);
        }

        let point = self.new_point(point, ring);
        self.rings[ring].points = point;

        point
    }

    fn start_open_path(&mut self, edge: Id, point: Spot<M>) -> Id {
        let ring = self.new_ring();
        self.rings[ring].is_open = true;

        if self.edges[edge].direction > 0 {
            self.set_sides(ring, edge, NONE);
        } else {
            self.set_sides(ring, NONE, edge);
        }

        self.edges[edge].ring = ring;

        let point = self.new_point(point, ring);
        self.rings[ring].points = point;

        point
    }

    /// Ends the two edges of a peak. Gives the point there, unless this fails.
    fn end_ring(&mut self, left: Id, right: Id, point: Spot<M>) -> Option<Id> {
        for edge in [left, right] {
            if self.edges[edge].joined != Joined::No {
                self.split(edge, point);
            }
        }

        if self.is_front(left) == self.is_front(right) {
            if self.is_open_end(left) {
                self.swap_sides(self.edges[left].ring);
            } else if self.is_open_end(right) {
                self.swap_sides(self.edges[right].ring);
            } else {
                self.fail();

                return None;
            }
        }

        let result = self.add_point(left, point);
        let (ring, other) = (self.edges[left].ring, self.edges[right].ring);

        if ring == other {
            self.rings[ring].points = result;

            if self.makes_tree {
                let before = self.bounding_before(left);

                if before == NONE {
                    self.rings[ring].owner = NONE;
                } else {
                    self.set_owner(ring, self.edges[before].ring);
                }
            }

            let Ring { front, back, .. } = self.rings[ring];
            self.edges[front].ring = NONE;
            self.edges[back].ring = NONE;
            self.set_sides(ring, NONE, NONE);

            let owner = self.rings[ring].owner;

            if owner != NONE && self.rings[owner].front == NONE {
                self.rings[ring].owner = self.real_ring(owner);
            }
        } else {
            let is_left_kept = if self.edges[left].is_open { self.edges[left].direction < 0 } else { ring < other };

            if is_left_kept {
                self.join_rings(left, right);
            } else {
                self.join_rings(right, left);
            }
        }

        Some(result)
    }

    /// Adds the points of the second edge's ring to the first one's.
    fn join_rings(&mut self, edge: Id, other: Id) {
        let (kept, emptied) = (self.edges[edge].ring, self.edges[other].ring);
        let (start, other_start) = (self.rings[kept].points, self.rings[emptied].points);
        let (end, other_end) = (self.next(start), self.next(other_start));

        self.link(start, other_end);
        self.link(other_start, end);

        if self.is_front(edge) {
            let front = self.rings[emptied].front;
            self.rings[kept].points = other_start;
            self.rings[kept].front = front;

            if front != NONE {
                self.edges[front].ring = kept;
            }
        } else {
            let back = self.rings[emptied].back;
            self.rings[kept].back = back;

            if back != NONE {
                self.edges[back].ring = kept;
            }
        }

        self.set_sides(emptied, NONE, NONE);
        self.rings[emptied].points = NONE;

        if self.is_open_end(edge) {
            self.rings[emptied].points = self.rings[kept].points;
            self.rings[kept].points = NONE;
        } else {
            self.set_owner(emptied, kept);
        }

        self.edges[edge].ring = NONE;
        self.edges[other].ring = NONE;
    }

    /// Adds a point to an edge's ring, on the edge's side. Gives the point that was there already, if one was.
    fn add_point(&mut self, edge: Id, point: Spot<M>) -> Id {
        let ring = self.edges[edge].ring;
        let is_front = self.is_front(edge);
        let front = self.rings[ring].points;
        let back = self.next(front);
        let neighbour = if is_front { front } else { back };

        if self.at(neighbour).is_at(point) {
            return neighbour;
        }

        let new = self.new_point(point, ring);
        self.link(new, back);
        self.link(front, new);

        if is_front {
            self.rings[ring].points = new;
        }

        new
    }

    /// The point this edge added last.
    fn last_point(&self, edge: Id) -> Id {
        let points = self.rings[self.edges[edge].ring].points;
        if self.is_front(edge) { points } else { self.next(points) }
    }

    fn swap_rings(&mut self, a: Id, b: Id) {
        let (ring, other) = (self.edges[a].ring, self.edges[b].ring);

        if ring == other {
            let ring = &mut self.rings[ring];
            std::mem::swap(&mut ring.front, &mut ring.back);

            return;
        }

        for (ring, from, to) in [(ring, a, b), (other, b, a)] {
            if ring != NONE {
                let ring = &mut self.rings[ring];
                let side = if ring.front == from { &mut ring.front } else { &mut ring.back };
                *side = to;
            }
        }

        (self.edges[a].ring, self.edges[b].ring) = (other, ring);
    }

    // ---- Crossings ----

    /// Gives an output point its mark, where two edges cross.
    fn mark(&mut self, point: Id, a: Id, b: Id) {
        if !M::IS_USED {
            return;
        }

        // Ends of the subject's edge come first.
        let (a, b) = if self.edges[a].role == Role::Subject { (a, b) } else { (b, a) };
        let (a, b) = (&self.edges[a], &self.edges[b]);
        let ends = [a.bottom, a.top, b.bottom, b.top];
        let Spot { x, y, .. } = self.at(point);
        let place = Spot::new(x, y);

        self.points[point].point.mark = match ends.iter().find(|end| end.is_at(place)) {
            Some(end) => end.mark,
            None => M::of_crossing(ends, place, &mut self.marks),
        };
    }

    /// Where the open path crosses a polygon, it starts or ends.
    fn cross_open(&mut self, open: Id, closed: Id, point: Spot<M>) {
        if self.edges[closed].joined != Joined::No {
            self.split(closed, point);
        }

        let Edge { wind, role, .. } = self.edges[closed];

        let is_boundary = match self.rule {
            FillRule::Positive => wind == 1,
            FillRule::Negative => wind == -1,
            _ => wind.abs() == 1,
        };

        let is_ignored = match self.operation {
            Operation::Union => !self.edges[closed].bounds_result(),
            _ => role == Role::Subject,
        };

        if !is_boundary || is_ignored {
            return;
        }

        let result = if self.edges[open].bounds_result() {
            let result = self.add_point(open, point);
            self.leave_ring(open);

            result
        } else {
            let start = self.vertices[self.minima[self.edges[open].minimum].vertex];

            // At the bottom of a valley, its other side may have started already.
            if point.is_at(start.point) && !start.is_open_end() {
                let other = self.other_side(open);

                if other != NONE && self.edges[other].bounds_result() {
                    let ring = self.edges[other].ring;
                    self.edges[open].ring = ring;

                    if self.edges[open].direction > 0 {
                        self.set_sides(ring, open, other);
                    } else {
                        self.set_sides(ring, other, open);
                    }

                    return;
                }
            }

            self.start_open_path(open, point)
        };

        self.mark(result, open, closed);
    }

    /// The other edge from the same valley, if it is still near.
    fn other_side(&self, id: Id) -> Id {
        let Edge { minimum, bottom, .. } = self.edges[id];

        for step in [|edge: &Edge<M>| edge.next, |edge: &Edge<M>| edge.prev] {
            let mut other = step(&self.edges[id]);

            while other != NONE {
                let edge = &self.edges[other];

                if edge.minimum == minimum {
                    return other;
                }

                if !edge.is_horizontal() && !bottom.is_at(edge.bottom) {
                    break;
                }

                other = step(edge);
            }
        }

        NONE
    }

    fn cross_edges(&mut self, a: Id, b: Id, point: Spot<M>) {
        if self.has_open_paths {
            match (self.edges[a].is_open, self.edges[b].is_open) {
                (true, true) => return,
                (true, false) => return self.cross_open(a, b, point),
                (false, true) => return self.cross_open(b, a, point),
                (false, false) => {}
            }
        }

        for edge in [a, b] {
            if self.edges[edge].joined != Joined::No {
                self.split(edge, point);
            }
        }

        self.cross_winds(a, b);

        let (first, second) = (self.edges[a], self.edges[b]);
        let is_same_role = first.role == second.role;

        let depth = |wind: i32| match self.rule {
            FillRule::Positive => wind,
            FillRule::Negative => -wind,
            _ => wind.abs(),
        };

        let (wind, other_wind) = (depth(first.wind), depth(second.wind));
        let is_shallow = |wind: i32| wind == 0 || wind == 1;

        if !first.bounds_result() && !is_shallow(wind) || !second.bounds_result() && !is_shallow(other_wind) {
            return;
        }

        match (first.bounds_result(), second.bounds_result()) {
            (true, true) => {
                let is_peak =
                    !is_shallow(wind) || !is_shallow(other_wind) || !is_same_role && self.operation != Operation::Xor;

                if is_peak {
                    if let Some(point) = self.end_ring(a, b, point) {
                        self.mark(point, a, b);
                    }
                } else if self.is_front(a) || first.ring == second.ring {
                    // Polygons that only touch at a point are kept apart.
                    let end = self.end_ring(a, b, point);
                    let start = self.start_ring(a, b, point, false);

                    if let Some(end) = end {
                        self.mark(end, a, b);
                    }

                    self.mark(start, a, b);
                } else {
                    let point_a = self.add_point(a, point);
                    let point_b = self.add_point(b, point);
                    self.mark(point_a, a, b);
                    self.mark(point_b, a, b);
                    self.swap_rings(a, b);
                }
            }
            (true, false) | (false, true) => {
                let point = self.add_point(if first.bounds_result() { a } else { b }, point);
                self.mark(point, a, b);
                self.swap_rings(a, b);
            }
            (false, false) => {
                let is_in_other = depth(first.other_wind) > 0 && depth(second.other_wind) > 0;
                let is_out_of_other = depth(first.other_wind) <= 0 && depth(second.other_wind) <= 0;

                let is_start = !is_same_role
                    || wind == 1
                        && other_wind == 1
                        && match self.operation {
                            Operation::Union => is_out_of_other,
                            Operation::Difference if first.role == Role::Clip => is_in_other,
                            Operation::Difference => is_out_of_other,
                            Operation::Xor => true,
                            Operation::Intersection => is_in_other,
                        };

                if is_start {
                    let point = self.start_ring(a, b, point, false);
                    self.mark(point, a, b);
                }
            }
        }
    }

    /// Changes the winding counts of two edges for having changed places.
    fn cross_winds(&mut self, a: Id, b: Id) {
        let (first, second) = (self.edges[a], self.edges[b]);
        let is_even_odd = self.rule == FillRule::EvenOdd;
        let toggled = |wind: i32| i32::from(wind == 0);
        let moved = |wind: i32, step: i32| if wind + step == 0 { -wind } else { wind + step };

        if first.role != second.role {
            let (wind, other_wind) = if is_even_odd {
                (toggled(first.other_wind), toggled(second.other_wind))
            } else {
                (first.other_wind + second.direction, second.other_wind - first.direction)
            };

            (self.edges[a].other_wind, self.edges[b].other_wind) = (wind, other_wind);
        } else {
            let (wind, other_wind) = if is_even_odd {
                (second.wind, first.wind)
            } else {
                (moved(first.wind, second.direction), moved(second.wind, -first.direction))
            };

            (self.edges[a].wind, self.edges[b].wind) = (wind, other_wind);
        }
    }

    /// Sorts the active edges by where they will be at `y`, and notes every two that change places: a merge sort, in
    /// which only neighbours do.
    fn find_crossings(&mut self, y: i64) -> bool {
        if self.first == NONE || self.edges[self.first].next == NONE {
            return false;
        }

        let mut id = self.first;
        self.first_sorted = id;

        while id != NONE {
            let edge = &mut self.edges[id];
            (edge.sorted_prev, edge.sorted_next, edge.jump) = (edge.prev, edge.next, edge.next);
            edge.x = edge.x_at(y);
            id = edge.next;
        }

        let mut left = self.first_sorted;

        while left != NONE && self.edges[left].jump != NONE {
            let mut base_before = NONE;

            while left != NONE && self.edges[left].jump != NONE {
                let mut base = left;
                let mut right = self.edges[left].jump;
                let mut left_end = right;
                let right_end = self.edges[right].jump;
                self.edges[left].jump = right_end;

                while left != left_end && right != right_end {
                    if self.edges[right].x >= self.edges[left].x {
                        left = self.edges[left].sorted_next;
                        continue;
                    }

                    let mut passed = self.edges[right].sorted_prev;

                    loop {
                        self.add_crossing(passed, right, y);

                        if passed == left {
                            break;
                        }

                        passed = self.edges[passed].sorted_prev;
                    }

                    let moved = right;
                    right = self.take_sorted(moved);
                    left_end = right;
                    self.insert_sorted(moved, left);

                    if left == base {
                        base = moved;
                        self.edges[base].jump = right_end;

                        if base_before == NONE {
                            self.first_sorted = base;
                        } else {
                            self.edges[base_before].jump = base;
                        }
                    }
                }

                base_before = base;
                left = right_end;
            }

            left = self.first_sorted;
        }

        !self.crossings.is_empty()
    }

    fn take_sorted(&mut self, id: Id) -> Id {
        let Edge { sorted_prev, sorted_next, .. } = self.edges[id];

        if sorted_next != NONE {
            self.edges[sorted_next].sorted_prev = sorted_prev;
        }

        self.edges[sorted_prev].sorted_next = sorted_next;

        sorted_next
    }

    fn insert_sorted(&mut self, id: Id, next: Id) {
        let prev = self.edges[next].sorted_prev;
        self.edges[id].sorted_prev = prev;

        if prev != NONE {
            self.edges[prev].sorted_next = id;
        }

        self.edges[id].sorted_next = next;
        self.edges[next].sorted_prev = id;
    }

    fn add_crossing(&mut self, first: Id, second: Id, top_y: i64) {
        let (a, b) = (&self.edges[first], &self.edges[second]);
        let mut point = cross_to([a.bottom, a.top], [b.bottom, b.top]).unwrap_or_else(|| Spot::new(a.x, top_y));

        // Rounding may put it outside the two scanlines.
        if point.y > self.bottom_y || point.y < top_y {
            let (slope, other_slope) = (a.slope.abs(), b.slope.abs());

            if slope > 100.0 && (other_slope <= 100.0 || slope > other_slope) {
                point = closest_on(point, a.bottom, a.top);
            } else if other_slope > 100.0 {
                point = closest_on(point, b.bottom, b.top);
            } else {
                point.y = if point.y < top_y { top_y } else { self.bottom_y };
                point.x = if slope < other_slope { a.x_at(point.y) } else { b.x_at(point.y) };
            }
        }

        self.crossings.push(Crossing { first, second, point });
    }

    fn do_crossings(&mut self) {
        let mut crossings = std::mem::take(&mut self.crossings);
        crossings.sort_by_key(|crossing| (-crossing.point.y, crossing.point.x));

        for index in 0..crossings.len() {
            // Only neighbours can change places, so one that is not ready waits for a later one.
            let is_ready = |crossing: &Crossing<M>| {
                let edge = &self.edges[crossing.first];

                edge.next == crossing.second || edge.prev == crossing.second
            };

            let Some(ahead) = crossings[index..].iter().position(is_ready) else {
                self.fail();
                break;
            };

            crossings.swap(index, index + ahead);
            let Crossing { first, second, point } = crossings[index];

            self.cross_edges(first, second, point);
            self.swap(first, second);
            self.edges[first].x = point.x;
            self.edges[second].x = point.x;
            self.join_left(second, point, true);
            self.join_right(first, point, true);
        }

        crossings.clear();
        self.crossings = crossings;
    }

    // ---- Horizontal edges ----

    fn do_horizontals(&mut self) {
        while self.first_sorted != NONE {
            let id = self.first_sorted;
            self.first_sorted = self.edges[id].sorted_next;
            self.do_horizontal(id);
        }
    }

    /// The left and right ends, and whether it heads right.
    fn horizontal_span(&self, id: Id, maximum: Id) -> (i64, i64, bool) {
        let Edge { bottom, top, x, next, .. } = self.edges[id];

        if bottom.x == top.x {
            let mut other = next;

            while other != NONE && self.edges[other].vertex != maximum {
                other = self.edges[other].next;
            }

            (x, x, other != NONE)
        } else if x < top.x {
            (x, top.x, true)
        } else {
            (top.x, x, false)
        }
    }

    fn start_run(&mut self, point: Id) {
        if !self.rings[self.points[point].ring].is_open {
            self.runs.push(Run { left: point, right: NONE, is_left_to_right: true });
        }
    }

    fn do_horizontal(&mut self, id: Id) {
        let is_open = self.edges[id].is_open;
        let y = self.edges[id].bottom.y;
        let maximum = self.level_maximum(id);
        let (mut left, mut right, mut heads_right) = self.horizontal_span(id, maximum);

        if self.edges[id].bounds_result() {
            let Edge { x, bottom, .. } = self.edges[id];
            let point = self.add_point(id, Spot { x, y, mark: bottom.mark });
            self.start_run(point);
        }

        loop {
            loop {
                let other = if heads_right { self.edges[id].next } else { self.edges[id].prev };

                if other == NONE {
                    break;
                }

                if self.edges[other].vertex == maximum {
                    self.end_horizontal(id, other, maximum, heads_right);

                    return;
                }

                // One that ends in a peak goes on until it meets the peak's other side.
                if maximum != self.edges[id].vertex || self.is_open_end(id) {
                    let x = self.edges[other].x;

                    if heads_right && x > right || !heads_right && x < left || self.ends_before(id, other, heads_right)
                    {
                        break;
                    }
                }

                let point = Spot::new(self.edges[other].x, y);

                if heads_right {
                    self.cross_edges(id, other, point);
                    self.swap(id, other);
                    self.join_left(other, point, false);
                } else {
                    self.cross_edges(other, id, point);
                    self.swap(other, id);
                    self.join_right(other, point, false);
                }

                self.edges[id].x = self.edges[other].x;

                if self.edges[id].bounds_result() {
                    self.start_run(self.last_point(id));
                }
            }

            let top = self.edges[id].top;

            if is_open && self.is_open_end(id) {
                if self.edges[id].bounds_result() {
                    self.add_point(id, top);
                    self.leave_ring(id);
                }

                self.remove(id);

                return;
            }

            if self.next_point(id).y != top.y {
                break;
            }

            if self.edges[id].bounds_result() {
                self.add_point(id, top);
            }

            self.advance(id);
            (left, right, heads_right) = self.horizontal_span(id, maximum);
        }

        if self.edges[id].bounds_result() {
            let point = self.add_point(id, self.edges[id].top);
            self.start_run(point);
        }

        self.advance(id);
    }

    /// Whether a horizontal edge turns upwards before it crosses the other one.
    fn ends_before(&self, id: Id, other: Id, heads_right: bool) -> bool {
        let edge = &self.edges[other];

        if edge.x != self.edges[id].top.x || edge.is_horizontal() {
            return false;
        }

        let point = self.next_point(id);
        let x = edge.x_at(point.y);

        // An open path goes on over a polygon's edge that it touches.
        let is_cut = edge.is_open && edge.role != self.edges[id].role && !edge.bounds_result();

        match heads_right {
            true => x > point.x || !is_cut && x == point.x,
            false => x < point.x || !is_cut && x == point.x,
        }
    }

    fn end_horizontal(&mut self, id: Id, other: Id, maximum: Id, heads_right: bool) {
        if self.edges[id].bounds_result() {
            if self.edges[other].joined != Joined::No {
                self.split(other, self.edges[other].top);
            }

            while self.edges[id].vertex != maximum {
                self.add_point(id, self.edges[id].top);
                self.advance(id);
            }

            let top = self.edges[id].top;

            if heads_right {
                self.end_ring(id, other, top);
            } else {
                self.end_ring(other, id, top);
            }
        }

        self.remove(other);
        self.remove(id);
    }

    // ---- Tops ----

    fn do_tops(&mut self, y: i64) {
        self.first_sorted = NONE;
        let mut id = self.first;

        while id != NONE {
            let top = self.edges[id].top;

            if top.y == y {
                self.edges[id].x = top.x;

                if self.is_maximum(id) {
                    id = self.do_maximum(id);
                    continue;
                }

                if self.edges[id].bounds_result() {
                    self.add_point(id, top);
                }

                self.advance(id);

                if self.edges[id].is_horizontal() {
                    self.push_horizontal(id);
                }
            } else {
                self.edges[id].x = self.edges[id].x_at(y);
            }

            id = self.edges[id].next;
        }
    }

    /// Ends an edge at a peak, and gives the next one to look at.
    fn do_maximum(&mut self, id: Id) -> Id {
        let Edge { prev, top, vertex, is_open, .. } = self.edges[id];
        let mut next = self.edges[id].next;

        if self.is_open_end(id) {
            if self.edges[id].bounds_result() {
                self.add_point(id, top);
            }

            if !self.edges[id].is_horizontal() {
                if self.edges[id].bounds_result() {
                    self.leave_ring(id);
                }

                self.remove(id);
            }

            return next;
        }

        let mut other = next;

        while other != NONE && self.edges[other].vertex != vertex {
            other = self.edges[other].next;
        }

        // The other side is horizontal.
        if other == NONE {
            return next;
        }

        if self.edges[id].joined != Joined::No {
            self.split(id, top);
        }

        if self.edges[other].joined != Joined::No {
            self.split(other, self.edges[other].top);
        }

        while next != other {
            self.cross_edges(id, next, top);
            self.swap(id, next);
            next = self.edges[id].next;
        }

        if self.edges[id].bounds_result() {
            self.end_ring(id, other, top);
        }

        if is_open {
            self.remove(other);
            self.remove(id);
        } else {
            self.remove(id);
            self.remove(other);
        }

        if prev == NONE { self.first } else { self.edges[prev].next }
    }

    // ---- Edges along each other ----

    /// Parts two edges that ran along each other.
    fn split(&mut self, id: Id, point: Spot<M>) {
        let (left, right) =
            if self.edges[id].joined == Joined::Right { (id, self.edges[id].next) } else { (self.edges[id].prev, id) };

        self.edges[left].joined = Joined::No;
        self.edges[right].joined = Joined::No;
        self.start_ring(left, right, point, true);
    }

    fn join_left(&mut self, id: Id, point: Spot<M>, is_crossing: bool) {
        let prev = self.edges[id].prev;

        if prev != NONE && self.are_together(id, prev, point, is_crossing.then_some(0.25)) {
            self.join(prev, id, point);
        }
    }

    fn join_right(&mut self, id: Id, point: Spot<M>, is_crossing: bool) {
        let next = self.edges[id].next;

        if next != NONE && self.are_together(id, next, point, is_crossing.then_some(0.35)) {
            self.join(id, next, point);
        }
    }

    /// Whether two neighbours run along each other from here upwards. With `slack`, the other one may pass the point
    /// at that squared distance.
    fn are_together(&self, id: Id, other: Id, point: Spot<M>, slack: Option<f64>) -> bool {
        let (edge, other) = (&self.edges[id], &self.edges[other]);

        if [edge, other].iter().any(|edge| !edge.bounds_result() || edge.is_horizontal() || edge.is_open) {
            return false;
        }

        // Too short to matter.
        if (point.y < edge.top.y + 2 || point.y < other.top.y + 2)
            && (edge.bottom.y > point.y || other.bottom.y > point.y)
        {
            return false;
        }

        let is_near = match slack {
            Some(slack) => distance_to_line(point, other.bottom, other.top) <= slack,
            None => edge.x == other.x,
        };

        is_near && cross(edge.top, point, other.top) == 0
    }

    fn join(&mut self, left: Id, right: Id, point: Spot<M>) {
        match self.edges[left].ring.cmp(&self.edges[right].ring) {
            std::cmp::Ordering::Equal => {
                self.end_ring(left, right, point);
            }
            std::cmp::Ordering::Less => self.join_rings(left, right),
            std::cmp::Ordering::Greater => self.join_rings(right, left),
        }

        self.edges[left].joined = Joined::Right;
        self.edges[right].joined = Joined::Left;
    }

    // ---- Horizontal runs ----

    /// Finds how far the points beside a run's start are at the same height. Gives whether the run is of use.
    fn stretch_run(&mut self, run: &mut Run) -> bool {
        let start = run.left;
        let ring = self.real_ring(self.points[start].ring);
        let y = self.at(start).y;
        let (mut before, mut after) = (start, start);

        if self.rings[ring].front != NONE {
            let first = self.rings[ring].points;
            let last = self.next(first);

            while before != last && self.at(self.prev(before)).y == y {
                before = self.prev(before);
            }

            while after != first && self.at(self.next(after)).y == y {
                after = self.next(after);
            }
        } else {
            while self.prev(before) != after && self.at(self.prev(before)).y == y {
                before = self.prev(before);
            }

            while self.next(after) != before && self.at(self.next(after)).y == y {
                after = self.next(after);
            }
        }

        let (x, other_x) = (self.at(before).x, self.at(after).x);

        if x != other_x {
            let is_left_to_right = x < other_x;
            let (left, right) = if is_left_to_right { (before, after) } else { (after, before) };
            *run = Run { left, right, is_left_to_right };

            if !self.points[left].starts_run {
                self.points[left].starts_run = true;

                return true;
            }
        }

        run.right = NONE;

        false
    }

    /// Finds the runs at this height that overlap and head opposite ways. Their rings are joined at the end.
    fn pair_runs(&mut self) {
        let mut runs = std::mem::take(&mut self.runs);
        runs.retain_mut(|run| self.stretch_run(run));
        runs.sort_by_key(|run| self.at(run.left).x);

        for index in 0..runs.len() {
            for other in index + 1..runs.len() {
                let (a, b) = (runs[index], runs[other]);

                if self.at(b.left).x >= self.at(a.right).x
                    || a.is_left_to_right == b.is_left_to_right
                    || self.at(b.right).x <= self.at(a.left).x
                {
                    continue;
                }

                let y = self.at(a.left).y;
                let (forward, backward) = (Self::next as fn(&Self, Id) -> Id, Self::prev as fn(&Self, Id) -> Id);
                let (step_a, step_b) = if a.is_left_to_right { (forward, backward) } else { (backward, forward) };

                let left_a = self.follow(a.left, y, self.at(b.left).x, step_a);
                let left_b = self.follow(b.left, y, self.at(left_a).x, step_b);
                (runs[index].left, runs[other].left) = (left_a, left_b);

                let (from, to) = if a.is_left_to_right { (left_a, left_b) } else { (left_b, left_a) };
                let join = (self.double(from, true), self.double(to, false));
                self.joins.push(join);
            }
        }
    }

    /// The last point that way at the same height and not beyond `x`.
    fn follow(&self, mut point: Id, y: i64, x: i64, step: impl Fn(&Self, Id) -> Id) -> Id {
        loop {
            let next = step(self, point);

            if self.at(next).y != y || self.at(next).x > x {
                return point;
            }

            point = next;
        }
    }

    /// Adds a copy of a point, after or before it.
    fn double(&mut self, point: Id, is_after: bool) -> Id {
        let OutPoint { point: place, next, prev, ring, .. } = self.points[point];
        let copy = self.new_point(place, ring);
        let (before, after) = if is_after { (point, next) } else { (prev, point) };

        self.link(before, copy);
        self.link(copy, after);

        copy
    }

    fn claim_points(&mut self, ring: Id) {
        let first = self.rings[ring].points;
        let mut point = first;

        loop {
            self.points[point].ring = ring;
            point = self.next(point);

            if point == first {
                break;
            }
        }
    }

    fn join_runs(&mut self) {
        for (point, other) in std::mem::take(&mut self.joins) {
            let ring = self.real_ring(self.points[point].ring);
            let other_ring = self.real_ring(self.points[other].ring);
            let (after, before) = (self.next(point), self.prev(other));

            self.link(point, other);
            self.link(before, after);

            if ring != other_ring {
                self.rings[other_ring].points = NONE;

                if self.makes_tree {
                    self.set_owner(other_ring, ring);
                    self.move_splits(other_ring, ring);
                } else {
                    self.rings[other_ring].owner = ring;
                }

                continue;
            }

            // Joining a ring to itself makes two of it.
            let new = self.new_ring();
            self.rings[new].points = after;
            self.claim_points(new);

            if self.points[self.rings[ring].points].ring == new {
                self.rings[ring].points = point;
                self.points[point].ring = ring;
            }

            self.rings[new].owner = ring;

            if self.makes_tree {
                let (points, new_points) = (self.rings[ring].points, self.rings[new].points);

                if self.is_ring_in_ring(points, new_points) {
                    self.rings[ring].points = new_points;
                    self.rings[new].points = points;
                    self.claim_points(ring);
                    self.claim_points(new);
                } else if !self.is_ring_in_ring(new_points, points) {
                    self.rings[new].owner = self.rings[ring].owner;
                }

                self.rings[ring].splits.get_or_insert_default().push(new);
            }
        }
    }

    fn move_splits(&mut self, from: Id, to: Id) {
        if let Some(splits) = &mut self.rings[from].splits {
            let splits = std::mem::take(splits);
            let moved = splits.into_iter().filter(|&split| split != to);
            self.rings[to].splits.get_or_insert_default().extend(moved);
        }
    }

    // ---- Cleaning rings ----

    fn is_tiny_triangle(&self, point: Id) -> bool {
        let OutPoint { point: here, next, prev, .. } = self.points[point];
        let (after, before) = (self.at(next), self.at(prev));
        let are_close = |a: Spot<M>, b: Spot<M>| (a.x - b.x).abs() < 2 && (a.y - b.y).abs() < 2;

        self.next(next) == prev && (are_close(before, after) || are_close(here, after) || are_close(here, before))
    }

    fn is_ring(&self, point: Id) -> bool {
        let OutPoint { next, prev, .. } = self.points[point];
        next != point && next != prev && !self.is_tiny_triangle(point)
    }

    /// Takes away points in the middle of straight sides, and mends where the ring crosses itself.
    fn clean(&mut self, ring: Id) {
        let ring = self.real_ring(ring);

        if ring == NONE || self.rings[ring].is_open {
            return;
        }

        let mut start = self.rings[ring].points;

        if !self.is_ring(start) {
            self.rings[ring].points = NONE;

            return;
        }

        let mut point = start;

        loop {
            let OutPoint { next, prev, .. } = self.points[point];
            let (before, here, after) = (self.at(prev), self.at(point), self.at(next));

            let is_idle = cross(before, here, after) == 0
                && (here.is_at(before)
                    || here.is_at(after)
                    || !self.keeps_collinear
                    || turns_back(before, here, after));

            if is_idle {
                if point == self.rings[ring].points {
                    self.rings[ring].points = prev;
                }

                self.link(prev, next);
                point = next;

                if !self.is_ring(point) {
                    self.rings[ring].points = NONE;

                    return;
                }

                start = point;
                continue;
            }

            point = next;

            if point == start {
                break;
            }
        }

        self.part_crossings(ring);
    }

    /// Makes a ring whose sides cross into several that do not.
    fn part_crossings(&mut self, ring: Id) {
        let mut point = self.rings[ring].points;
        let is_triangle = |sweep: &Self, point: Id| sweep.prev(point) == sweep.next(sweep.next(point));

        // Triangles cannot cross themselves.
        if is_triangle(self, point) {
            return;
        }

        loop {
            let prev = self.prev(point);
            let next = self.next(point);
            let second = self.next(next);
            let third = self.next(second);
            let side = [self.at(prev), self.at(point)];

            if !do_cross(side, [self.at(next), self.at(second)]) {
                point = next;
            } else if do_cross(side, [self.at(second), self.at(third)]) {
                // The side before crosses two in a row: a tiny spike.
                let copy = self.double(point, false);
                self.points[copy].point = self.at(second);
            } else {
                let first = self.rings[ring].points;

                if point == first || next == first {
                    self.rings[ring].points = self.prev(first);
                }

                self.part_crossing(ring, point);
                point = self.rings[ring].points;

                if point == NONE || is_triangle(self, point) {
                    return;
                }

                continue;
            }

            if point == self.rings[ring].points {
                return;
            }
        }
    }

    /// Cuts off the side after `point`, whose neighbours cross.
    fn part_crossing(&mut self, ring: Id, point: Id) {
        let (before, next) = (self.prev(point), self.next(point));
        let after = self.next(next);
        self.rings[ring].points = before;

        let ends = [before, point, next, after].map(|point| self.at(point));
        let mut place = cross_to([ends[0], ends[1]], [ends[2], ends[3]]).unwrap_or_default();

        if M::IS_USED && !ends.iter().any(|end| end.is_at(place)) {
            place.mark = M::of_crossing(ends, place, &mut self.marks);
        }

        let area = self.area(before);

        if area.abs() < 2.0 {
            self.rings[ring].points = NONE;

            return;
        }

        let cut_area = area_of_triangle(place, ends[1], ends[2]);

        if place.is_at(ends[0]) || place.is_at(ends[3]) {
            self.link(before, after);
        } else {
            let corner = self.new_point(place, self.points[before].ring);
            self.link(before, corner);
            self.link(corner, after);
        }

        // The ring's area is from before the cut, so the signs are only the same if what is cut off is larger than the
        // rest, or if there are more crossings.
        if cut_area.abs() < 1.0 || cut_area.abs() <= area.abs() && (cut_area > 0.0) != (area > 0.0) {
            return;
        }

        let new = self.new_ring();
        self.rings[new].owner = self.rings[ring].owner;
        self.points[point].ring = new;
        self.points[next].ring = new;

        let corner = self.new_point(place, new);
        self.link(next, corner);
        self.link(corner, point);
        self.rings[new].points = corner;

        if self.makes_tree {
            let (holder, split) = if self.is_ring_in_ring(before, corner) { (new, ring) } else { (ring, new) };
            self.rings[holder].splits.get_or_insert_default().push(split);
        }
    }

    fn area(&self, first: Id) -> f64 {
        let mut sum = 0.0;
        let mut point = first;

        loop {
            let OutPoint { point: here, next, prev, .. } = self.points[point];
            let before = self.at(prev);
            sum += (before.y + here.y) as f64 * (before.x - here.x) as f64;
            point = next;

            if point == first {
                return sum * 0.5;
            }
        }
    }

    // ---- What lies in what ----

    /// Goes round until two points in a row, leaving out those on the other ring, say the same. Tiny crossings that
    /// rounding causes do not matter then.
    fn is_ring_in_ring(&self, inner: Id, outer: Id) -> bool {
        let mut place = Place::On;
        let mut point = inner;

        loop {
            match self.place_in(self.at(point), outer) {
                Place::On => {}
                found if found == place => return found == Place::Inside,
                found => place = found,
            }

            point = self.next(point);

            if point == inner {
                break;
            }
        }

        is_path_in_path(&self.cleaned(inner), &self.cleaned(outer))
    }

    fn place_in(&self, spot: Spot<M>, mut first: Id) -> Place {
        if first == self.next(first) || self.prev(first) == self.next(first) {
            return Place::Outside;
        }

        let start = first;

        while self.at(first).y == spot.y {
            first = self.next(first);

            if first == start {
                return Place::Outside;
            }
        }

        let was_above = self.at(first).y < spot.y;
        let (mut is_above, mut is_inside) = (was_above, false);
        let mut point = self.next(first);

        while point != first {
            while point != first && if is_above { self.at(point).y < spot.y } else { self.at(point).y > spot.y } {
                point = self.next(point);
            }

            if point == first {
                break;
            }

            let (here, before) = (self.at(point), self.at(self.prev(point)));

            if here.y == spot.y {
                if here.x == spot.x || here.y == before.y && (spot.x < before.x) != (spot.x < here.x) {
                    return Place::On;
                }

                point = self.next(point);
                continue;
            }

            if spot.x > before.x && spot.x > here.x {
                is_inside = !is_inside;
            } else if spot.x >= here.x || spot.x >= before.x {
                let turn = cross(before, here, spot);

                if turn == 0 {
                    return Place::On;
                }

                is_inside ^= (turn < 0) == is_above;
            }

            is_above = !is_above;
            point = self.next(point);
        }

        if is_above != was_above {
            let turn = cross(self.at(self.prev(point)), self.at(point), spot);

            if turn == 0 {
                return Place::On;
            }

            is_inside ^= (turn < 0) == is_above;
        }

        if is_inside { Place::Inside } else { Place::Outside }
    }

    /// The ring without points in the middle of horizontal and vertical sides.
    fn cleaned(&self, first: Id) -> Vec<Spot<M>> {
        let is_idle = |before: Spot<M>, here: Spot<M>, after: Spot<M>| {
            here.x == after.x && here.x == before.x || here.y == after.y && here.y == before.y
        };

        let mut point = first;

        while self.next(point) != first && is_idle(self.at(self.prev(point)), self.at(point), self.at(self.next(point)))
        {
            point = self.next(point);
        }

        let mut before = self.at(point);
        let mut result = vec![before];
        point = self.next(point);

        while point != first {
            let here = self.at(point);

            if !is_idle(before, here, self.at(self.next(point))) {
                result.push(here);
                before = here;
            }

            point = self.next(point);
        }

        result
    }

    /// Makes sure that the ring is clean and its bounds are known. Gives whether anything is left of it.
    fn has_bounds(&mut self, ring: Id) -> bool {
        if self.rings[ring].points == NONE {
            return false;
        }

        if !self.rings[ring].bounds.is_empty() {
            return true;
        }

        self.clean(ring);

        let Some(path) = self.path_of(ring, false) else {
            return false;
        };

        self.rings[ring].bounds = Rectangle::of(&path);
        self.rings[ring].path = path;

        true
    }

    fn lies_in(&mut self, ring: Id, outer: Id) -> bool {
        self.has_bounds(outer)
            && self.rings[outer].bounds.contains(self.rings[ring].bounds)
            && self.is_ring_in_ring(self.rings[ring].points, self.rings[outer].points)
    }

    /// Looks for a ring that this one lies in among those that were once one with `holder`.
    fn find_owner_in_splits(&mut self, ring: Id, holder: Id) -> bool {
        let mut index = 0;

        // More may be added meanwhile.
        while let Some(&split) = self.rings[holder].splits.as_ref().and_then(|splits| splits.get(index)) {
            index += 1;

            if self.rings[split].points == NONE && self.rings[split].splits.is_some() {
                if self.rings[split].searched_for == ring {
                    continue;
                }

                self.rings[split].searched_for = ring;

                if self.find_owner_in_splits(ring, split) {
                    return true;
                }
            }

            let split = self.real_ring(split);

            if split == NONE || split == ring || self.rings[split].searched_for == ring {
                continue;
            }

            self.rings[split].searched_for = ring;

            if self.rings[split].splits.is_some() && self.find_owner_in_splits(ring, split) {
                return true;
            }

            if !self.lies_in(ring, split) {
                continue;
            }

            if self.is_owned_by(split, ring) {
                self.rings[split].owner = self.rings[ring].owner;
            }

            self.rings[ring].owner = split;

            return true;
        }

        false
    }

    fn find_owner(&mut self, ring: Id) -> Id {
        loop {
            let owner = self.rings[ring].owner;

            if owner == NONE {
                return NONE;
            }

            if self.rings[owner].splits.is_some() && self.find_owner_in_splits(ring, owner) {
                return self.rings[ring].owner;
            }

            let owner = self.rings[ring].owner;

            if self.lies_in(ring, owner) {
                return owner;
            }

            self.rings[ring].owner = self.rings[owner].owner;
        }
    }

    /// Puts a ring into the tree, after those it lies in.
    fn place_ring(&mut self, ring: Id, tree: &mut Tree<Spot<M>>) -> Result<(), ClipError> {
        let is_done = |sweep: &Self, ring: Id| sweep.rings[ring].node.is_some() || sweep.rings[ring].bounds.is_empty();

        if is_done(self, ring) {
            return Ok(());
        }

        let mut waiting = vec![ring];
        let mut owner = self.find_owner(ring);

        while owner != NONE && !is_done(self, owner) {
            if waiting.len() > self.rings.0.len() {
                return Err(ClipError::Failed);
            }

            waiting.push(owner);
            owner = self.find_owner(owner);
        }

        while let Some(ring) = waiting.pop() {
            let id = tree.nodes.len();
            let owner = self.rings[ring].owner;
            let node = if owner == NONE { None } else { self.rings[owner].node };

            match node {
                Some(node) => tree.nodes[node].children.push(id),
                None => tree.roots.push(id),
            }

            tree.nodes.push(Node { points: std::mem::take(&mut self.rings[ring].path), children: Vec::new() });
            self.rings[ring].node = Some(id);
        }

        Ok(())
    }

    // ---- Results ----

    fn path_of(&self, ring: Id, is_open: bool) -> Option<Vec<Spot<M>>> {
        let first = self.rings[ring].points;

        if first == NONE {
            return None;
        }

        let OutPoint { next, prev, .. } = self.points[first];

        if next == first || !is_open && next == prev {
            return None;
        }

        let step = |point: Id| if self.is_reversed { self.prev(point) } else { self.next(point) };
        let first = if self.is_reversed { first } else { next };
        let mut path = vec![self.at(first)];
        let mut point = step(first);

        while point != first {
            let place = self.at(point);

            if path.last().is_none_or(|last| !last.is_at(place)) {
                path.push(place);
            }

            point = step(point);
        }

        (is_open || path.len() != 3 || !self.is_tiny_triangle(first)).then_some(path)
    }

    fn build_paths(&mut self) -> Parts<Spot<M>> {
        let (mut closed, mut open) = (Vec::new(), Vec::new());
        let mut ring = 0;

        // Cleaning may add more.
        while (ring as usize) < self.rings.0.len() {
            if self.rings[ring].is_open {
                open.extend(self.path_of(ring, true));
            } else if self.rings[ring].points != NONE {
                self.clean(ring);
                closed.extend(self.path_of(ring, false));
            }

            ring += 1;
        }

        (closed, open)
    }

    fn build_tree(&mut self) -> Result<Tree<Spot<M>>, ClipError> {
        let mut tree = Tree { nodes: Vec::new(), roots: Vec::new(), open: Vec::new() };
        let mut ring = 0;

        while (ring as usize) < self.rings.0.len() {
            if self.rings[ring].is_open {
                tree.open.extend(self.path_of(ring, true));
            } else if self.has_bounds(ring) {
                self.place_ring(ring, &mut tree)?;
            }

            ring += 1;
        }

        Ok(tree)
    }
}
