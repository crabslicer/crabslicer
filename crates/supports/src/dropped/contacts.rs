// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (generate_contact_points) and nfpplacer.hpp (EdgeCache).

//! Where branches begin: at the corners, along the sides and inside of what they hold up.

use std::collections::{HashSet, VecDeque};
use std::f64::consts::PI;
use std::sync::Arc;

use crabslicer_clipper::{Corner, offset_to_regions};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, math};
use crabslicer_toolpaths::ToolpathError;

use super::obstacles::{Areas, Obstacles};
use super::{Crowd, Forest, LEAST_RADIUS, Node, Settings, plus};
use crate::overhangs::{intersect_regions, subtract_regions};
use crate::requests::of_layer;
use crate::trees::TreeOverhangs;
use crate::{TreeKind, for_each};

/// Each node is in the layer of the model below what it holds.
pub(super) fn find_contacts(
    settings: &Settings,
    overhangs: &[TreeOverhangs],
    obstacles: &Obstacles,
) -> Result<(Forest, Crowd), ToolpathError> {
    let Settings { model, params, .. } = settings;
    let count = model.layers.len();
    let (gap, height) = (settings.scaled(settings.top_gap), settings.scaled(params.layer_height));
    let gap_layers = ((gap + height - 1.0) / height + 1.0) as usize;

    if count <= gap_layers + 1 {
        return Ok(Default::default());
    }

    let grid = grid(settings);

    let found = for_each(count - 1, |below| {
        settings.check()?;

        let mut contacts = Contacts {
            settings,
            grid: &grid,
            top: model.bottom(below + 1),
            spread: (settings.scaled(settings.radius) as i64) + 1,
            taken: HashSet::new(),
            nodes: Vec::new(),
            twice: Vec::new(),
        };

        let overhangs = &overhangs[below + 1];
        let covered = &obstacles.covered[below].regions;

        for overhang in &overhangs.regions {
            contacts.hold(overhang, covered)?;
        }

        for tail in &overhangs.held {
            contacts.hold_part(tail, true)?;
        }

        // As in OrcaSlicer, where a branch that begins on a wall has no width yet.
        let tip = Tip { overhang: &Arc::default(), radius: 0.0, has_roof: true, is_tail: true };

        for point in of_layer(&model.requests.on_walls, below + 1).unwrap_or_default() {
            if let Some(node) = contacts.add(point.place, &tip) {
                node.outward = point.outward;
            }
        }

        Ok((contacts.nodes, contacts.twice))
    })?;

    let mut forest = Forest { nodes: Vec::new(), layers: vec![Vec::new(); count] };

    for (layer, (nodes, twice)) in found.into_iter().enumerate() {
        for (index, node) in nodes.into_iter().enumerate() {
            let number = forest.nodes.len();
            forest.layers[layer].push(number);

            // As in OrcaSlicer.
            if twice.contains(&index) {
                forest.layers[layer].push(number);
            }

            forest.nodes.push(node);
        }
    }

    let crowd = Crowd::of(&forest, settings);

    Ok((forest, crowd))
}

/// Places for the branches inside of an overhang, in rows that are a little askew.
fn grid(settings: &Settings) -> Vec<Point> {
    const ANGLE: f64 = 22.0 / 180.0 * PI;

    let [width, depth] = settings.model.size;
    let half = Point::new(width / 2, depth / 2);
    let (width, depth) = ((2 * half.x) as f64, (2 * half.y) as f64);
    let (sin, cos) = (math::sin(ANGLE), math::cos(ANGLE));
    let reach = |x: f64, y: f64| (width * x + depth * y).round() as i64 / 2;
    let (far_x, far_y) = (reach(cos, sin), reach(sin, cos));

    let tree = settings.tree;
    let step = settings.scaled(tree.branch_distance).max(settings.scaled(tree.longest_bridge) / 2.0);

    let along = |far: i64| {
        let next = move |place: &i64| Some((*place as f64 + step) as i64);

        std::iter::successors(Some(-far), next).take_while(move |&place| place < far)
    };

    let mut grid = Vec::new();

    for x in along(far_x) {
        for y in along(far_y) {
            let (x, y) = (x as f64, y as f64);
            let place = Point::new((cos * x - sin * y).round() as i64, (cos * y + sin * x).round() as i64);

            if place.x.abs() <= half.x && place.y.abs() <= half.y {
                grid.push(place);
            }
        }
    }

    grid
}

