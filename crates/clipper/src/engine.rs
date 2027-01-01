// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: deps_src/clipper/clipper.cpp, which is Angus Johnson's Clipper 6.4.2
// (https://www.angusj.com, Boost Software License 1.0) with changes by the Slic3r and PrusaSlicer authors.

//! Unites, intersects and subtracts polygons, by Vatti's algorithm.
//!
//! A line sweeps over the polygons from the largest y to the smallest, so "bottom" is where y is largest. The edges it
//! crosses are the *active* edges, kept from left to right. Where an edge starts, ends or crosses another, its winding
//! count says whether it bounds the result, and if so a point is added to an output ring.
//!
//! The original links edges, points and rings with pointers. Here they are numbers into three lists. The steps, and
//! their order, are the original's, because the order decides where each ring of the result starts.

use std::collections::BinaryHeap;
use std::fmt;
use std::ops::{Index, IndexMut};

use crabslicer_geometry::{Bounds, Point};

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
    /// A coordinate is beyond ±2^62.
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
#[derive(Clone, Debug, Default)]
pub struct Tree<P = Point> {
    pub nodes: Vec<Node<P>>,
    /// The outermost rings, and open paths, as numbers into `nodes`.
    pub roots: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Node<P = Point> {
    pub points: Vec<P>,
    pub children: Vec<usize>,
    pub is_open: bool,
}

impl<P: Default> Tree<P> {
    /// Takes away the frame that was added around everything, leaving what was in it.
    pub(crate) fn remove_outermost(&mut self) {
        self.roots = match self.roots[..] {
            [only] => std::mem::take(&mut self.nodes[only].children),
            _ => Vec::new(),
        };
    }
}

/// A point that tells which contour it is from, or where two crossed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spot<M> {
    pub x: i64,
    pub y: i64,
    pub mark: M,
}

impl<M: Mark> Spot<M> {
    fn new(x: i64, y: i64) -> Self {
        Self { x, y, mark: M::default() }
    }

    /// Whether both are in the same place, whatever their marks.
    fn is_at(self, other: Self) -> bool {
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

/// An edge that bounds no output ring.
const UNASSIGNED: i32 = -1;
/// The edge that would close an open path.
const SKIP: i32 = -2;
/// The slope of a horizontal edge.
const HORIZONTAL: f64 = -1.0e40;
const MAX_COORDINATE: i64 = 0x3FFF_FFFF_FFFF_FFFF;

struct Arena<T>(Vec<T>);

impl<T> Arena<T> {
    fn push(&mut self, value: T) -> Id {
        self.0.push(value);
        self.0.len() as Id - 1
    }

    fn ids(&self) -> std::ops::Range<Id> {
        0..self.0.len() as Id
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy)]
struct Edge<M> {
    bottom: Spot<M>,
    current: Spot<M>,
    top: Spot<M>,
    /// Change of x for each y, or `HORIZONTAL`.
    slope: f64,
    role: Role,
    side: Side,
    /// 1 or -1 by direction; 0 for an open path.
    wind_delta: i32,
    wind_count: i32,
    /// The winding count of the other role's polygons.
    wind_count2: i32,
    /// The output ring this edge bounds.
    out: i32,
    next: Id,
    prev: Id,
    /// The edge that follows this one upwards.
    next_in_bound: Id,
    next_active: Id,
    prev_active: Id,
    next_sorted: Id,
    prev_sorted: Id,
}

impl<M: Mark> Edge<M> {
    fn new(point: Spot<M>, role: Role, next: Id, prev: Id) -> Self {
        Self {
            bottom: Spot::default(),
            current: point,
            top: Spot::default(),
            slope: 0.0,
            role,
            side: Side::Left,
            wind_delta: 0,
            wind_count: 0,
            wind_count2: 0,
            out: UNASSIGNED,
            next,
            prev,
            next_in_bound: NONE,
            next_active: NONE,
            prev_active: NONE,
            next_sorted: NONE,
            prev_sorted: NONE,
        }
    }

    fn is_horizontal(&self) -> bool {
        self.slope == HORIZONTAL
    }

    fn x_at(&self, y: i64) -> i64 {
        if y == self.top.y {
            self.top.x
        } else {
            self.bottom.x.wrapping_add(round(self.slope * (y - self.bottom.y) as f64))
        }
    }

    /// So that a horizontal edge starts where the edge below it ends.
    fn reverse_horizontal(&mut self) {
        std::mem::swap(&mut self.top.x, &mut self.bottom.x);
        std::mem::swap(&mut self.top.mark, &mut self.bottom.mark);
    }

    fn is_maximum(&self, y: i64) -> bool {
        self.top.y == y && self.next_in_bound == NONE
    }

    fn is_intermediate(&self, y: i64) -> bool {
        self.top.y == y && self.next_in_bound != NONE
    }
}

/// Where two bounds start, the bottom of a valley.
#[derive(Clone, Copy)]
struct LocalMinimum {
    y: i64,
    left: Id,
    right: Id,
}

#[derive(Clone, Copy)]
struct Crossing<M> {
    first: Id,
    second: Id,
    point: Spot<M>,
}

#[derive(Clone, Copy)]
struct OutPoint<M> {
    ring: Id,
    point: Spot<M>,
    next: Id,
    prev: Id,
}

struct Ring {
    /// Itself, or the ring it was joined to.
    id: Id,
    is_hole: bool,
    is_open: bool,
    /// The ring to the left when this one began, which contains it or shares its container.
    first_left: Id,
    points: Id,
    bottom: Id,
}

/// Two points where rings share an edge, to be joined once the sweep is done.
#[derive(Clone, Copy)]
struct Join<M> {
    first: Id,
    second: Id,
    offset: Spot<M>,
}

/// Rounds 0.5 up to 1 and -0.5 up to 0.
///
/// What does not fit becomes the smallest number, as on x86. This happens: a horizontal edge that is left among the
/// active ones gets a place of about 1e40. C++ leaves the result open, and ARM's is the largest number.
pub(crate) fn round(value: f64) -> i64 {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;

    let rounded = if value == 0.499_999_999_999_999_94 { 0.0 } else { (value + 0.5).floor() };

    if (-LIMIT..LIMIT).contains(&rounded) { rounded as i64 } else { i64::MIN }
}

/// Whether dy1/dx1 equals dy2/dx2, exactly.
fn slopes_equal(dx1: i64, dy1: i64, dx2: i64, dy2: i64) -> bool {
    let left = dy1 as f64 * dx2 as f64;
    let right = dx1 as f64 * dy2 as f64;

    // Nearly all are further apart than rounding explains, which spares the slow exact product.
    if (left - right).abs() > (left.abs() + right.abs()) * 1e-15 {
        return false;
    }

    dy1 as i128 * dx2 as i128 == dx1 as i128 * dy2 as i128
}

fn are_collinear<M: Mark>(a: Spot<M>, b: Spot<M>, c: Spot<M>) -> bool {
    are_parallel(a, b, b, c)
}

fn are_parallel<M: Mark>(a: Spot<M>, b: Spot<M>, c: Spot<M>, d: Spot<M>) -> bool {
    slopes_equal(a.x.wrapping_sub(b.x), a.y.wrapping_sub(b.y), c.x.wrapping_sub(d.x), c.y.wrapping_sub(d.y))
}

fn slope_between<M: Mark>(a: Spot<M>, b: Spot<M>) -> f64 {
    if a.y == b.y { HORIZONTAL } else { (b.x - a.x) as f64 / (b.y - a.y) as f64 }
}

fn is_between<M: Mark>(a: Spot<M>, middle: Spot<M>, b: Spot<M>) -> bool {
    if a.is_at(b) || a.is_at(middle) || b.is_at(middle) {
        false
    } else if a.x != b.x {
        (middle.x > a.x) == (middle.x < b.x)
    } else {
        (middle.y > a.y) == (middle.y < b.y)
    }
}

fn spans_overlap(a1: i64, a2: i64, b1: i64, b2: i64) -> bool {
    a1.min(a2) < b1.max(b2) && b1.min(b2) < a1.max(a2)
}

fn crossing_point<M: Mark>(first: &Edge<M>, second: &Edge<M>) -> Spot<M> {
    if first.slope == second.slope {
        let y = first.current.y;
        return Spot::new(first.x_at(y), y);
    }

    let beside = |x: i64, other: &Edge<M>| {
        if other.is_horizontal() {
            other.bottom.y
        } else {
            round(x as f64 / other.slope + other.bottom.y as f64 - other.bottom.x as f64 / other.slope)
        }
    };

    let mut point = if first.slope == 0.0 {
        Spot::new(first.bottom.x, beside(first.bottom.x, second))
    } else if second.slope == 0.0 {
        Spot::new(second.bottom.x, beside(second.bottom.x, first))
    } else {
        let b1 = first.bottom.x as f64 - first.bottom.y as f64 * first.slope;
        let b2 = second.bottom.x as f64 - second.bottom.y as f64 * second.slope;
        let q = (b2 - b1) / (first.slope - second.slope);
        let x = if first.slope.abs() < second.slope.abs() { first.slope * q + b1 } else { second.slope * q + b2 };

        Spot::new(round(x), round(q))
    };

    if point.y < first.top.y || point.y < second.top.y {
        point.y = first.top.y.max(second.top.y);
        point.x = if first.slope.abs() < second.slope.abs() { first } else { second }.x_at(point.y);
    }

    // Not below the line that sweeps.
    if point.y > first.current.y {
        point.y = first.current.y;
        point.x = if first.slope.abs() > second.slope.abs() { second } else { first }.x_at(point.y);
    }

    point
}

/// Clips polygons once: add them, then ask for the result as rings or as a tree.
pub struct Sweep<M> {
    edges: Arena<Edge<M>>,
    minima: Vec<LocalMinimum>,
    points: Arena<OutPoint<M>>,
    rings: Arena<Ring>,
    joins: Vec<Join<M>>,
    /// Horizontal edges that may turn out to be shared.
    ghost_joins: Vec<Join<M>>,
    crossings: Vec<Crossing<M>>,
    marked_crossings: Crossings<M>,
    /// The heights at which the sweep stops next.
    scanlines: BinaryHeap<i64>,
    maxima: Vec<i64>,
    active: Id,
    sorted: Id,
    operation: Operation,
    subject_rule: FillRule,
    clip_rule: FillRule,
    is_out_of_range: bool,
    wants_tree: bool,
    reverses: bool,
    strictly_simple: bool,
}

impl<M: Mark> Default for Sweep<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipper {
    /// Adds closed polygons.
    pub fn add<'a>(&mut self, paths: impl IntoIterator<Item = &'a [Point]>, role: Role) {
        paths.into_iter().for_each(|path| self.add_path(path, (), role, true));
    }

    /// Adds open paths, which can only be cut, not cut others.
    pub fn add_open<'a>(&mut self, paths: impl IntoIterator<Item = &'a [Point]>) {
        paths.into_iter().for_each(|path| self.add_path(path, (), Role::Subject, false));
    }

