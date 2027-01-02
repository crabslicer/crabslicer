// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (TreeSupport::TreeSupport, calc_branch_radius, move_out_expolys,
// projection_onto and create_node) and TreeSupport.hpp (SupportNode).

//! Trees that are slim, strong or hybrid.
//!
//! [`contacts`] puts nodes below whatever must be held up. [`down`] lets them drop from layer to layer, where each moves
//! towards its neighbours or away from the model, and those that meet become one. [`areas`] then draws a circle around
//! each, and [`lines`] the lines in those.

mod areas;
mod contacts;
mod down;
mod heights;
mod holes;
mod lines;
mod obstacles;
mod smoothing;
mod spanning;

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::sync::Arc;

use crabslicer_clipper::{ClipError, FillRule, Operation, clip_to_regions, trim_to_bounds};
use crabslicer_geometry::{Bounds, Point, Region, math};
use crabslicer_toolpaths::ToolpathError;

use crate::params::Sizes;
use crate::trees::{TreeOverhangs, find_tree_overhangs};
use crate::{EPSILON, Model, SupportAreas, SupportParams, TreeKind, TreeParams};
use obstacles::Obstacles;

pub(crate) use lines::draw_branches;

/// In millimetres.
const LEAST_RADIUS: f64 = 0.4;
const LARGEST_RADIUS: f64 = 10.0;

/// A layer of a tree. Heights are in millimetres.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BranchLayer {
    pub top: f64,
    pub height: f64,
    pub areas: Vec<BranchArea>,

    /// What all of them cover together. It is only known of the layer on the bed, for the brim.
    pub outline: Vec<Region>,
}

/// Something that is printed in one way.
#[derive(Clone, Debug, PartialEq)]
pub struct BranchArea {
    pub part: BranchPart,
    pub region: Region,

    /// Which of the dense layers it is, if that decides the direction of its lines.
    pub interface: usize,

    /// It is below a wide overhang.
    pub is_wide: bool,

    /// It moves so far from layer to layer that one wall is not enough.
    pub has_extra_wall: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchPart {
    Base,

    /// A dense layer below the model.
    Roof,

    /// The lowest of those.
    LowestRoof,

    /// A dense layer on the model.
    Floor,
}

/// Where branches are. Empty if nothing needs any.
pub(crate) fn find_branches(
    model: &Model,
    params: &SupportParams,
    tree: &TreeParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<SupportAreas, ToolpathError> {
    let settings = Settings::new(model, params, tree, is_cancelled)?;

    let overhangs = if params.has_supports() {
        find_tree_overhangs(model, params, tree, is_cancelled)?
    } else {
        vec![TreeOverhangs::default(); model.layers.len()]
    };

    let obstacles = Obstacles::new(&settings)?;
    let (mut forest, crowd) = contacts::find_contacts(&settings, &overhangs, &obstacles)?;

    if forest.is_empty() {
        return Ok(SupportAreas::default());
    }

    let heights = heights::plan_heights(&settings, &mut forest);
    down::drop_nodes(&mut forest, &heights, &settings, &obstacles)?;
    smoothing::smooth(&mut forest);

    let mut layers = areas::find_areas(&forest, &heights, &overhangs, crowd, &settings, &obstacles)?;

    if !settings.is_filled {
        holes::bring_down_holes(&mut layers, &heights, &settings, &obstacles)?;
    }

    let branches = layers.into_iter().flatten().collect();

    Ok(SupportAreas { branches, ..SupportAreas::default() })
}

/// What follows from the parameters. Lengths are in millimetres.
struct Settings<'a> {
    model: &'a Model<'a>,
    params: &'a SupportParams,
    tree: &'a TreeParams,
    sizes: Sizes,

    /// That of a branch below its tip.
    radius: f64,

    /// How much wider a branch gets for each millimetre.
    growth: f64,

    /// How far a branch moves for each millimetre.
    lean: f64,

    /// It may not move further than this from one layer to the next.
    longest_step: f64,

    /// Of a layer.
    least_height: f64,

    /// Between the support and the model above it.
    top_gap: f64,

    /// Whether any branch is.
    is_filled: bool,
    is_cancelled: &'a (dyn Fn() -> bool + Sync),
}

impl<'a> Settings<'a> {
    fn new(
        model: &'a Model<'a>,
        params: &'a SupportParams,
        tree: &'a TreeParams,
        is_cancelled: &'a (dyn Fn() -> bool + Sync),
    ) -> Result<Self, ToolpathError> {
        /// Where none is told.
        const USUAL_LEAST_HEIGHT: f64 = 0.07;

        /// Nothing can be lower.
        const LEAST_HEIGHT: f64 = 0.01;

        let least_height =
            if params.least_height == 0.0 { USUAL_LEAST_HEIGHT } else { params.least_height.max(LEAST_HEIGHT) };
        let least_height = least_height.min(params.layer_height);

        // OrcaSlicer has no more digits than this here.
        let gap = params.top_gap as f32;
        let gap = if f64::from(gap) > EPSILON { gap.max(least_height as f32) } else { gap };

        Ok(Self {
            model,
            params,
            tree,
            sizes: Sizes::new(params, model)?,
            radius: LEAST_RADIUS.max(tree.branch_diameter / 2.0),
            growth: (tree.diameter_angle * PI / 180.0).clamp(0.0, 0.5 * PI - EPSILON),
            lean: math::tan(tree.angle * PI / 180.0),
            longest_step: if tree.line_width > 0.0 { tree.line_width } else { params.line_width },
            least_height,
            top_gap: gap.into(),
            is_filled: tree.is_filled || (tree.kind == TreeKind::Hybrid && tree.fills_wide_parts),
            is_cancelled,
        })
    }

