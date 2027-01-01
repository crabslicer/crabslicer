// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Geometry/Voronoi.cpp and Geometry/VoronoiUtils.cpp.

//! The Voronoi diagram of outlines, checked and mended, and the part of each of its cells that lies inside them.

use std::f64::consts::PI;

use crabslicer_geometry::{Point, Polygon, math};
use crabslicer_voronoi::{Cell, Diagram, NONE, Source};

use super::plane::{
    closest_on_endless, distance, divided, dot, is_inside_corner, length, minus, normalized, plus, rotated, to_f64,
    turned_left,
};

/// The sides of outlines, in order: each from its point to the next.
pub struct Sides {
    points: Vec<Point>,
    next: Vec<usize>,
    previous: Vec<usize>,
}

impl Sides {
    pub fn new(outlines: &[Polygon]) -> Self {
        let mut sides = Self { points: Vec::new(), next: Vec::new(), previous: Vec::new() };

        for outline in outlines {
            let (first, count) = (sides.points.len(), outline.points.len());
            sides.points.extend(&outline.points);
            sides.next.extend((0..count).map(|index| first + (index + 1) % count));
            sides.previous.extend((0..count).map(|index| first + (index + count - 1) % count));
        }

        sides
    }

    pub fn side(&self, index: usize) -> (Point, Point) {
        (self.points[index], self.points[self.next[index]])
    }

    fn corner_of(&self, cell: &Cell) -> usize {
        if cell.source == Source::End { self.next[cell.segment] } else { cell.segment }
    }

    /// The point that a cell is around.
    pub fn point_of(&self, cell: &Cell) -> Point {
        self.points[self.corner_of(cell)]
    }

    fn all(&self) -> Vec<(Point, Point)> {
        (0..self.points.len()).map(|index| self.side(index)).collect()
    }
}

/// The edges of a cell that lie inside the outlines, and where those start and end.
pub struct Inside {
    pub start: Point,
    pub end: Point,
    pub first: usize,
    pub last: usize,
}

/// The diagram of `sides`. Where rounding has spoiled it, that of the same sides turned a little, and turned back.
pub fn diagram_of(sides: &Sides) -> Diagram {
    let straight = sides.all();
    let mut diagram = diagram(&straight);

    if is_sound(&diagram, &straight) {
        return diagram;
    }

    for angle in [PI / 6.0, PI / 5.0, PI / 7.0, PI / 11.0] {
        let is_mended;
        (diagram, is_mended) = turned_diagram(&straight, angle);

        if is_mended {
            break;
        }
    }

    diagram
}

fn spots(sides: &[(Point, Point)]) -> Vec<([i32; 2], [i32; 2])> {
    let spot = |point: Point| [point.x as i32, point.y as i32];
    sides.iter().map(|&(from, to)| (spot(from), spot(to))).collect()
}

fn diagram(sides: &[(Point, Point)]) -> Diagram {
    Diagram::new(spots(sides))
}

/// And whether nothing is wrong with it.
fn turned_diagram(sides: &[(Point, Point)], angle: f64) -> (Diagram, bool) {
    let (cosine, sine) = (math::cos(angle), math::sin(angle));
    let turned: Vec<_> =
        sides.iter().map(|&(from, to)| (rotated(from, cosine, sine), rotated(to, cosine, sine))).collect();
    let mut diagram = diagram(&turned);
    let is_sound = is_sound(&diagram, &turned);
    let mut known = vec![None; diagram.vertices.len()];

    for cell in diagram.cells.iter().filter(|cell| cell.edge != NONE && !cell.is_of_point()) {
        let Some(inside) = inside_of_side(&diagram, cell, turned[cell.segment]) else {
            continue;
        };
        let (from, to) = sides[cell.segment];
        known[diagram.end(inside.last)].get_or_insert(from);
        known[diagram.edges[inside.first].start].get_or_insert(to);
    }

    let (cosine, sine) = (math::cos(-angle), math::sin(-angle));

    for (vertex, known) in diagram.vertices.iter_mut().zip(known) {
        (vertex.x, vertex.y) = match known {
            Some(point) => (point.x as f64, point.y as f64),
            None => (cosine * vertex.x - sine * vertex.y, cosine * vertex.y + sine * vertex.x),
        };
    }

    (diagram, is_sound)
}