    pub fn execute(mut self, operation: Operation, rule: FillRule) -> Result<Vec<Vec<Point>>, ClipError> {
        self.sweep(operation, rule, false)?;

        Ok(self
            .rings
            .ids()
            .map(|ring| self.ring_points(ring))
            .filter(|points: &Vec<Point>| points.len() >= 2)
            .collect())
    }

    pub fn execute_tree(mut self, operation: Operation, rule: FillRule) -> Result<Tree, ClipError> {
        self.sweep(operation, rule, true)?;

        Ok(self.build_tree())
    }
}

/// The marks of the two contours at each crossing.
pub(crate) type Crossings<M> = Vec<(M, M)>;

impl<M: Mark> Sweep<M> {
    pub fn new() -> Self {
        Self {
            edges: Arena(Vec::new()),
            minima: Vec::new(),
            points: Arena(Vec::new()),
            rings: Arena(Vec::new()),
            joins: Vec::new(),
            ghost_joins: Vec::new(),
            crossings: Vec::new(),
            marked_crossings: Vec::new(),
            scanlines: BinaryHeap::new(),
            maxima: Vec::new(),
            active: NONE,
            sorted: NONE,
            operation: Operation::Union,
            subject_rule: FillRule::NonZero,
            clip_rule: FillRule::NonZero,
            is_out_of_range: false,
            wants_tree: false,
            reverses: false,
            strictly_simple: false,
        }
    }

    /// Outlines come out clockwise and holes counter-clockwise.
    pub fn reversed(mut self) -> Self {
        self.reverses = true;
        self
    }

    /// Splits rings that touch themselves. Slow for long ones.
    pub fn strictly_simple(mut self) -> Self {
        self.strictly_simple = true;
        self
    }

    /// The parts of the paths, each as the points it runs through.
    pub(crate) fn execute_marked(
        mut self,
        operation: Operation,
        rule: FillRule,
    ) -> Result<(Tree<Spot<M>>, Crossings<M>), ClipError> {
        self.sweep(operation, rule, true)?;
        let tree = self.build_tree();

        Ok((tree, self.marked_crossings))
    }

    // ---- Input ----

    pub(crate) fn add_path(&mut self, path: &[Point], mark: M, role: Role, is_closed: bool) {
        self.add_marked(path, |_| mark, role, is_closed);
    }

    /// Adds a path with a mark for each of its points.
    pub(crate) fn add_marked(&mut self, path: &[Point], mark: impl Fn(usize) -> M, role: Role, is_closed: bool) {
        let mut count = path.len();

        while is_closed && count > 1 && path[count - 1] == path[0] {
            count -= 1;
        }

        while count > 1 && path[count - 1] == path[count - 2] {
            count -= 1;
        }

        if count < if is_closed { 3 } else { 2 } {
            return;
        }

        let path = &path[..count];

        if path.iter().any(|point| point.x.saturating_abs().max(point.y.saturating_abs()) > MAX_COORDINATE) {
            self.is_out_of_range = true;
            return;
        }

        let base = self.edges.0.len() as Id;
        let last = count as Id - 1;

        for (index, &point) in (0..).zip(path) {
            let mark = mark(index as usize);
            let next = if index == last { 0 } else { index + 1 };
            let prev = if index == 0 { last } else { index - 1 };
            let point = Spot { x: point.x, y: point.y, mark };
            self.edges.push(Edge::new(point, role, base + next, base + prev));
        }

        if !self.add_bounds(base, is_closed) {
            self.edges.0.truncate(base as usize);
        }
    }

    fn remove_edge(&mut self, edge: Id) -> Id {
        let Edge { next, prev, .. } = self.edges[edge];
        self.edges[prev].next = next;
        self.edges[next].prev = prev;

        next
    }

    fn add_bounds(&mut self, base: Id, is_closed: bool) -> bool {
        let mut start = base;
        let mut edge = base;
        let mut stop = base;

        // Remove repeated points and, in a closed path, those between two others in line.
        loop {
            let Edge { next, prev, current, .. } = self.edges[edge];

            if current.is_at(self.edges[next].current) && (is_closed || next != start) {
                if edge == next {
                    break;
                }

                if edge == start {
                    start = next;
                }

                edge = self.remove_edge(edge);
                stop = edge;
                continue;
            }

            if prev == next {
                break;
            }

            if is_closed && are_collinear(self.edges[prev].current, current, self.edges[next].current) {
                if edge == start {
                    start = next;
                }

                edge = self.remove_edge(edge);
                edge = self.edges[edge].prev;
                stop = edge;
                continue;
            }

            edge = next;

            if edge == stop || (!is_closed && self.edges[edge].next == start) {
                break;
            }
        }

        let Edge { next, prev, .. } = self.edges[edge];

        if if is_closed { prev == next } else { edge == next } {
            return false;
        }

        if !is_closed {
            let closing = self.edges[start].prev;
            self.edges[closing].out = SKIP;
        }

        let mut is_flat = true;
        edge = start;

        loop {
            let next = self.edges[edge].next;
            let (from, to) = (self.edges[edge].current, self.edges[next].current);
            let (bottom, top) = if from.y >= to.y { (from, to) } else { (to, from) };

            self.edges[edge].bottom = bottom;
            self.edges[edge].top = top;
            self.edges[edge].slope = slope_between(bottom, top);
            edge = next;

            if self.edges[edge].current.y != self.edges[start].current.y {
                is_flat = false;
            }

            if edge == start {
                break;
            }
        }

        if is_flat {
            if is_closed {
                return false;
            }

            self.add_flat_path(edge);
            return true;
        }

        // An open path may end where it starts.
        let prev = self.edges[edge].prev;

        if self.edges[prev].bottom.is_at(self.edges[prev].top) {
            edge = self.edges[edge].next;
        }

        let mut first_minimum = NONE;

        loop {
            edge = self.next_local_minimum(edge);

            if edge == first_minimum {
                break;
            }

            if first_minimum == NONE {
                first_minimum = edge;
            }

            // This edge and the one before meet in a valley. Their slopes say which is on the left.
            let prev = self.edges[edge].prev;
            let left_is_forward = self.edges[edge].slope >= self.edges[prev].slope;
            let (left, right) = if left_is_forward { (edge, prev) } else { (prev, edge) };
            let mut minimum = LocalMinimum { y: self.edges[edge].bottom.y, left, right };

            self.edges[left].wind_delta = match () {
                _ if !is_closed => 0,
                _ if self.edges[left].next == right => -1,
                _ => 1,
            };
            self.edges[right].wind_delta = -self.edges[left].wind_delta;

            let after_left = self.process_whole_bound(left, left_is_forward);
            let after_right = self.process_whole_bound(right, !left_is_forward);

            if self.edges[left].out == SKIP {
                minimum.left = NONE;
            } else if self.edges[right].out == SKIP {
                minimum.right = NONE;
            }

            self.minima.push(minimum);
            edge = if left_is_forward { after_left } else { after_right };
        }

        true
    }

    fn add_flat_path(&mut self, start: Id) {
        let mut edge = start;
        let prev = self.edges[edge].prev;
        self.edges[prev].out = SKIP;
        self.edges[edge].side = Side::Right;
        self.edges[edge].wind_delta = 0;

        loop {
            let Edge { next, prev, bottom, .. } = self.edges[edge];

            if bottom.x != self.edges[prev].top.x {
                self.edges[edge].reverse_horizontal();
            }

            if self.edges[next].out == SKIP {
                break;
            }

            self.edges[edge].next_in_bound = next;
            edge = next;
        }

        self.minima.push(LocalMinimum { y: self.edges[start].bottom.y, left: NONE, right: start });
    }

    fn next_local_minimum(&self, mut edge: Id) -> Id {
        let edges = &self.edges;
        let is_horizontal = |edge: Id| edges[edge].is_horizontal();

        loop {
            while !edges[edge].bottom.is_at(edges[edges[edge].prev].bottom)
                || edges[edge].current.is_at(edges[edge].top)
            {
                edge = edges[edge].next;
            }

            if !is_horizontal(edge) && !is_horizontal(edges[edge].prev) {
                return edge;
            }

            while is_horizontal(edges[edge].prev) {
                edge = edges[edge].prev;
            }

            let first = edge;

            while is_horizontal(edge) {
                edge = edges[edge].next;
            }

            // A step on the way up, not a valley.
            if edges[edge].top.y == edges[edges[edge].prev].bottom.y {
                continue;
            }

            return if edges[edges[first].prev].bottom.x < edges[edge].bottom.x { first } else { edge };
        }
    }

    fn step(&self, edge: Id, forward: bool) -> Id {
        if forward { self.edges[edge].next } else { self.edges[edge].prev }
    }

    fn process_whole_bound(&mut self, edge: Id, forward: bool) -> Id {
        let after = self.process_bound(edge, forward);

        if self.edges[after].out == SKIP { self.process_bound(after, forward) } else { after }
    }