/// Collects the contacts of one layer.
struct Contacts<'a> {
    settings: &'a Settings<'a>,
    grid: &'a [Point],

    /// Where the overhang is.
    top: f64,

    /// There is no more than one node in a square of this size, in units.
    spread: i64,
    taken: HashSet<Point>,
    nodes: Vec<Node>,

    /// Those that come twice.
    twice: Vec<usize>,
}

impl Contacts<'_> {
    fn hold(&mut self, overhang: &Region, covered: &[Region]) -> Result<(), ToolpathError> {
        /// In millimetres.
        const WIDE: f64 = 10.0;

        let settings = self.settings;
        let wide = settings.scaled(WIDE) * settings.scaled(WIDE);

        if settings.tree.kind != TreeKind::Hybrid || overhang.area() <= wide {
            return self.hold_part(overhang, false);
        }

        // What has nothing of the model below it can stand on the bed.
        let own = std::slice::from_ref(overhang);
        let radius = settings.scaled(settings.radius) as i64 as f32;
        let above_model = offset_to_regions(&intersect_regions(own, covered)?, radius, Corner::default())?;
        let free = subtract_regions(own, &above_model)?;

        if free.iter().map(Region::area).sum::<f64>() <= wide {
            return self.hold_part(overhang, false);
        }

        for region in free {
            let Some(bounds) = Bounds::of_polygons([&region.outline]) else {
                continue;
            };

            let radius = radius_of(bounds) * settings.params.scale.mm_per_unit();
            let middle = Point::new((bounds.min.x + bounds.max.x) / 2, (bounds.min.y + bounds.max.y) / 2);
            self.taken.insert(self.square(middle));
            self.twice.push(self.nodes.len());

            let node = Tip { overhang: &Arc::new(region), radius, has_roof: true, is_tail: false };
            self.nodes.push(Node { is_area: true, ..self.node(middle, &node) });
        }

        for region in &above_model {
            self.hold_part(region, false)?;
        }

        Ok(())
    }

    fn hold_part(&mut self, overhang: &Region, is_tail: bool) -> Result<(), ToolpathError> {
        let settings = self.settings;

        let Some(bounds) = Bounds::of_polygons([&overhang.outline]) else {
            return Ok(());
        };

        /// In millimetres.
        const LEAST_ROOF: f64 = 1.0;

        let least_roof = settings.scaled(LEAST_ROOF) * settings.scaled(LEAST_ROOF);

        let tip = Tip {
            overhang: &Arc::new(overhang.clone()),
            radius: (radius_of(bounds) * settings.params.scale.mm_per_unit()).clamp(LEAST_RADIUS, settings.radius),
            has_roof: overhang.area() > least_roof && !is_tail,
            is_tail,
        };

        for corner in corners(&overhang.outline) {
            self.add(corner, &tip);
        }

        for sides in overhang.polygons() {
            for place in along(sides, settings.scaled(settings.tree.branch_distance)) {
                self.add(place, &tip);
            }
        }

        if is_tail {
            return Ok(());
        }

        let radius = settings.scaled(settings.radius) as i64 as f32;
        let inner = Areas::new(offset_to_regions(std::slice::from_ref(overhang), -radius, Corner::default())?);

        for &place in self.grid {
            let is_near =
                (bounds.min.x..=bounds.max.x).contains(&place.x) && (bounds.min.y..=bounds.max.y).contains(&place.y);

            if is_near && inner.contain(place) {
                self.add(place, &tip);
            }
        }

        Ok(())
    }

    /// `None` if there is one already where it would be.
    fn add(&mut self, place: Point, tip: &Tip) -> Option<&mut Node> {
        if !self.taken.insert(self.square(place)) {
            return None;
        }

        self.nodes.push(self.node(place, tip));

        self.nodes.last_mut()
    }

    fn square(&self, place: Point) -> Point {
        Point::new(place.x / self.spread, place.y / self.spread)
    }

    /// It stands for the gap between the branch and the model.
    fn node(&self, place: Point, tip: &Tip) -> Node {
        let roofs = if tip.has_roof { self.settings.params.top_interface_layers as i32 } else { 0 };

        Node {
            place,
            way: Point::default(),
            outward: Point::default(),
            below_tip: if self.settings.top_gap == 0.0 { 0 } else { -1 },
            depth: 0.0,
            roofs,
            is_to_bed: true,
            top: self.top,
            height: self.settings.top_gap,
            radius: tip.radius,
            is_area: false,
            is_tail: tip.is_tail,
            overhang: tip.overhang.clone(),
            above: Vec::new(),
            parent: None,
            child: None,
            merged: VecDeque::new(),
            is_valid: true,
            is_done: false,
        }
    }
}

