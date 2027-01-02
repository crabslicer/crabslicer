// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (drop_nodes).

//! Lets the nodes of each layer drop to the one below it.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crabslicer_clipper::{ClipError, Operation, cut_paths};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_toolpaths::ToolpathError;

use super::heights::Level;
use super::obstacles::{Areas, Obstacles, RESOLUTION};
use super::spanning::neighbours;
use super::{Below, Forest, Node, Settings, minus, plus, times, without};
use crate::{CLOSE, EPSILON, TreeKind, for_each, polygons};

pub(super) fn drop_nodes(
    forest: &mut Forest,
    levels: &[Level],
    settings: &Settings,
    obstacles: &Obstacles,
) -> Result<(), ToolpathError> {
    for layer in (1..levels.len()).rev() {
        settings.check()?;

        if forest.layers[layer].is_empty() {
            continue;
        }

        let layer = Dropping {
            settings,
            obstacles,
            contours: polygons(&obstacles.outlines[levels[layer].layer].regions),
            layer,
            own: levels[layer],
            next: levels[layer - 1],
        };

        layer.drop(forest)?;
    }

    Ok(())
}

/// Nodes that stand on the same part of the model, or that all can reach the bed.
struct Group {
    is_to_bed: bool,
    nodes: Vec<usize>,
    neighbours: Vec<Vec<usize>>,
}

/// What becomes of a node.
#[derive(Default)]
enum Fate {
    /// It is part of another one, or stands on the model.
    #[default]
    Done,

    /// What is left of an area, each with its middle.
    Areas(Vec<(Point, Region)>),

    /// It gets no wider than that distance, in millimetres.
    Moves { place: Point, is_to_bed: bool, distance: f64 },

    /// Nothing can hold it.
    Falls,

    /// It is too deep in the model to go on.
    Ends,
}

/// The step from one layer to the next.
struct Dropping<'a> {
    settings: &'a Settings<'a>,
    obstacles: &'a Obstacles<'a>,

    /// The model at this height.
    contours: Vec<Polygon>,
    layer: usize,
    own: Level,
    next: Level,
}