    /// Links the edges upwards from a valley. Gives the first edge that is no longer on the way up.
    fn process_bound(&mut self, start: Id, forward: bool) -> Id {
        let mut edge = start;
        let mut result = start;

        if self.edges[edge].out == SKIP {
            // There may be more edges beyond the one that is skipped, which then need a minimum of their own.
            while self.edges[edge].top.y == self.edges[self.step(edge, forward)].bottom.y {
                edge = self.step(edge, forward);
            }

            while edge != result && self.edges[edge].is_horizontal() {
                edge = self.step(edge, !forward);
            }

            if edge == result {
                return self.step(edge, forward);
            }

            edge = self.step(result, forward);
            self.edges[edge].wind_delta = 0;

            let minimum = LocalMinimum { y: self.edges[edge].bottom.y, left: NONE, right: edge };
            result = self.process_bound(edge, forward);
            self.minima.push(minimum);

            return result;
        }

        if self.edges[edge].is_horizontal() {
            // In an open path this may follow a skipped edge. Horizontal edges may also go left before going right.
            let before = self.edges[self.step(edge, !forward)];
            let x = self.edges[edge].bottom.x;

            if before.bottom.x != x && !(before.is_horizontal() && before.top.x == x) {
                self.edges[edge].reverse_horizontal();
            }
        }

        while {
            let ahead = &self.edges[self.step(result, forward)];
            self.edges[result].top.y == ahead.bottom.y && ahead.out != SKIP
        } {
            result = self.step(result, forward);
        }

        let ahead = self.edges[self.step(result, forward)];

        if self.edges[result].is_horizontal() && ahead.out != SKIP {
            // A horizontal edge at the top belongs to the bound that reaches its left end.
            let mut horizontal = result;

            while self.edges[self.step(horizontal, !forward)].is_horizontal() {
                horizontal = self.step(horizontal, !forward);
            }

            let before = self.step(horizontal, !forward);
            let before_x = self.edges[before].top.x;

            if before_x > ahead.top.x || (!forward && before_x == ahead.top.x) {
                result = before;
            }
        }

        loop {
            if edge != result {
                self.edges[edge].next_in_bound = self.step(edge, forward);
            }

            if edge != start && self.edges[edge].is_horizontal() {
                let below = self.step(edge, !forward);

                if self.edges[edge].bottom.x != self.edges[below].top.x {
                    self.edges[edge].reverse_horizontal();
                }
            }

            if edge == result {
                return self.step(result, forward);
            }

            edge = self.step(edge, forward);
        }
    }

    /// What the closed polygons added so far cover, or a single point at the origin when there are none.
    pub(crate) fn bounds(&self) -> Bounds {
        let mut bounds: Option<Bounds> = None;

        for minimum in &self.minima {
            for mut edge in [minimum.left, minimum.right] {
                while edge != NONE {
                    let Edge { bottom, top, next_in_bound, .. } = self.edges[edge];
                    let bounds = bounds.get_or_insert(Bounds { min: bottom.into(), max: bottom.into() });

                    for point in [bottom, top] {
                        bounds.min = Point::new(bounds.min.x.min(point.x), bounds.min.y.min(point.y));
                        bounds.max = Point::new(bounds.max.x.max(point.x), bounds.max.y.max(point.y));
                    }

                    edge = next_in_bound;
                }
            }
        }

        bounds.unwrap_or(Bounds { min: Point::default(), max: Point::default() })
    }

    // ---- The sweep ----

    fn sweep(&mut self, operation: Operation, rule: FillRule, wants_tree: bool) -> Result<(), ClipError> {
        if self.is_out_of_range {
            return Err(ClipError::OutOfRange);
        }

        self.operation = operation;
        self.subject_rule = rule;
        self.clip_rule = rule;
        self.wants_tree = wants_tree;

        // Where minima are equally high, the first added is taken last.
        self.minima.sort_by_key(|minimum| minimum.y);

        for index in 0..self.minima.len() {
            let LocalMinimum { y, left, right } = self.minima[index];
            self.scanlines.push(y);

            for (edge, side) in [(left, Side::Left), (right, Side::Right)] {
                if edge != NONE {
                    let edge = &mut self.edges[edge];
                    edge.current = edge.bottom;
                    edge.side = side;
                    edge.out = UNASSIGNED;
                }
            }
        }

        let Some(mut bottom) = self.pop_scanline() else {
            return Ok(());
        };

        loop {
            self.insert_minima(bottom);
            self.process_horizontals();
            self.ghost_joins.clear();

            let Some(top) = self.pop_scanline() else {
                break;
            };

            self.process_crossings(top)?;
            self.process_top(top)?;
            bottom = top;

            if self.scanlines.is_empty() && self.minima.is_empty() {
                break;
            }
        }

        for ring in self.rings.ids() {
            if self.rings[ring].points != NONE && !self.rings[ring].is_open {
                self.fix_direction(ring);
            }
        }

        self.join_common_edges();

        for ring in self.rings.ids() {
            if self.rings[ring].points != NONE {
                if self.rings[ring].is_open {
                    self.clean_open_ring(ring);
                } else {
                    self.clean_ring(ring);
                }
            }
        }

        if self.strictly_simple {
            self.split_touching_rings();
        }

        Ok(())
    }

    fn pop_scanline(&mut self) -> Option<i64> {
        let y = self.scanlines.pop()?;

        while self.scanlines.peek() == Some(&y) {
            self.scanlines.pop();
        }

        Some(y)
    }

    fn insert_minima(&mut self, bottom: i64) {
        while let Some(&LocalMinimum { y, left, right }) = self.minima.last() {
            if y != bottom {
                break;
            }

            self.minima.pop();
            let mut started = NONE;

            if left == NONE || right == NONE {
                let only = if left == NONE { right } else { left };
                self.insert_active(only, NONE);
                self.set_winding_count(only);

                if self.is_contributing(only) {
                    self.add_point(only, self.edges[only].bottom);
                }
            } else {
                self.insert_active(left, NONE);
                self.insert_active(right, left);
                self.set_winding_count(left);
                self.edges[right].wind_count = self.edges[left].wind_count;
                self.edges[right].wind_count2 = self.edges[left].wind_count2;

                if self.is_contributing(left) {
                    started = self.start_ring(left, right, self.edges[left].bottom);
                }
            }

            if left != NONE {
                self.scanlines.push(self.edges[left].top.y);
            }

            if right != NONE {
                let Edge { top, next_in_bound, .. } = self.edges[right];

                if self.edges[right].is_horizontal() {
                    self.push_sorted(right);

                    if next_in_bound != NONE {
                        self.scanlines.push(self.edges[next_in_bound].top.y);
                    }
                } else {
                    self.scanlines.push(top.y);
                }
            }

            if left == NONE || right == NONE {
                continue;
            }

            self.join_at_minimum(left, right, started);
        }
    }

    /// Notes which edges the new ones run along, and crosses `right` with the edges between the two.
    fn join_at_minimum(&mut self, left: Id, right: Id, started: Id) {
        let r = self.edges[right];

        if started != NONE && r.is_horizontal() && r.wind_delta != 0 {
            for index in 0..self.ghost_joins.len() {
                let ghost = self.ghost_joins[index];

                if spans_overlap(self.points[ghost.first].point.x, ghost.offset.x, r.bottom.x, r.top.x) {
                    self.joins.push(Join { first: ghost.first, second: started, offset: ghost.offset });
                }
            }
        }

        let l = self.edges[left];

        if l.out >= 0 && l.prev_active != NONE {
            let before = self.edges[l.prev_active];

            if before.current.x == l.bottom.x
                && before.out >= 0
                && are_parallel(before.bottom, before.top, l.current, l.top)
                && l.wind_delta != 0
                && before.wind_delta != 0
            {
                let second = self.add_point(l.prev_active, l.bottom);
                self.joins.push(Join { first: started, second, offset: l.top });
            }
        }

        if self.edges[left].next_active == right {
            return;
        }

        let r = self.edges[right];
        let before = self.edges[r.prev_active];

        if r.out >= 0
            && before.out >= 0
            && are_parallel(before.current, before.top, r.current, r.top)
            && r.wind_delta != 0
            && before.wind_delta != 0
        {
            let second = self.add_point(r.prev_active, r.bottom);
            self.joins.push(Join { first: started, second, offset: r.top });
        }

        let mut edge = self.edges[left].next_active;

        while edge != NONE && edge != right {
            // The first is taken to be on the right above the crossing.
            let point = self.cross(right, edge, self.edges[left].current);
            self.edges[left].current = point;
            edge = self.edges[edge].next_active;
        }
    }

    fn rules(&self, role: Role) -> (FillRule, FillRule) {
        match role {
            Role::Subject => (self.subject_rule, self.clip_rule),
            Role::Clip => (self.clip_rule, self.subject_rule),
        }
    }

    fn set_winding_count(&mut self, id: Id) {
        let mut edge = self.edges[id];
        let (rule, other_rule) = self.rules(edge.role);
        let mut other = edge.prev_active;

        while other != NONE && (self.edges[other].role != edge.role || self.edges[other].wind_delta == 0) {
            other = self.edges[other].prev_active;
        }

        if other == NONE {
            edge.wind_count = match (edge.wind_delta, rule) {
                (0, FillRule::Negative) => -1,
                (0, _) => 1,
                (delta, _) => delta,
            };
            edge.wind_count2 = 0;
            other = self.active;
        } else {
            let before = self.edges[other];

            edge.wind_count = if edge.wind_delta == 0 && self.operation != Operation::Union {
                1
            } else if rule == FillRule::EvenOdd {
                if edge.wind_delta == 0 {
                    let mut is_inside = true;
                    let mut e = before.prev_active;

                    while e != NONE {
                        if self.edges[e].role == before.role && self.edges[e].wind_delta != 0 {
                            is_inside = !is_inside;
                        }

                        e = self.edges[e].prev_active;
                    }

                    i32::from(!is_inside)
                } else {
                    edge.wind_delta
                }
            } else if before.wind_count * before.wind_delta < 0 {
                // The edge before leaves its polygon.
                if before.wind_count.abs() > 1 {
                    if before.wind_delta * edge.wind_delta < 0 {
                        before.wind_count
                    } else {
                        before.wind_count + edge.wind_delta
                    }
                } else if edge.wind_delta == 0 {
                    1
                } else {
                    edge.wind_delta
                }
            } else if edge.wind_delta == 0 {
                before.wind_count + if before.wind_count < 0 { -1 } else { 1 }
            } else if before.wind_delta * edge.wind_delta < 0 {
                before.wind_count
            } else {
                before.wind_count + edge.wind_delta
            };

            edge.wind_count2 = before.wind_count2;
            other = before.next_active;
        }

        while other != id {
            let passed = &self.edges[other];

            if other_rule != FillRule::EvenOdd {
                edge.wind_count2 += passed.wind_delta;
            } else if passed.wind_delta != 0 {
                edge.wind_count2 = i32::from(edge.wind_count2 == 0);
            }

            other = passed.next_active;
        }

        self.edges[id].wind_count = edge.wind_count;
        self.edges[id].wind_count2 = edge.wind_count2;
    }