/// Whether a diagram has everything that it should, and nothing crosses.
fn is_sound(diagram: &Diagram, sides: &[(Point, Point)]) -> bool {
    let is_number = |vertex: usize| diagram.vertices[vertex].x.is_finite() && diagram.vertices[vertex].y.is_finite();
    let is_of_point = |edge: usize| diagram.cells[diagram.edges[edge].cell].is_of_point();

    let are_edges_sound = (0..diagram.edges.len()).filter(|&edge| is_finite(diagram, edge)).all(|edge| {
        let (start, end) = (diagram.edges[edge].start, diagram.end(edge));
        let has_point = || is_of_point(edge) || is_of_point(diagram.edges[edge].twin);

        is_number(start) && is_number(end) && (diagram.edges[edge].is_straight || has_point())
    });

    are_edges_sound
        && diagram
            .cells
            .iter()
            .filter(|cell| cell.edge != NONE && !cell.is_of_point())
            .all(|cell| is_cell_sound(diagram, cell, sides[cell.segment]))
        && diagram.is_planar(&spots(sides))
}

/// Whether no edge of the cell of a side is missing, or lies across that side.
fn is_cell_sound(diagram: &Diagram, cell: &Cell, (from, to): (Point, Point)) -> bool {
    let Some(inside) = inside_of_side(diagram, cell, (from, to)) else {
        return false;
    };
    let ([ax, ay], [dx, dy]) = (to_f64(from), {
        let (from, to) = (to_f64(from), to_f64(to));
        [to[0] - from[0], to[1] - from[1]]
    });
    let mut edge = inside.first;

    while edge != inside.last {
        if !is_finite(diagram, edge) {
            return false;
        }

        let end = &diagram.vertices[diagram.end(edge)];

        if dx * (end.y - ay) - dy * (end.x - ax) < 0.0 {
            return false;
        }

        edge = diagram.edges[edge].next;
    }

    true
}

fn is_finite(diagram: &Diagram, edge: usize) -> bool {
    diagram.edges[edge].start != NONE && diagram.end(edge) != NONE
}

/// Where a vertex is, in whole units.
pub fn place(diagram: &Diagram, vertex: usize) -> Point {
    let vertex = &diagram.vertices[vertex];
    Point::new(vertex.x.round() as i64, vertex.y.round() as i64)
}

fn edges_of<'a>(diagram: &'a Diagram, cell: &Cell) -> impl Iterator<Item = usize> + 'a {
    let first = cell.edge;
    let next = move |&edge: &usize| Some(diagram.edges[edge].next).filter(|&next| next != first);
    std::iter::successors(Some(first), next)
}

/// Of the cell of a side: from the side's end to its start.
pub fn inside_of_side(diagram: &Diagram, cell: &Cell, (from, to): (Point, Point)) -> Option<Inside> {
    let (mut first, mut last) = (None, None);
    let (mut is_past_start, mut is_last_early) = (false, false);

    for edge in edges_of(diagram, cell).filter(|&edge| is_finite(diagram, edge)) {
        if place(diagram, diagram.edges[edge].start) == to && !is_past_start {
            first = Some(edge);
        } else if first.is_some() {
            is_past_start = true;
        }

        if place(diagram, diagram.end(edge)) == from && (last.is_none() || is_last_early) {
            is_last_early = !is_past_start;
            last = Some(edge);
        }
    }

    let (first, last) = (first?, last?);
    (first != last).then_some(Inside { start: to, end: from, first, last })
}

/// Of the cell of a corner, which is inside only if the outline turns away from it.
pub fn inside_of_corner(diagram: &Diagram, cell: &Cell, sides: &Sides) -> Option<Inside> {
    let is_usable = |vertex: usize| {
        vertex != NONE && diagram.vertices[vertex].x.is_finite() && diagram.vertices[vertex].y.is_finite()
    };

    if !is_usable(diagram.edges[cell.edge].start) || !is_usable(diagram.end(cell.edge)) {
        return None;
    }

    let corner = sides.corner_of(cell);
    let point = sides.points[corner];
    let (start, end) = (place(diagram, diagram.edges[cell.edge].start), place(diagram, diagram.end(cell.edge)));
    let before = sides.points[sides.previous[corner]];
    let after = sides.points[sides.next[corner]];

    if !is_inside_corner(before, point, after, if start == point { end } else { start }) {
        return None;
    }

    // OrcaSlicer takes the last one, should there be several.
    let last = edges_of(diagram, cell)
        .filter(|&edge| is_finite(diagram, edge))
        .filter(|&edge| place(diagram, diagram.end(edge)) == point)
        .last()?;
    let first = diagram.edges[last].next;

    (first != last).then_some(Inside { start: point, end: point, first, last })
}