impl Dropping<'_> {
    fn drop(&self, forest: &mut Forest) -> Result<(), ToolpathError> {
        let (groups, mut falling) = self.group(forest);

        for group in groups {
            self.merge(&group, forest)?;

            for &number in &group.nodes {
                forest.nodes[number].set_radius(self.settings);
            }

            let nodes = &forest.nodes;
            let fates = for_each(group.nodes.len(), |index| self.fate(&group, index, nodes))?;

            for (&number, fate) in group.nodes.iter().zip(fates) {
                match fate {
                    Fate::Done => {}
                    Fate::Ends => forest.nodes[number].is_valid = false,
                    Fate::Falls => falling.push_front(number),
                    Fate::Areas(parts) => {
                        for (place, region) in parts {
                            let below = self.add(forest, number, place, true);
                            forest.nodes[below].overhang = Arc::new(region);
                        }
                    }
                    Fate::Moves { place, is_to_bed, distance } => {
                        let above = forest.nodes[number].radius;
                        let below = self.add(forest, number, place, is_to_bed);
                        let radius = &mut forest.nodes[below].radius;
                        *radius = above.max(radius.min(distance));
                    }
                }
            }
        }

        if !falling.is_empty() {
            forest.take_out(falling);
        }

        Ok(())
    }

    /// Adds a node to the next layer.
    fn add(&self, forest: &mut Forest, parent: usize, place: Point, is_to_bed: bool) -> usize {
        let Level { top, height, .. } = self.next;
        let number = forest.add_below(Below { place, parent, is_to_bed, top, height }, self.settings);
        forest.layers[self.layer - 1].push(number);

        number
    }

    /// The groups, and the nodes that nothing can hold.
    fn group(&self, forest: &Forest) -> (Vec<Group>, VecDeque<usize>) {
        let parts = &self.obstacles.covered[self.own.layer];
        let mut falling = VecDeque::new();
        let mut groups = vec![Vec::new(); 1 + parts.regions.len()];

        // Of several nodes at the same place, only the last one goes on.
        let mut places: Vec<HashMap<Point, usize>> = vec![HashMap::new(); groups.len()];

        for &number in &forest.layers[self.layer] {
            let node = &forest.nodes[number];

            if self.settings.params.is_on_bed_only && !node.is_to_bed {
                falling.push_front(number);
                continue;
            }

            let group = if node.is_to_bed { 0 } else { self.closest_part(parts, node.place) };
            let nodes = &mut groups[group];
            let index = *places[group].entry(node.place).or_insert(nodes.len());

            if index == nodes.len() {
                nodes.push(number);
            } else {
                nodes[index] = number;
            }
        }

        let scale = self.settings.params.scale;

        let groups = groups.into_iter().enumerate().filter(|(_, nodes)| !nodes.is_empty()).map(|(index, nodes)| {
            let places: Vec<Point> = nodes.iter().map(|&node| forest.nodes[node].place).collect();

            Group { is_to_bed: index == 0, nodes, neighbours: neighbours(&places, scale) }
        });

        (groups.collect(), falling)
    }

    /// The group of the part that the place is in, or else of the one with the closest corner.
    fn closest_part(&self, parts: &Areas, place: Point) -> usize {
        if let Some(part) = parts.position(place) {
            return 1 + part;
        }

        let mut closest = (f64::MAX, 0);

        for (index, part) in parts.regions.iter().enumerate() {
            let Some(corner) = closest_corner(&part.outline, place) else {
                continue;
            };

            let distance = self.settings.length_squared(minus(place, corner));

            if distance < closest.0 {
                closest = (distance, index + 1);
            }
        }

        closest.1
    }

    /// Makes one of nodes that are so close that they can meet in the next layer.
    fn merge(&self, group: &Group, forest: &mut Forest) -> Result<(), ToolpathError> {
        for (index, &number) in group.nodes.iter().enumerate() {
            let node = &forest.nodes[number];

            if !node.is_valid {
                continue;
            }

            let near: Vec<usize> = group.neighbours[index].iter().map(|&other| group.nodes[other]).collect();

            if !near.is_empty() {
                forest.nodes[number].set_radius(self.settings);
            }

            let node = &forest.nodes[number];
            let step = self.settings.step(node.height);
            let is_close = |other: &Node| self.settings.length_squared(minus(other.place, node.place)) < step * step;

            if node.is_area {
                for other in near {
                    forest.take_in(number, other, self.settings);
                }
            } else if let [other] = near[..]
                && is_close(&forest.nodes[other])
                && group.nodes.len() == 2
                && !forest.nodes[other].is_area
            {
                self.join(number, other, group.is_to_bed, forest)?;
            } else if near.len() > 1 {
                let close = near.into_iter().filter(|&other| {
                    let other = &forest.nodes[other];

                    is_close(other) && !other.is_area && node.depth >= other.depth
                });

                for other in close.collect::<Vec<_>>() {
                    forest.merge(number, other);
                }
            }
        }

        Ok(())
    }

    /// The last two nodes of a group meet halfway.
    fn join(&self, number: usize, other: usize, is_to_bed: bool, forest: &mut Forest) -> Result<(), ToolpathError> {
        let (own, neighbour) = (&forest.nodes[number], &forest.nodes[other]);
        let sum = plus(own.place, neighbour.place);
        let mut place = Point::new(sum.x / 2, sum.y / 2);

        if is_to_bed {
            let radius = self.settings.radius_below(own.depth + self.next.height);
            let farthest = self.farthest();
            let distance = RESOLUTION + EPSILON;

            if let Some(out) = self.obstacles.leave_avoidance(radius, self.next.layer, place, distance, farthest)? {
                place = out;
            }
        }

        let is_parent = match (own.parent, neighbour.parent) {
            (Some(_), Some(_)) => own.depth >= neighbour.depth,
            (own, _) => own.is_some(),
        };

        let (parent, joined) = if is_parent { (number, other) } else { (other, number) };
        forest.nodes[parent].merged.push_front(joined);

        let is_to_bed = !self.obstacles.collision(0.0, self.next.layer)?.contain(place);
        self.add(forest, parent, place, is_to_bed);

        forest.nodes[number].is_valid = false;
        forest.nodes[other].is_valid = false;

        Ok(())
    }

    /// How far a node may be moved out of the model.
    fn farthest(&self) -> f64 {
        self.longest_move() + RESOLUTION + EPSILON
    }

    /// With more walls, branches are strong enough to lean further.
    fn longest_move(&self) -> f64 {
        let Settings { params, tree, lean, .. } = self.settings;

        lean * params.layer_height * f64::from(tree.walls.max(1))
    }

    fn fate(&self, group: &Group, index: usize, nodes: &[Node]) -> Result<Fate, ToolpathError> {
        let Self { settings, obstacles, own, next, .. } = self;
        let node = &nodes[group.nodes[index]];

        if !node.is_valid {
            return Ok(Fate::Done);
        }

        let below = obstacles.collision(0.0, next.layer)?;

        if node.is_area {
            let left = without(std::slice::from_ref(&node.overhang), &below.regions, CLOSE as i64)?;

            return Ok(Fate::Areas(left.into_iter().map(|region| (middle(&region.outline), region)).collect()));
        }

        if !group.is_to_bed {
            let model = obstacles.collision(0.0, own.layer)?;

            if model.contain(node.place) {
                let out = minus(node.place, model.closest_on_side(node.place));

                if settings.length_squared(out) >= node.radius * node.radius {
                    return Ok(if settings.params.is_on_bed_only { Fate::Falls } else { Fate::Ends });
                }

                if let Some(parent) = node.parent
                    && self.is_cut(node.place, nodes[parent].place)?
                {
                    return Ok(Fate::Ends);
                }
            }
        }

        let to_others = self.way_to_others(group, index, nodes)?;
        let to_outside = self.way_out(node)?;
        let has_way_out = settings.length_squared(to_outside) > 0.0;

        let way = match node {
            node if node.is_tail && node.depth < 3.0 => node.outward,
            _ if has_way_out => to_outside,
            _ => to_others,
        };

        let way = settings.with_length(way, settings.step(node.height));

        let place = plus(node.place, way);
        let out = minus(below.closest_on_side(place), node.place);
        let distance = out.distance_squared(Point::default()).sqrt() * settings.params.scale.mm_per_unit();

        Ok(Fate::Moves { place, is_to_bed: !below.contain(place), distance })
    }

    /// To where the neighbours are, those close by more than others.
    fn way_to_others(&self, group: &Group, index: usize, nodes: &[Node]) -> Result<Point, ToolpathError> {
        /// Closer to the bed than this many millimetres, only slim branches move.
        const STILL: f64 = 5.0;

        let settings = self.settings;
        let node = &nodes[group.nodes[index]];
        let near = &group.neighbours[index];
        let still = if settings.tree.kind == TreeKind::Slim { 0.0 } else { STILL };
        let step = settings.step(node.height);
        let way_to = |other: usize| minus(nodes[group.nodes[other]].place, node.place);

        // OrcaSlicer has no more digits than this here.
        let squared = |way: Point| settings.length_squared(way) as f32;

        let is_met = match near[..] {
            [] => true,
            [other] => f64::from(squared(way_to(other))) < step * step,
            _ => false,
        };

        if node.top <= still || is_met {
            return Ok(Point::default());
        }

        let is_strong = settings.tree.kind == TreeKind::Strong;
        let radius_on_bed = |node: &Node| settings.radius_below(node.depth + node.top);
        let mut sum = Point::default();

        for &other in near {
            let neighbour = &nodes[group.nodes[other]];
            let way = way_to(other);
            let distance = squared(way);

            // Further away, they don't meet before they are on the bed.
            let farthest = settings.lean * (node.top - still) + radius_on_bed(node).max(radius_on_bed(neighbour));

            if !neighbour.is_valid || f64::from(distance) > farthest * farthest {
                continue;
            }

            let (later, earlier) = if other > index { (neighbour, node) } else { (node, neighbour) };

            if self.is_cut(later.place, earlier.place)? {
                continue;
            }

            sum = plus(sum, if is_strong { way } else { times(way, f64::from(1.0 / distance)) });
        }

        let is_far = is_strong && settings.length_squared(sum) > step * step;

        Ok(if is_far { settings.with_length(sum, step) } else { sum })
    }

    /// To where a branch no longer has the model below it. Zero if there is no need to move, or no way.
    fn way_out(&self, node: &Node) -> Result<Point, ToolpathError> {
        let Self { settings, obstacles, own, next, .. } = self;
        let radius = settings.radius_below(node.depth + next.height);
        let avoided = obstacles.avoidance(radius, next.layer)?;
        let out = avoided.closest_on_side(node.place);
        let longest = self.longest_move();
        let farthest = longest * longest * (own.layer * own.layer) as f64;

        let is_reachable = settings.length_squared(minus(out, node.place)) <= farthest
            && avoided.contain(node.place)
            && !self.is_cut(out, node.place)?;

        if is_reachable {
            return Ok(minus(out, node.place));
        }

        let out = obstacles.leave_collision(radius, next.layer, node.place, self.farthest())?;

        Ok(out.map(|out| minus(out, node.place)).unwrap_or_default())
    }

    /// Whether the model is between two places.
    fn is_cut(&self, from: Point, to: Point) -> Result<bool, ClipError> {
        Ok(!cut_paths(Operation::Intersection, [&[from, to][..]], &self.contours)?.is_empty())
    }
}