    fn is_contributing(&self, id: Id) -> bool {
        let edge = &self.edges[id];
        let (rule, other_rule) = self.rules(edge.role);

        let is_boundary = match rule {
            FillRule::EvenOdd => edge.wind_delta != 0 || edge.wind_count == 1,
            FillRule::NonZero => edge.wind_count.abs() == 1,
            FillRule::Positive => edge.wind_count == 1,
            FillRule::Negative => edge.wind_count == -1,
        };

        if !is_boundary {
            return false;
        }

        let is_in_other = match other_rule {
            FillRule::EvenOdd | FillRule::NonZero => edge.wind_count2 != 0,
            FillRule::Positive => edge.wind_count2 > 0,
            FillRule::Negative => edge.wind_count2 < 0,
        };

        match self.operation {
            Operation::Intersection => is_in_other,
            Operation::Union => !is_in_other,
            Operation::Difference => is_in_other == (edge.role == Role::Clip),
            Operation::Xor => edge.wind_delta != 0 || !is_in_other,
        }
    }

    /// Whether `new` belongs to the left of `edge` where both start.
    fn is_left_of(&self, new: Id, edge: Id) -> bool {
        let (new, edge) = (&self.edges[new], &self.edges[edge]);

        if new.current.x != edge.current.x {
            new.current.x < edge.current.x
        } else if new.top.y > edge.top.y {
            new.top.x < edge.x_at(new.top.y)
        } else {
            edge.top.x > new.x_at(edge.top.y)
        }
    }

    fn insert_active(&mut self, edge: Id, after: Id) {
        if self.active == NONE || (after == NONE && self.is_left_of(edge, self.active)) {
            self.edges[edge].prev_active = NONE;
            self.edges[edge].next_active = self.active;

            if self.active != NONE {
                self.edges[self.active].prev_active = edge;
            }

            self.active = edge;
            return;
        }

        let mut place = if after == NONE { self.active } else { after };

        loop {
            let next = self.edges[place].next_active;

            if next == NONE || self.is_left_of(edge, next) {
                break;
            }

            place = next;
        }

        let next = self.edges[place].next_active;
        self.edges[edge].next_active = next;
        self.edges[edge].prev_active = place;
        self.edges[place].next_active = edge;

        if next != NONE {
            self.edges[next].prev_active = edge;
        }
    }

    fn remove_active(&mut self, edge: Id) {
        let Edge { prev_active: prev, next_active: next, .. } = self.edges[edge];

        if prev == NONE && next == NONE && edge != self.active {
            return;
        }

        if prev != NONE {
            self.edges[prev].next_active = next;
        } else {
            self.active = next;
        }

        if next != NONE {
            self.edges[next].prev_active = prev;
        }

        self.edges[edge].prev_active = NONE;
        self.edges[edge].next_active = NONE;
    }

    fn swap_active(&mut self, a: Id, b: Id) {
        let is_removed = |edge: &Edge<M>| edge.next_active == edge.prev_active;

        if is_removed(&self.edges[a]) || is_removed(&self.edges[b]) {
            return;
        }

        let (a, b) = if self.edges[b].next_active == a { (b, a) } else { (a, b) };
        let (ea, eb) = (self.edges[a], self.edges[b]);

        if ea.next_active == b {
            self.edges[b].prev_active = ea.prev_active;
            self.edges[b].next_active = a;
            self.edges[a].prev_active = b;
            self.edges[a].next_active = eb.next_active;
        } else {
            self.edges[a].prev_active = eb.prev_active;
            self.edges[a].next_active = eb.next_active;
            self.edges[b].prev_active = ea.prev_active;
            self.edges[b].next_active = ea.next_active;
        }

        for edge in [a, b] {
            let Edge { prev_active: prev, next_active: next, .. } = self.edges[edge];

            if prev != NONE {
                self.edges[prev].next_active = edge;
            } else {
                self.active = edge;
            }

            if next != NONE {
                self.edges[next].prev_active = edge;
            }
        }
    }

    fn swap_sorted(&mut self, a: Id, b: Id) {
        let is_removed = |edge: &Edge<M>| edge.next_sorted == NONE && edge.prev_sorted == NONE;

        if is_removed(&self.edges[a]) || is_removed(&self.edges[b]) {
            return;
        }

        let (a, b) = if self.edges[b].next_sorted == a { (b, a) } else { (a, b) };
        let (ea, eb) = (self.edges[a], self.edges[b]);

        if ea.next_sorted == b {
            self.edges[b].prev_sorted = ea.prev_sorted;
            self.edges[b].next_sorted = a;
            self.edges[a].prev_sorted = b;
            self.edges[a].next_sorted = eb.next_sorted;
        } else {
            self.edges[a].prev_sorted = eb.prev_sorted;
            self.edges[a].next_sorted = eb.next_sorted;
            self.edges[b].prev_sorted = ea.prev_sorted;
            self.edges[b].next_sorted = ea.next_sorted;
        }

        for edge in [a, b] {
            let Edge { prev_sorted: prev, next_sorted: next, .. } = self.edges[edge];

            if prev != NONE {
                self.edges[prev].next_sorted = edge;
            } else {
                self.sorted = edge;
            }

            if next != NONE {
                self.edges[next].prev_sorted = edge;
            }
        }
    }

    fn push_sorted(&mut self, edge: Id) {
        self.edges[edge].prev_sorted = NONE;
        self.edges[edge].next_sorted = self.sorted;

        if self.sorted != NONE {
            self.edges[self.sorted].prev_sorted = edge;
        }

        self.sorted = edge;
    }

    /// Replaces an edge that ends with the one above it.
    fn climb(&mut self, edge: Id) -> Id {
        let below = self.edges[edge];
        let id = below.next_in_bound;

        if below.prev_active != NONE {
            self.edges[below.prev_active].next_active = id;
        } else {
            self.active = id;
        }

        if below.next_active != NONE {
            self.edges[below.next_active].prev_active = id;
        }

        let above = &mut self.edges[id];
        above.out = below.out;
        above.side = below.side;
        above.wind_delta = below.wind_delta;
        above.wind_count = below.wind_count;
        above.wind_count2 = below.wind_count2;
        above.current = above.bottom;
        above.prev_active = below.prev_active;
        above.next_active = below.next_active;

        if !above.is_horizontal() {
            self.scanlines.push(above.top.y);
        }

        id
    }

    /// Marks a point on both edges, unless it is marked.
    fn marked(&mut self, mut point: Spot<M>, first: Id, second: Id) -> Spot<M> {
        if M::IS_USED && point.mark == M::default() {
            let (e1, e2) = (&self.edges[first], &self.edges[second]);
            let ends = [e1.bottom, e1.top, e2.bottom, e2.top];

            point.mark = match ends.iter().find(|end| end.is_at(point)) {
                Some(end) => end.mark,
                None => M::of_crossing(ends, point, &mut self.marked_crossings),
            };
        }

        point
    }

    /// Two edges cross, or touch, at `point`. Above it `first` is on the right. Gives the point with its mark.
    fn cross(&mut self, first: Id, second: Id, point: Spot<M>) -> Spot<M> {
        let point = self.marked(point, first, second);
        self.cross_at(first, second, point);

        point
    }

    fn cross_at(&mut self, first: Id, second: Id, point: Spot<M>) {
        let (e1, e2) = (self.edges[first], self.edges[second]);
        let (contributes1, contributes2) = (e1.out >= 0, e2.out >= 0);

        if e1.wind_delta == 0 || e2.wind_delta == 0 {
            self.cross_open(first, second, point);
            return;
        }

        let (rule1, other_rule1) = self.rules(e1.role);
        let (rule2, other_rule2) = self.rules(e2.role);

        let (mut count1, mut count2) = (e1.wind_count, e2.wind_count);
        let (mut other1, mut other2) = (e1.wind_count2, e2.wind_count2);

        if e1.role == e2.role {
            if rule1 == FillRule::EvenOdd {
                std::mem::swap(&mut count1, &mut count2);
            } else {
                count1 = if count1 + e2.wind_delta == 0 { -count1 } else { count1 + e2.wind_delta };
                count2 = if count2 - e1.wind_delta == 0 { -count2 } else { count2 - e1.wind_delta };
            }
        } else {
            other1 = if rule2 == FillRule::EvenOdd { i32::from(other1 == 0) } else { other1 + e2.wind_delta };
            other2 = if rule1 == FillRule::EvenOdd { i32::from(other2 == 0) } else { other2 - e1.wind_delta };
        }

        self.edges[first].wind_count = count1;
        self.edges[first].wind_count2 = other1;
        self.edges[second].wind_count = count2;
        self.edges[second].wind_count2 = other2;

        let by_rule = |rule: FillRule, count: i32| match rule {
            FillRule::Positive => count,
            FillRule::Negative => -count,
            FillRule::EvenOdd | FillRule::NonZero => count.abs(),
        };
        let (count1, count2) = (by_rule(rule1, count1), by_rule(rule2, count2));
        let is_edge = |count: i32| count == 0 || count == 1;

        if contributes1 && contributes2 {
            if !is_edge(count1) || !is_edge(count2) || (e1.role != e2.role && self.operation != Operation::Xor) {
                self.end_ring(first, second, point);
            } else {
                self.add_point(first, point);
                self.add_point(second, point);
                self.swap_rings(first, second);
            }
        } else if contributes1 {
            if is_edge(count2) {
                self.add_point(first, point);
                self.swap_rings(first, second);
            }
        } else if contributes2 {
            if is_edge(count1) {
                self.add_point(second, point);
                self.swap_rings(first, second);
            }
        } else if is_edge(count1) && is_edge(count2) {
            let (other1, other2) = (by_rule(other_rule1, other1), by_rule(other_rule2, other2));

            if e1.role != e2.role {
                self.start_ring(first, second, point);
            } else if count1 == 1 && count2 == 1 {
                let is_start = match self.operation {
                    Operation::Intersection => other1 > 0 && other2 > 0,
                    Operation::Union => other1 <= 0 && other2 <= 0,
                    Operation::Difference if e1.role == Role::Clip => other1 > 0 && other2 > 0,
                    Operation::Difference => other1 <= 0 && other2 <= 0,
                    Operation::Xor => true,
                };

                if is_start {
                    self.start_ring(first, second, point);
                }
            } else {
                self.edges[first].side = e2.side;
                self.edges[second].side = e1.side;
            }
        }
    }