/// Points along a parabola: what is as far from `focus` as from the side from `a` to `b`. Three of them are always
/// there: its apex, and where it is as steep as `angle`.
pub fn points_on_parabola(
    focus: Point,
    (a, b): (Point, Point),
    (start, end): (Point, Point),
    step_size: i64,
    angle: f32,
) -> Vec<Point> {
    let along = minus(b, a);
    let size = length(along);
    let project = |point: Point| divided(dot(minus(point, a), along), size);
    let (start_x, end_x, focus_x) = (project(start), project(end), project(focus));

    let foot = closest_on_endless(focus, a, b).0;
    let down = minus(foot, focus);
    let d = length(down);

    if d == 0 {
        return vec![start, end];
    }

    let [cosine, sine] = normalized(to_f64(turned_left(down)));
    let on_parabola = |x: i64, y: i64| plus(rotated(Point::new(x, y), cosine, sine), foot);

    let bound = math::atan(f64::from(angle) * 0.5);
    let mut marks = [-bound, bound].map(|bound| (bound * d as f64) as i64);
    let height = marks[0].wrapping_mul(marks[0]) / (2 * d) + d / 2;
    let mut mark_points = marks.map(|x| on_parabola(x, height));
    let direction = if start_x > end_x { -1 } else { 1 };

    if direction < 0 {
        marks.reverse();
        mark_points.reverse();
    }

    let (from, to) = ((start_x - focus_x) * direction, (end_x - focus_x) * direction);
    let mut needs_mark = marks.map(|mark| mark * direction > from && mark * direction < to);
    let mut needs_apex = from < 0 && to > 0;
    let apex = on_parabola(0, d / 2);

    let count = ((end_x - start_x).abs() as f64 / step_size as f64).round() as i64;
    let mut points = vec![start];

    for step in 1..count {
        let x = start_x + (end_x - start_x) * step / count - focus_x;
        let y = x.wrapping_mul(x) / (2 * d) + d / 2;

        if needs_mark[0] && marks[0] * direction < x * direction {
            points.push(mark_points[0]);
            needs_mark[0] = false;
        }

        if needs_apex && x * direction > 0 {
            points.push(apex);
            needs_apex = false;
        }

        if needs_mark[1] && marks[1] * direction < x * direction {
            points.push(mark_points[1]);
            needs_mark[1] = false;
        }

        points.push(on_parabola(x, y));
    }

    if needs_apex {
        points.push(apex);
    }

    if needs_mark[1] {
        points.push(mark_points[1]);
    }

    points.push(end);
    points
}

/// Points along the edge between two points, among them one in the middle, and where it is as steep as `angle`.
pub fn points_between(
    (left, right): (Point, Point),
    (start, end): (Point, Point),
    step_size: i64,
    angle: f64,
) -> Vec<Point> {
    let d = distance(left, right);
    let sum = plus(left, right);
    let middle = Point::new(sum.x / 2, sum.y / 2);
    let axis = turned_left(minus(right, left));
    let axis_length = length(axis);
    let project = |point: Point| divided(dot(minus(point, middle), axis), axis_length);
    let (start_x, end_x) = (project(start), project(end));

    let bound = (0.5 / math::tan((PI - angle) * 0.5)) as f32;
    let mut marks = [(-d) as f32 * bound, d as f32 * bound].map(|mark| mark as i64);
    let mut mark_points = marks.map(|mark| plus(middle, super::plane::part_of(axis, mark, axis_length)));
    let direction = if start_x > end_x { -1 } else { 1 };

    if direction < 0 {
        marks.reverse();
        mark_points.reverse();
    }

    let mut needs_mark = marks.map(|mark| mark * direction > start_x * direction);
    let along = minus(end, start);
    let count = (length(along) + step_size / 2) / step_size;
    let count = count + count % 2;
    let mut points = vec![start];

    for step in 1..count {
        let here = plus(start, super::plane::part_of(along, step, count));
        let x = project(here);

        for (index, needs_mark) in needs_mark.iter_mut().enumerate() {
            if *needs_mark && marks[index] * direction < x * direction {
                points.push(mark_points[index]);
                *needs_mark = false;
            }
        }

        points.push(here);
    }

    if needs_mark[1] && marks[1] * direction < end_x * direction {
        points.push(mark_points[1]);
    }

    points.push(end);
    points
}