/// What is the same for all contacts of an overhang.
struct Tip<'a> {
    overhang: &'a Arc<Region>,
    radius: f64,
    has_roof: bool,
    is_tail: bool,
}

/// From the middle to a corner, in units.
fn radius_of(Bounds { min, max }: Bounds) -> f64 {
    let (width, depth) = ((max.x - min.x) as f64, (max.y - min.y) as f64);

    0.5 * (width * width + depth * depth).sqrt()
}

/// Those where the outline turns by more than 45 degrees.
fn corners(outline: &Polygon) -> impl Iterator<Item = Point> {
    const STRAIGHT: f64 = -0.7;

    let points = &outline.points;
    let count = points.len();

    (0..count).filter_map(move |index| {
        let point = points[index];
        let [before, after] = [points[(index + count - 1) % count], points[(index + 1) % count]].map(|other| {
            let (x, y) = ((point.x - other.x) as f64, (point.y - other.y) as f64);
            let squared = x * x + y * y;

            if squared > 0.0 { [x / squared.sqrt(), y / squared.sqrt()] } else { [x, y] }
        });

        (before[0] * after[0] + before[1] * after[1] > STRAIGHT).then_some(point)
    })
}

/// Places on a contour that are this far apart along it, from its first point on.
fn along(polygon: &Polygon, step: f64) -> Vec<Point> {
    let points = &polygon.points;
    let mut whole = 0.0;

    // How far it is to the end of each side.
    let ends: Vec<f64> = (0..points.len())
        .map(|index| {
            whole += super::distance(points[index], points[(index + 1) % points.len()]);
            whole
        })
        .collect();

    if whole == 0.0 {
        return Vec::new();
    }

    let step = step / whole;
    let mut places = Vec::new();
    let mut share = 0.0;

    while share < 1.0 {
        let distance = share * whole;
        let side = ends.partition_point(|&end| end < distance).min(points.len() - 1);
        let rest = distance - if side > 0 { ends[side - 1] } else { 0.0 };
        let (from, to) = (points[side], points[(side + 1) % points.len()]);
        let angle = math::atan2((to.y - from.y) as f64, (to.x - from.x) as f64);
        let angle = if angle.is_sign_negative() { angle + 2.0 * PI } else { angle };
        let way = Point::new((rest * math::cos(angle)).round() as i64, (rest * math::sin(angle)).round() as i64);

        places.push(plus(from, way));
        share += step;
    }

    places
}

impl Crowd {
    /// The direction is that of the line which all nodes together are closest to.
    fn of(forest: &Forest, settings: &Settings) -> Self {
        let filled = forest.layers.iter().filter(|layer| !layer.is_empty()).count();

        if filled == 0 {
            return Self::default();
        }

        let unit = settings.params.scale.mm_per_unit();
        let (mut x_sum, mut y_sum, mut product_sum, mut square_sum) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut count = 0;

        for &node in forest.layers.iter().flatten() {
            let place = forest.nodes[node].place;
            let x = (f64::from(place.x as f32) * unit) as f32;
            let y = (f64::from(place.y as f32) * unit) as f32;

            x_sum += x;
            y_sum += y;
            product_sum += x * y;
            square_sum += x * x;
            count += 1;
        }

        let number = count as f32;
        let rise = number * product_sum - x_sum * y_sum;

        Self { in_a_layer: count / filled, direction: math::atan2f(rise, number * square_sum - x_sum * x_sum) }
    }
}