    fn swap_rings(&mut self, first: Id, second: Id) {
        let (e1, e2) = (self.edges[first], self.edges[second]);
        (self.edges[first].side, self.edges[first].out) = (e2.side, e2.out);
        (self.edges[second].side, self.edges[second].out) = (e1.side, e1.out);
    }

    fn cross_open(&mut self, first: Id, second: Id, point: Spot<M>) {
        let (e1, e2) = (self.edges[first], self.edges[second]);

        if e1.wind_delta == 0 && e2.wind_delta == 0 {
            return;
        }

        let is_union = self.operation == Operation::Union;
        let (open, line, closed) = if e1.wind_delta == 0 { (first, e1, e2) } else { (second, e2, e1) };

        let toggles = if e1.role == e2.role {
            is_union && closed.out >= 0
        } else {
            closed.wind_count.abs() == 1 && (!is_union || closed.wind_count2 == 0)
        };

        if toggles {
            self.add_point(open, point);

            if line.out >= 0 {
                self.edges[open].out = UNASSIGNED;
            }
        }
    }

    // ---- Horizontal edges ----

    fn process_horizontals(&mut self) {
        while self.sorted != NONE {
            let edge = self.sorted;
            self.sorted = self.edges[edge].next_sorted;

            if self.sorted != NONE {
                self.edges[self.sorted].prev_sorted = NONE;
            }

            self.edges[edge].next_sorted = NONE;
            self.edges[edge].prev_sorted = NONE;
            self.process_horizontal(edge);
        }
    }

    fn maximum_pair(&self, edge: Id) -> Id {
        let Edge { next, prev, top, .. } = self.edges[edge];
        let is_pair = |other: Id| self.edges[other].top.is_at(top) && self.edges[other].next_in_bound == NONE;

        [next, prev].into_iter().find(|&other| is_pair(other)).unwrap_or(NONE)
    }

    /// As `maximum_pair`, but only one that is active or horizontal.
    fn active_maximum_pair(&self, edge: Id) -> Id {
        let pair = self.maximum_pair(edge);

        if pair == NONE {
            return NONE;
        }

        let found = &self.edges[pair];

        if found.out == SKIP || (found.next_active == found.prev_active && !found.is_horizontal()) {
            NONE
        } else {
            pair
        }
    }

    fn join_with_waiting_horizontals(&mut self, edge: Id, point: Id) {
        let Edge { bottom, top, .. } = self.edges[edge];
        let mut other = self.sorted;

        while other != NONE {
            let waiting = self.edges[other];

            if waiting.out >= 0 && spans_overlap(bottom.x, top.x, waiting.bottom.x, waiting.top.x) {
                self.joins.push(Join { first: self.last_point(other), second: point, offset: waiting.top });
            }

            other = waiting.next_sorted;
        }
    }

    fn process_horizontal(&mut self, mut edge: Id) {
        let is_open = self.edges[edge].wind_delta == 0;
        let direction = |edge: &Edge<M>| {
            let (from, to) = (edge.bottom.x, edge.top.x);
            (from < to, from.min(to), from.max(to))
        };
        let (mut to_right, mut left, mut right) = direction(&self.edges[edge]);

        let mut last = edge;

        while self.edges[last].next_in_bound != NONE && self.edges[self.edges[last].next_in_bound].is_horizontal() {
            last = self.edges[last].next_in_bound;
        }

        let pair = if self.edges[last].next_in_bound == NONE { self.maximum_pair(last) } else { NONE };

        // The peaks this edge passes, in the order it does.
        let (start_x, end_x) = (self.edges[edge].bottom.x, self.edges[last].top.x);
        let mut passed: Vec<i64> = if to_right {
            self.maxima.iter().rev().copied().filter(|&x| x > start_x).collect()
        } else {
            self.maxima.iter().copied().filter(|&x| x <= start_x).collect()
        };

        if passed.last().is_some_and(|&x| if to_right { x >= end_x } else { x <= end_x }) {
            passed.clear();
        }

        let mut added = NONE;

        loop {
            let is_last = edge == last;
            let next_of = |edge: &Edge<M>, to_right: bool| if to_right { edge.next_active } else { edge.prev_active };
            let mut other = next_of(&self.edges[edge], to_right);

            while other != NONE {
                let x = self.edges[other].current.x;

                // A point where a peak touches this edge lets the ring be split there later.
                while let Some(&peak) = passed.last() {
                    if if to_right { peak >= x } else { peak <= x } {
                        break;
                    }

                    if self.edges[edge].out >= 0 && !is_open {
                        self.add_point(edge, Spot::new(peak, self.edges[edge].bottom.y));
                    }

                    passed.pop();
                }

                if if to_right { x > right } else { x < left } {
                    break;
                }

                let horizontal = self.edges[edge];

                // The end of a horizontal edge that goes on upwards. Smaller slopes are to the right of larger ones.
                if x == horizontal.top.x
                    && horizontal.next_in_bound != NONE
                    && self.edges[other].slope < self.edges[horizontal.next_in_bound].slope
                {
                    break;
                }

                if horizontal.out >= 0 && !is_open {
                    let (left, right) = if to_right { (edge, other) } else { (other, edge) };
                    self.edges[other].current = self.marked(self.edges[other].current, left, right);
                    added = self.add_point(edge, self.edges[other].current);
                    self.join_with_waiting_horizontals(edge, added);
                    self.ghost_joins.push(Join { first: added, second: NONE, offset: horizontal.bottom });
                }

                if other == pair && is_last {
                    if self.edges[edge].out >= 0 {
                        self.end_ring(edge, pair, horizontal.top);
                    }

                    self.remove_active(edge);
                    self.remove_active(pair);
                    return;
                }

                let point = Spot::new(x, horizontal.current.y);

                if to_right {
                    self.cross(edge, other, point);
                } else {
                    self.cross(other, edge, point);
                }

                let next = next_of(&self.edges[other], to_right);
                self.swap_active(edge, other);
                other = next;
            }

            let above = self.edges[edge].next_in_bound;

            if above == NONE || !self.edges[above].is_horizontal() {
                break;
            }

            edge = self.climb(edge);

            if self.edges[edge].out >= 0 {
                self.add_point(edge, self.edges[edge].bottom);
            }

            let was_to_right = to_right;
            (to_right, left, right) = direction(&self.edges[edge]);

            if was_to_right != to_right {
                passed.clear();
            }
        }

        if self.edges[edge].out >= 0 && added == NONE {
            added = self.last_point(edge);
            self.join_with_waiting_horizontals(edge, added);
            self.ghost_joins.push(Join { first: added, second: NONE, offset: self.edges[edge].top });
        }

        let Edge { out, top, next_in_bound, .. } = self.edges[edge];

        if next_in_bound == NONE {
            if out >= 0 {
                self.add_point(edge, top);
            }

            self.remove_active(edge);
        } else if out >= 0 {
            let first = self.add_point(edge, top);
            let edge = self.climb(edge);

            if self.edges[edge].wind_delta != 0 {
                self.join_with_neighbour(edge, first, |neighbour| neighbour.bottom);
            }
        } else {
            self.climb(edge);
        }
    }

    /// Notes a join when the edge to the left or right starts in the same point and runs the same way. Whether that is
    /// judged from its bottom or from where it is now is up to the caller, as the two can differ by rounding.
    fn join_with_neighbour(&mut self, edge: Id, first: Id, from: fn(&Edge<M>) -> Spot<M>) {
        let e = self.edges[edge];

        for neighbour in [e.prev_active, e.next_active] {
            if neighbour == NONE {
                continue;
            }

            let n = self.edges[neighbour];

            if n.current.is_at(e.bottom)
                && n.wind_delta != 0
                && n.out >= 0
                && n.current.y > n.top.y
                && are_parallel(e.top, e.bottom, n.top, from(&n))
            {
                let second = self.add_point(neighbour, e.bottom);
                self.joins.push(Join { first, second, offset: e.top });
                return;
            }
        }
    }

    // ---- Crossings between two scanlines ----

    fn process_crossings(&mut self, top: i64) -> Result<(), ClipError> {
        if self.active == NONE {
            return Ok(());
        }

        self.find_crossings(top);

        if self.crossings.len() > 1 && !self.order_crossings() {
            return Err(ClipError::Failed);
        }

        for index in 0..self.crossings.len() {
            let Crossing { first, second, point } = self.crossings[index];
            self.cross(first, second, point);
            self.swap_active(first, second);
        }

        self.crossings.clear();
        self.sorted = NONE;

        Ok(())
    }

    fn copy_active_to_sorted(&mut self) {
        self.sorted = self.active;
        let mut edge = self.active;

        while edge != NONE {
            let e = &mut self.edges[edge];
            e.prev_sorted = e.prev_active;
            e.next_sorted = e.next_active;
            edge = e.next_active;
        }
    }