fn closest_corner(polygon: &Polygon, place: Point) -> Option<Point> {
    let mut closest: Option<(f64, Point)> = None;

    for &point in &polygon.points {
        let distance = place.distance_squared(point);

        if closest.is_none_or(|(least, _)| distance < least) {
            closest = Some((distance, point));
        }
    }

    closest.map(|(_, point)| point)
}

/// Where it would stand on a needle.
fn middle(polygon: &Polygon) -> Point {
    let points = &polygon.points;
    let mut area = 0.0;
    let mut sum = [0.0; 2];

    let Some(last) = points.last() else {
        return Point::default();
    };

    let mut from = [last.x as f64, last.y as f64];

    for point in points {
        let to = [point.x as f64, point.y as f64];
        let part = from[0] * to[1] - from[1] * to[0];

        area += part;
        sum[0] += (from[0] + to[0]) * part;
        sum[1] += (from[1] + to[1]) * part;
        from = to;
    }

    let [x, y] = sum.map(|sum| (sum / (3.0 * area)).round() as i64);

    Point::new(x, y)
}

impl Forest {
    /// Makes one node part of another in the same layer.
    fn merge(&mut self, number: usize, other: usize) {
        let more: Vec<usize> = self.nodes[other].merged.iter().copied().collect();
        self.nodes[other].is_valid = false;

        let merged = &mut self.nodes[number].merged;
        merged.push_front(other);
        merged.extend(more);
    }