    fn check(&self) -> Result<(), ToolpathError> {
        if (self.is_cancelled)() { Err(ToolpathError::Cancelled) } else { Ok(()) }
    }

    fn scaled(&self, length: f64) -> f64 {
        self.params.scale.scaled(length)
    }

    /// The radius of a branch this far below its tip.
    fn radius_below(&self, depth: f64) -> f64 {
        let radius = if depth > self.radius { self.radius + (depth - self.radius) * self.growth } else { depth };
        let radius = radius.clamp(LEAST_RADIUS, LARGEST_RADIUS);

        if self.params.top_interface_layers > 0 { radius.max(self.radius) } else { radius }
    }

    /// How far a node in a layer of that height may move to get to the next one.
    fn step(&self, height: f64) -> f64 {
        (self.lean * height).min(self.longest_step)
    }

    /// The square of how long that is.
    fn length_squared(&self, way: Point) -> f64 {
        let unit = self.params.scale.mm_per_unit();
        let (x, y) = (way.x as f64 * unit, way.y as f64 * unit);

        x * x + y * y
    }

    /// In the same direction, but that long. What has no length stays as it is.
    fn with_length(&self, way: Point, length: f64) -> Point {
        self.with_scaled_length(way, self.scaled(length))
    }

    /// The same for a length in units.
    fn with_scaled_length(&self, way: Point, length: f64) -> Point {
        let own = self.scaled(self.length_squared(way).sqrt());

        if own < self.scaled(EPSILON) { way } else { times(way, length / own) }
    }
}

fn times(way: Point, factor: f64) -> Point {
    Point::new((way.x as f64 * factor).round() as i64, (way.y as f64 * factor).round() as i64)
}

fn plus(a: Point, b: Point) -> Point {
    Point::new(a.x + b.x, a.y + b.y)
}

fn minus(a: Point, b: Point) -> Point {
    Point::new(a.x - b.x, a.y - b.y)
}

fn distance(a: Point, b: Point) -> f64 {
    a.distance_squared(b).sqrt()
}

/// What of `regions` is outside of `others`, and of those only what may matter.
fn without(regions: &[Region], others: &[Region], margin: i64) -> Result<Vec<Region>, ClipError> {
    let Some(bounds) = Bounds::of_polygons(regions.iter().map(|region| &region.outline)) else {
        return Ok(Vec::new());
    };

    let near = trim_to_bounds(others.iter().flat_map(Region::polygons), bounds.grown(margin));

    clip_to_regions(Operation::Difference, regions.iter().flat_map(Region::polygons), &near, FillRule::NonZero)
}

/// How many nodes there are in a layer, and the direction in which they lie, in radians.
#[derive(Clone, Copy, Debug, Default)]
struct Crowd {
    in_a_layer: usize,
    direction: f32,
}

/// A place in a layer that a branch goes through. Lengths are in millimetres, but for places.
#[derive(Clone, Debug)]
struct Node {
    place: Point,

    /// From the place above it.
    way: Point,

    /// Where it goes at first if it begins on a wall. Zero if it doesn't.
    outward: Point,

    /// How many layers it is below the tip. Below zero, it is in the gap between that and the model.
    below_tip: i32,

    /// The same in millimetres.
    depth: f64,

    /// How many dense layers are still to come.
    roofs: i32,

    /// It can reach the bed.
    is_to_bed: bool,
    top: f64,
    height: f64,
    radius: f64,

    /// It is not a branch, but all of an area that is straight down from an overhang.
    is_area: bool,
    is_tail: bool,
    overhang: Arc<Region>,

    /// Those above it. The first is the one that it continues.
    above: Vec<usize>,
    parent: Option<usize>,
    child: Option<usize>,

    /// Those in the same layer that became one with it.
    merged: VecDeque<usize>,

    /// It did not become one with another.
    is_valid: bool,
    is_done: bool,
}

impl Node {
    /// A tip on a wall gets its radius once its branch goes on.
    fn set_radius(&mut self, settings: &Settings) {
        if self.radius == 0.0 && self.is_valid && !self.is_area {
            self.radius = settings.radius_below(self.depth);
        }
    }
}

/// All nodes, and which are in each layer. One may be there twice.
#[derive(Clone, Debug, Default)]
struct Forest {
    nodes: Vec<Node>,
    layers: Vec<Vec<usize>>,
}

/// What is known of a node that is below another.
struct Below {
    place: Point,
    parent: usize,
    is_to_bed: bool,
    top: f64,
    height: f64,
}

impl Forest {
    fn is_empty(&self) -> bool {
        self.layers.iter().all(Vec::is_empty)
    }

    /// Adds a node below another and those that became one with it. Gives its number.
    fn add_below(&mut self, below: Below, settings: &Settings) -> usize {
        let Below { place, parent, is_to_bed, top, height } = below;
        let number = self.nodes.len();
        let above = &self.nodes[parent];
        let depth = above.depth + above.height;

        let node = Node {
            place,
            way: minus(place, above.place),
            outward: above.outward,
            below_tip: above.below_tip + 1,
            depth,
            roofs: above.roofs - i32::from(above.below_tip >= 0),
            is_to_bed,
            top,
            height,
            radius: above.radius + (depth - above.depth) * settings.growth,
            above: std::iter::once(parent).chain(above.merged.iter().copied()).collect(),
            parent: Some(parent),
            child: None,
            merged: VecDeque::new(),
            is_valid: true,
            is_done: false,
            overhang: above.overhang.clone(),
            ..*above
        };

        for &above in &node.above {
            self.nodes[above].child = Some(number);
        }

        self.nodes.push(node);

        number
    }
}