    /// Bubble-sorts the active edges by where they are at `top`. Each swap is a crossing.
    fn find_crossings(&mut self, top: i64) {
        self.copy_active_to_sorted();
        let mut edge = self.active;

        while edge != NONE {
            let e = &mut self.edges[edge];
            e.current.x = e.x_at(top);
            edge = e.next_active;
        }

        loop {
            let mut is_modified = false;
            let mut edge = self.sorted;

            while self.edges[edge].next_sorted != NONE {
                let next = self.edges[edge].next_sorted;

                if self.edges[edge].current.x > self.edges[next].current.x {
                    let mut point = crossing_point(&self.edges[edge], &self.edges[next]);

                    if point.y < top {
                        point = Spot::new(self.edges[edge].x_at(top), top);
                    }

                    self.crossings.push(Crossing { first: edge, second: next, point });
                    self.swap_sorted(edge, next);
                    is_modified = true;
                } else {
                    edge = next;
                }
            }

            let prev = self.edges[edge].prev_sorted;

            if prev == NONE {
                break;
            }

            self.edges[prev].next_sorted = NONE;

            if !is_modified {
                break;
            }
        }

        self.sorted = NONE;
    }

    /// Puts the lowest crossings first, but so that every one is between neighbours.
    fn order_crossings(&mut self) -> bool {
        self.copy_active_to_sorted();
        self.crossings.sort_by_key(|crossing| std::cmp::Reverse(crossing.point.y));

        for index in 0..self.crossings.len() {
            let are_neighbours = |crossing: &Crossing<M>| {
                let first = &self.edges[crossing.first];
                first.next_sorted == crossing.second || first.prev_sorted == crossing.second
            };

            let Some(offset) = self.crossings[index..].iter().position(are_neighbours) else {
                return false;
            };

            self.crossings.swap(index, index + offset);

            let Crossing { first, second, .. } = self.crossings[index];
            self.swap_sorted(first, second);
        }

        true
    }

    // ---- The top of a scanbeam ----

    fn process_top(&mut self, top: i64) -> Result<(), ClipError> {
        let mut edge = self.active;

        while edge != NONE {
            let pair_is_horizontal = || {
                let pair = self.active_maximum_pair(edge);
                pair != NONE && self.edges[pair].is_horizontal()
            };

            if self.edges[edge].is_maximum(top) && !pair_is_horizontal() {
                if self.strictly_simple {
                    self.maxima.push(self.edges[edge].top.x);
                }

                let prev = self.edges[edge].prev_active;
                self.process_maximum(edge)?;
                edge = if prev == NONE { self.active } else { self.edges[prev].next_active };
                continue;
            }

            let e = self.edges[edge];

            if e.is_intermediate(top) && self.edges[e.next_in_bound].is_horizontal() {
                edge = self.climb(edge);

                if self.edges[edge].out >= 0 {
                    self.add_point(edge, self.edges[edge].bottom);
                }

                self.push_sorted(edge);
            } else {
                let mark = match top {
                    y if y == e.top.y => e.top.mark,
                    y if y == e.bottom.y => e.bottom.mark,
                    _ => M::default(),
                };
                self.edges[edge].current = Spot { x: e.x_at(top), y: top, mark };
            }

            if self.strictly_simple {
                self.join_touching(edge);
            }

            edge = self.edges[edge].next_active;
        }

        self.maxima.sort_unstable();
        self.process_horizontals();
        self.maxima.clear();

        edge = self.active;

        while edge != NONE {
            if self.edges[edge].is_intermediate(top) {
                let point = if self.edges[edge].out >= 0 { self.add_point(edge, self.edges[edge].top) } else { NONE };
                edge = self.climb(edge);

                if point != NONE && self.edges[edge].wind_delta != 0 {
                    self.join_with_neighbour(edge, point, |neighbour| neighbour.current);
                }
            }

            edge = self.edges[edge].next_active;
        }

        Ok(())
    }

    /// Where the edge to the left touches this one, both rings get a point.
    fn join_touching(&mut self, edge: Id) {
        let e = self.edges[edge];

        if e.prev_active == NONE || e.out < 0 || e.wind_delta == 0 {
            return;
        }

        let before = self.edges[e.prev_active];

        if before.out >= 0 && before.wind_delta != 0 && before.current.x == e.current.x {
            let point = self.marked(e.current, e.prev_active, edge);
            let first = self.add_point(e.prev_active, point);
            let second = self.add_point(edge, point);
            self.joins.push(Join { first, second, offset: point });
        }
    }

    fn process_maximum(&mut self, edge: Id) -> Result<(), ClipError> {
        let pair = self.active_maximum_pair(edge);
        let top = self.edges[edge].top;

        if pair == NONE {
            if self.edges[edge].out >= 0 {
                self.add_point(edge, top);
            }

            self.remove_active(edge);
            return Ok(());
        }

        loop {
            let next = self.edges[edge].next_active;

            if next == NONE || next == pair {
                break;
            }

            let top = self.cross(edge, next, self.edges[edge].top);
            self.edges[edge].top = top;
            self.swap_active(edge, next);
        }

        let top = self.edges[edge].top;
        let (out, pair_out) = (self.edges[edge].out, self.edges[pair].out);

        if out >= 0 && pair_out >= 0 {
            self.end_ring(edge, pair, top);
        } else if self.edges[edge].wind_delta == 0 {
            for id in [edge, pair] {
                if self.edges[id].out >= 0 {
                    self.add_point(id, top);
                    self.edges[id].out = UNASSIGNED;
                }
            }
        } else if out != UNASSIGNED || pair_out != UNASSIGNED {
            return Err(ClipError::Failed);
        }

        self.remove_active(edge);
        self.remove_active(pair);

        Ok(())
    }

    // ---- Output rings ----

    fn new_ring(&mut self) -> Id {
        let id = self.rings.0.len() as Id;

        self.rings.push(Ring { id, is_hole: false, is_open: false, first_left: NONE, points: NONE, bottom: NONE })
    }

    fn add_point(&mut self, edge: Id, point: Spot<M>) -> Id {
        let e = self.edges[edge];

        if e.out < 0 {
            let ring = self.new_ring();
            let id = self.points.0.len() as Id;
            self.points.push(OutPoint { ring, point, next: id, prev: id });
            self.rings[ring].points = id;
            self.rings[ring].is_open = e.wind_delta == 0;

            if e.wind_delta != 0 {
                self.set_hole_state(edge, ring);
            }

            self.edges[edge].out = ring as i32;
            return id;
        }

        // The ring's first point is its left end, and the one before that its right end.
        let ring = e.out as Id;
        let first = self.rings[ring].points;
        let last = self.points[first].prev;
        let end = if e.side == Side::Left { first } else { last };

        if self.points[end].point.is_at(point) {
            return end;
        }

        let id = self.points.push(OutPoint { ring, point, next: first, prev: last });
        self.points[last].next = id;
        self.points[first].prev = id;

        if e.side == Side::Left {
            self.rings[ring].points = id;
        }

        id
    }

    fn last_point(&self, edge: Id) -> Id {
        let first = self.rings[self.edges[edge].out as Id].points;

        if self.edges[edge].side == Side::Left { first } else { self.points[first].prev }
    }

    fn set_hole_state(&mut self, edge: Id, ring: Id) {
        let mut other = self.edges[edge].prev_active;
        let mut container = UNASSIGNED;

        while other != NONE {
            let Edge { out, wind_delta, prev_active, .. } = self.edges[other];

            if out >= 0 && wind_delta != 0 {
                if container == UNASSIGNED {
                    container = out;
                } else if container == out {
                    container = UNASSIGNED;
                }
            }

            other = prev_active;
        }

        if container != UNASSIGNED {
            self.rings[ring].first_left = container as Id;
            self.rings[ring].is_hole = !self.rings[container as Id].is_hole;
        }
    }

    /// Starts a ring where two edges part.
    fn start_ring(&mut self, first: Id, second: Id, point: Spot<M>) -> Id {
        let (e1, e2) = (self.edges[first], self.edges[second]);
        let (left, right) = if e2.is_horizontal() || e1.slope > e2.slope { (first, second) } else { (second, first) };

        let added = self.add_point(left, point);
        self.edges[right].out = self.edges[left].out;
        self.edges[left].side = Side::Left;
        self.edges[right].side = Side::Right;

        let e = self.edges[left];
        let prev = if e.prev_active == right { self.edges[right].prev_active } else { e.prev_active };

        if prev == NONE {
            return added;
        }

        let before = self.edges[prev];

        if before.out >= 0 && before.top.y < point.y && e.top.y < point.y {
            let (before_x, x) = (before.x_at(point.y), e.x_at(point.y));

            if before_x == x
                && e.wind_delta != 0
                && before.wind_delta != 0
                && are_parallel(Spot::new(before_x, point.y), before.top, Spot::new(x, point.y), e.top)
            {
                let second = self.add_point(prev, point);
                self.joins.push(Join { first: added, second, offset: e.top });
            }
        }

        added
    }

    /// Two edges meet and end: this closes a ring, or joins two.
    fn end_ring(&mut self, first: Id, second: Id, point: Spot<M>) {
        self.add_point(first, point);

        if self.edges[second].wind_delta == 0 {
            self.add_point(second, point);
        }

        let (out1, out2) = (self.edges[first].out, self.edges[second].out);

        if out1 == out2 {
            self.edges[first].out = UNASSIGNED;
            self.edges[second].out = UNASSIGNED;
        } else if out1 < out2 {
            self.append_ring(first, second);
        } else {
            self.append_ring(second, first);
        }
    }

    fn is_right_of(&self, ring: Id, other: Id) -> bool {
        let mut container = self.rings[ring].first_left;

        while container != NONE {
            if container == other {
                return true;
            }

            container = self.rings[container].first_left;
        }

        false
    }

    /// Which of two parts of a ring knows best whether it is a hole.
    fn hole_state_ring(&mut self, ring1: Id, ring2: Id) -> Id {
        if self.is_right_of(ring1, ring2) {
            return ring2;
        }

        if self.is_right_of(ring2, ring1) {
            return ring1;
        }

        for ring in [ring1, ring2] {
            if self.rings[ring].bottom == NONE {
                self.rings[ring].bottom = self.bottom_point(self.rings[ring].points);
            }
        }

        let (b1, b2) = (self.rings[ring1].bottom, self.rings[ring2].bottom);
        let (p1, p2) = (self.points[b1], self.points[b2]);

        let is_first = if p1.point.y != p2.point.y {
            p1.point.y > p2.point.y
        } else if p1.point.x != p2.point.x {
            p1.point.x < p2.point.x
        } else if p1.next == b1 {
            false
        } else {
            p2.next == b2 || self.first_is_bottom(b1, b2)
        };

        if is_first { ring1 } else { ring2 }
    }