    /// Makes a branch part of an area if it is wholly inside.
    fn take_in(&mut self, number: usize, other: usize, settings: &Settings) {
        let (node, circle) = (&self.nodes[number], &self.nodes[other]);

        if !circle.is_valid || circle.is_area {
            return;
        }

        let radius = settings.scaled(circle.radius) as i64;
        let sides = [(0, 0), (0, radius), (0, -radius), (-radius, 0), (radius, 0)];

        if !sides.iter().all(|&(x, y)| node.overhang.contains(plus(circle.place, Point::new(x, y)))) {
            return;
        }

        let (below_tip, roofs, depth) = (circle.below_tip, circle.roofs, circle.depth);
        let node = &mut self.nodes[number];
        node.below_tip = node.below_tip.max(below_tip);
        node.roofs = node.roofs.max(roofs);
        node.depth = node.depth.max(depth);

        self.merge(number, other);
    }

    /// Takes out nodes that nothing holds, and all that is above them.
    fn take_out(&mut self, mut falling: VecDeque<usize>) {
        let nodes = &mut self.nodes;

        while let Some(last) = falling.pop_back() {
            let mut next = Some(last);

            while let Some(number) = next {
                let (parent, child) = (nodes[number].parent, nodes[number].child);

                if let Some(parent) = parent {
                    nodes[parent].child = child;

                    for above in nodes[number].above.clone() {
                        if nodes[above].child == Some(number) {
                            nodes[above].child = child;
                        }
                    }
                }

                if let Some(child) = child {
                    let above = nodes[number].above.clone();
                    let below = &mut nodes[child];
                    below.parent = parent;

                    if let Some(index) = below.above.iter().position(|&above| above == number) {
                        below.above.remove(index);
                    }

                    below.above.extend(above);
                }

                nodes[number].is_done = true;

                for &merged in &nodes[number].merged {
                    if !nodes[merged].is_done {
                        falling.push_front(merged);
                    }
                }

                next = parent;
            }
        }

        for layer in &mut self.layers {
            layer.retain(|&number| !nodes[number].is_done);
        }
    }
}