    fn bottom_point(&self, start: Id) -> Id {
        let points = &self.points;
        let mut best = start;
        let mut same = NONE;
        let mut id = points[start].next;

        while id != best {
            let (p, b) = (points[id], points[best].point);

            if p.point.y > b.y || (p.point.y == b.y && p.point.x < b.x) {
                best = id;
                same = NONE;
            } else if p.point.is_at(b) && p.next != best && p.prev != best {
                same = id;
            }

            id = p.next;
        }

        if same != NONE {
            while same != id {
                if !self.first_is_bottom(id, same) {
                    best = same;
                }

                same = points[same].next;

                while !points[same].point.is_at(points[best].point) {
                    same = points[same].next;
                }
            }
        }

        best
    }

    /// Of two points in the same place, whether the first has the flatter edges.
    fn first_is_bottom(&self, first: Id, second: Id) -> bool {
        let slopes = |start: Id| {
            let from = self.points[start].point;
            let steepness = |step: fn(&OutPoint<M>) -> Id| {
                let mut id = step(&self.points[start]);

                while self.points[id].point.is_at(from) && id != start {
                    id = step(&self.points[id]);
                }

                slope_between(from, self.points[id].point).abs()
            };

            (steepness(|point| point.prev), steepness(|point| point.next))
        };

        let (prev1, next1) = slopes(first);
        let (prev2, next2) = slopes(second);

        if prev1.max(next1) == prev2.max(next2) && prev1.min(next1) == prev2.min(next2) {
            self.area(first) > 0.0
        } else {
            (prev1 >= prev2 && prev1 >= next2) || (next1 >= prev2 && next1 >= next2)
        }
    }

    fn area(&self, start: Id) -> f64 {
        let mut doubled = 0.0;
        let mut id = start;

        loop {
            let OutPoint { point, next, prev, .. } = self.points[id];
            let before = self.points[prev].point;
            doubled += (before.x + point.x) as f64 * (before.y - point.y) as f64;
            id = next;

            if id == start {
                return doubled * 0.5;
            }
        }
    }

    fn reverse_links(&mut self, start: Id) {
        let mut id = start;

        loop {
            let point = &mut self.points[id];
            std::mem::swap(&mut point.next, &mut point.prev);
            id = point.prev;

            if id == start {
                return;
            }
        }
    }

    fn fix_direction(&mut self, ring: Id) {
        let Ring { points, is_hole, .. } = self.rings[ring];

        if (is_hole ^ self.reverses) == (self.area(points) > 0.0) {
            self.reverse_links(points);
        }
    }

    fn link(&mut self, before: Id, after: Id) {
        self.points[before].next = after;
        self.points[after].prev = before;
    }

    fn append_ring(&mut self, first: Id, second: Id) {
        let (e1, e2) = (self.edges[first], self.edges[second]);
        let (ring1, ring2) = (e1.out as Id, e2.out as Id);
        let hole_state = self.hole_state_ring(ring1, ring2);

        let left1 = self.rings[ring1].points;
        let right1 = self.points[left1].prev;
        let left2 = self.rings[ring2].points;
        let right2 = self.points[left2].prev;

        if e1.side == e2.side {
            self.reverse_links(left2);
            self.link(left2, left1);
            self.link(right1, right2);
        } else {
            self.link(right2, left1);
            self.link(right1, left2);
        }

        if e1.side == Side::Left {
            self.rings[ring1].points = if e2.side == Side::Left { right2 } else { left2 };
        }

        self.rings[ring1].bottom = NONE;

        if hole_state == ring2 {
            if self.rings[ring2].first_left != ring1 {
                self.rings[ring1].first_left = self.rings[ring2].first_left;
            }

            self.rings[ring1].is_hole = self.rings[ring2].is_hole;
        }

        self.rings[ring2].points = NONE;
        self.rings[ring2].bottom = NONE;
        self.rings[ring2].first_left = ring1;

        self.edges[first].out = UNASSIGNED;
        self.edges[second].out = UNASSIGNED;

        let mut edge = self.active;

        while edge != NONE {
            if self.edges[edge].out == e2.out {
                self.edges[edge].out = e1.out;
                self.edges[edge].side = e1.side;
                break;
            }

            edge = self.edges[edge].next_active;
        }

        self.rings[ring2].id = self.rings[ring1].id;
    }

    // ---- After the sweep ----

    fn final_ring(&self, mut ring: Id) -> Id {
        while self.rings[ring].id != ring {
            ring = self.rings[ring].id;
        }

        ring
    }

    fn duplicate(&mut self, point: Id, after: bool) -> Id {
        let original = self.points[point];
        let (prev, next) = if after { (point, original.next) } else { (original.prev, point) };
        let id = self.points.push(OutPoint { prev, next, ..original });
        self.points[prev].next = id;
        self.points[next].prev = id;

        id
    }

    /// Joins two rings, or splits one, where they share an edge.
    fn join_points(&mut self, join: &mut Join<M>, is_same_ring: bool) -> bool {
        let (mut op1, mut op2) = (join.first, join.second);
        let at = |clipper: &Self, id: Id| clipper.points[id].point;
        let is_horizontal = at(self, op1).y == join.offset.y;

        if is_horizontal && at(self, op1).is_at(join.offset) && at(self, op2).is_at(join.offset) {
            // Edges that touch without running along each other.
            if !is_same_ring {
                return false;
            }

            let goes_down = |start: Id| {
                let mut id = self.points[start].next;

                while id != start && at(self, id).is_at(join.offset) {
                    id = self.points[id].next;
                }

                at(self, id).y > join.offset.y
            };

            let (down1, down2) = (goes_down(op1), goes_down(op2));

            if down1 == down2 {
                return false;
            }

            join.second = self.reconnect(op1, op2, down1);
            return true;
        }

        if is_horizontal {
            // The points may be anywhere on the horizontal edges, so find both ends of each.
            let y1 = at(self, op1).y;
            let mut end1 = op1;

            while at(self, self.points[op1].prev).y == y1
                && self.points[op1].prev != end1
                && self.points[op1].prev != op2
            {
                op1 = self.points[op1].prev;
            }

            while at(self, self.points[end1].next).y == y1
                && self.points[end1].next != op1
                && self.points[end1].next != op2
            {
                end1 = self.points[end1].next;
            }

            if self.points[end1].next == op1 || self.points[end1].next == op2 {
                return false;
            }

            let y2 = at(self, op2).y;
            let mut end2 = op2;

            while at(self, self.points[op2].prev).y == y2
                && self.points[op2].prev != end2
                && self.points[op2].prev != end1
            {
                op2 = self.points[op2].prev;
            }

            while at(self, self.points[end2].next).y == y2
                && self.points[end2].next != op2
                && self.points[end2].next != op1
            {
                end2 = self.points[end2].next;
            }

            if self.points[end2].next == op2 || self.points[end2].next == op1 {
                return false;
            }

            let (p1, q1, p2, q2) = (at(self, op1), at(self, end1), at(self, op2), at(self, end2));
            let left = p1.x.min(q1.x).max(p2.x.min(q2.x));
            let right = p1.x.max(q1.x).min(p2.x.max(q2.x));

            if left >= right {
                return false;
            }

            // Joining leaves a spike to clean up. The points this join keeps must not be on its side, as other joins
            // may need them.
            let overlap = left..=right;
            let (point, discards_left) = if overlap.contains(&p1.x) {
                (p1, p1.x > q1.x)
            } else if overlap.contains(&p2.x) {
                (p2, p2.x > q2.x)
            } else if overlap.contains(&q1.x) {
                (q1, q1.x > p1.x)
            } else {
                (q2, q2.x > p2.x)
            };

            (join.first, join.second) = (op1, op2);
            return self.join_horizontal((op1, p1.x <= q1.x), (op2, p2.x <= q2.x), point, discards_left);
        }

        let (Some((end1, reverse1)), Some((end2, reverse2))) =
            (self.shared_end(op1, join.offset), self.shared_end(op2, join.offset))
        else {
            return false;
        };

        if end1 == op1 || end2 == op2 || end1 == end2 || (is_same_ring && reverse1 == reverse2) {
            return false;
        }

        join.second = self.reconnect(op1, op2, reverse1);
        true
    }

    /// The other end of the edge from `start` towards `offset`, and whether it is behind.
    fn shared_end(&self, start: Id, offset: Spot<M>) -> Option<(Id, bool)> {
        let from = self.points[start].point;

        [false, true].into_iter().find_map(|backwards| {
            let step = |id: Id| if backwards { self.points[id].prev } else { self.points[id].next };
            let mut id = step(start);

            while self.points[id].point.is_at(from) && id != start {
                id = step(id);
            }

            let to = self.points[id].point;
            let is_shared = to.y <= from.y && are_collinear(from, to, offset);

            is_shared.then_some((id, backwards))
        })
    }

    /// Cuts both rings at the points and connects each with the other. Gives the start of the second result.
    fn reconnect(&mut self, op1: Id, op2: Id, reversed: bool) -> Id {
        let copy1 = self.duplicate(op1, !reversed);
        let copy2 = self.duplicate(op2, reversed);

        if reversed {
            self.link(op2, op1);
            self.link(copy1, copy2);
        } else {
            self.link(op1, op2);
            self.link(copy2, copy1);
        }

        copy1
    }

    fn join_horizontal(
        &mut self,
        (op1, to_right1): (Id, bool),
        (op2, to_right2): (Id, bool),
        point: Spot<M>,
        discards_left: bool,
    ) -> bool {
        if to_right1 == to_right2 {
            return false;
        }

        let (op1, copy1) = self.cut_horizontal(op1, to_right1, point, discards_left);
        let (op2, copy2) = self.cut_horizontal(op2, to_right2, point, discards_left);

        if to_right1 == discards_left {
            self.link(op2, op1);
            self.link(copy1, copy2);
        } else {
            self.link(op1, op2);
            self.link(copy2, copy1);
        }

        true
    }

    /// Finds or makes a point at `at` on a horizontal edge, and doubles it.
    fn cut_horizontal(&mut self, mut id: Id, to_right: bool, at: Spot<M>, discards_left: bool) -> (Id, Id) {
        loop {
            let OutPoint { point, next, .. } = self.points[id];
            let ahead = self.points[next].point;
            let is_before =
                if to_right { ahead.x <= at.x && ahead.x >= point.x } else { ahead.x >= at.x && ahead.x <= point.x };

            if !is_before || ahead.y != at.y {
                break;
            }

            id = next;
        }

        if discards_left == to_right && self.points[id].point.x != at.x {
            id = self.points[id].next;
        }

        let after = discards_left != to_right;
        let mut copy = self.duplicate(id, after);

        if !self.points[copy].point.is_at(at) {
            id = copy;
            self.points[id].point = at;
            copy = self.duplicate(id, after);
        }

        (id, copy)
    }

    fn join_common_edges(&mut self) {
        for mut join in std::mem::take(&mut self.joins) {
            let ring1 = self.final_ring(self.points[join.first].ring);
            let ring2 = self.final_ring(self.points[join.second].ring);
            let is_usable = |ring: &Ring| ring.points != NONE && !ring.is_open;

            if !is_usable(&self.rings[ring1]) || !is_usable(&self.rings[ring2]) {
                continue;
            }

            let hole_state = if ring1 == ring2 { ring1 } else { self.hole_state_ring(ring1, ring2) };

            if !self.join_points(&mut join, ring1 == ring2) {
                continue;
            }

            if ring1 == ring2 {
                self.rings[ring1].points = join.first;
                self.rings[ring1].bottom = NONE;
                self.adopt_split(ring1, join.second, true);
                continue;
            }

            self.rings[ring2].points = NONE;
            self.rings[ring2].bottom = NONE;
            self.rings[ring2].id = self.rings[ring1].id;
            self.rings[ring1].is_hole = self.rings[hole_state].is_hole;

            if hole_state == ring2 {
                self.rings[ring1].first_left = self.rings[ring2].first_left;
            }

            self.rings[ring2].first_left = ring1;

            if self.wants_tree {
                for ring in self.rings.ids() {
                    if self.rings[ring].points != NONE && self.container(ring) == ring2 {
                        self.rings[ring].first_left = ring1;
                    }
                }
            }
        }
    }

    /// A ring was split in two: works out whether one part is inside the other.
    fn adopt_split(&mut self, ring1: Id, second_points: Id, fixes_direction: bool) {
        let ring2 = self.new_ring();
        self.rings[ring2].points = second_points;

        let mut id = second_points;

        loop {
            self.points[id].ring = ring2;
            id = self.points[id].prev;

            if id == second_points {
                break;
            }
        }

        let first_points = self.rings[ring1].points;
        let Ring { is_hole, first_left, .. } = self.rings[ring1];

        let (inner, outer) = if self.contains(first_points, second_points) {
            self.rings[ring2].is_hole = !is_hole;
            self.rings[ring2].first_left = ring1;
            (ring2, ring1)
        } else if self.contains(second_points, first_points) {
            self.rings[ring2].is_hole = is_hole;
            self.rings[ring1].is_hole = !is_hole;
            self.rings[ring2].first_left = first_left;
            self.rings[ring1].first_left = ring2;
            (ring1, ring2)
        } else {
            self.rings[ring2].is_hole = is_hole;
            self.rings[ring2].first_left = first_left;

            if self.wants_tree {
                for ring in self.rings.ids() {
                    let points = self.rings[ring].points;

                    if points != NONE && self.container(ring) == ring1 && self.contains(second_points, points) {
                        self.rings[ring].first_left = ring2;
                    }
                }
            }

            return;
        };

        if self.wants_tree {
            self.reassign_contained(inner, outer);
        }

        if fixes_direction {
            self.fix_direction(inner);
        }
    }

    /// The nearest ring to the left that still has points.
    fn container(&self, ring: Id) -> Id {
        let mut container = self.rings[ring].first_left;

        while container != NONE && self.rings[container].points == NONE {
            container = self.rings[container].first_left;
        }

        container
    }

    fn reassign_contained(&mut self, inner: Id, outer: Id) {
        let beyond = self.rings[outer].first_left;
        let (inner_points, outer_points) = (self.rings[inner].points, self.rings[outer].points);

        for ring in self.rings.ids() {
            let points = self.rings[ring].points;

            if points == NONE || ring == outer || ring == inner {
                continue;
            }

            if ![beyond, inner, outer].contains(&self.container(ring)) {
                continue;
            }

            if self.contains(inner_points, points) {
                self.rings[ring].first_left = inner;
            } else if self.contains(outer_points, points) {
                self.rings[ring].first_left = outer;
            } else if [inner, outer].contains(&self.rings[ring].first_left) {
                self.rings[ring].first_left = beyond;
            }
        }
    }

    /// Whether one ring lies in another, given that they do not cross.
    fn contains(&self, outer: Id, inner: Id) -> bool {
        let mut id = inner;

        loop {
            if let Some(is_inside) = self.is_inside(self.points[id].point, outer) {
                return is_inside;
            }

            id = self.points[id].next;

            if id == inner {
                return true;
            }
        }
    }

    /// Nothing when the point is on the ring.
    fn is_inside(&self, point: Spot<M>, ring: Id) -> Option<bool> {
        let mut is_inside = false;
        let mut id = ring;

        loop {
            let next = self.points[id].next;
            let (a, b) = (self.points[id].point, self.points[next].point);

            if b.y == point.y && (b.x == point.x || (a.y == point.y && (b.x > point.x) == (a.x < point.x))) {
                return None;
            }

            if (a.y < point.y) != (b.y < point.y) {
                if a.x >= point.x && b.x > point.x {
                    is_inside = !is_inside;
                } else if a.x >= point.x || b.x > point.x {
                    let cross = (a.x - point.x) as f64 * (b.y - point.y) as f64
                        - (b.x - point.x) as f64 * (a.y - point.y) as f64;

                    if cross == 0.0 {
                        return None;
                    }

                    if (cross > 0.0) == (b.y > a.y) {
                        is_inside = !is_inside;
                    }
                }
            }

            id = next;

            if id == ring {
                return Some(is_inside);
            }
        }
    }

    fn unlink(&mut self, id: Id) -> Id {
        let OutPoint { prev, next, .. } = self.points[id];
        self.link(prev, next);

        prev
    }

    fn clean_open_ring(&mut self, ring: Id) {
        let mut id = self.rings[ring].points;
        let mut last = self.points[id].prev;

        while id != last {
            id = self.points[id].next;
            let prev = self.points[id].prev;

            if self.points[id].point.is_at(self.points[prev].point) {
                if id == last {
                    last = prev;
                }

                id = self.unlink(id);
            }
        }

        if id == self.points[id].prev {
            self.rings[ring].points = NONE;
        }
    }

    /// Removes repeated points and those between two others in line.
    fn clean_ring(&mut self, ring: Id) {
        self.rings[ring].bottom = NONE;
        let mut id = self.rings[ring].points;
        let mut last_kept = NONE;

        loop {
            let OutPoint { point, prev, next, .. } = self.points[id];

            if prev == id || prev == next {
                self.rings[ring].points = NONE;
                return;
            }

            let (before, after) = (self.points[prev].point, self.points[next].point);

            if point.is_at(after)
                || point.is_at(before)
                || (are_collinear(before, point, after) && (!self.strictly_simple || !is_between(before, point, after)))
            {
                last_kept = NONE;
                id = self.unlink(id);
            } else if id == last_kept {
                break;
            } else {
                if last_kept == NONE {
                    last_kept = id;
                }

                id = next;
            }
        }

        self.rings[ring].points = id;
    }

    /// Splits every ring that passes through the same point twice.
    fn split_touching_rings(&mut self) {
        let mut ring = 0;

        while ring < self.rings.0.len() as Id {
            let mut id = self.rings[ring].points;

            if id == NONE || self.rings[ring].is_open {
                ring += 1;
                continue;
            }

            loop {
                let mut other = self.points[id].next;

                while other != self.rings[ring].points {
                    let (a, b) = (self.points[id], self.points[other]);

                    if a.point.is_at(b.point) && b.next != id && b.prev != id {
                        self.link(b.prev, id);
                        self.link(a.prev, other);
                        self.rings[ring].points = id;
                        self.adopt_split(ring, other, false);
                        other = id;
                    }

                    other = self.points[other].next;
                }

                id = self.points[id].next;

                if id == self.rings[ring].points {
                    break;
                }
            }

            ring += 1;
        }
    }

    // ---- The result ----

    fn ring_points<P: From<Spot<M>>>(&self, ring: Id) -> Vec<P> {
        let first = self.rings[ring].points;
        let mut result = Vec::new();

        if first == NONE {
            return result;
        }

        let start = self.points[first].prev;
        let mut id = start;

        loop {
            result.push(self.points[id].point.into());
            id = self.points[id].prev;

            if id == start {
                return result;
            }
        }
    }

    fn build_tree<P: Default + From<Spot<M>>>(&mut self) -> Tree<P> {
        let mut tree = Tree { nodes: Vec::<Node<P>>::new(), roots: Vec::new() };
        let mut node_of = vec![None; self.rings.0.len()];

        for ring in self.rings.ids() {
            let points: Vec<P> = self.ring_points(ring);
            let Ring { is_hole, is_open, first_left, .. } = self.rings[ring];

            if points.len() < if is_open { 2 } else { 3 } {
                continue;
            }

            let mut container = first_left;

            while container != NONE
                && (self.rings[container].is_hole == is_hole || self.rings[container].points == NONE)
            {
                container = self.rings[container].first_left;
            }

            self.rings[ring].first_left = container;
            node_of[ring as usize] = Some(tree.nodes.len());
            tree.nodes.push(Node { points, children: Vec::new(), is_open });
        }

        for ring in self.rings.ids() {
            let Some(node) = node_of[ring as usize] else {
                continue;
            };

            let Ring { is_open, first_left, .. } = self.rings[ring];
            let parent = if is_open || first_left == NONE { None } else { node_of[first_left as usize] };

            match parent {
                Some(parent) => tree.nodes[parent].children.push(node),
                None => tree.roots.push(node),
            }
        }

        tree
    }
}
