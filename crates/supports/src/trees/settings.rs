// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupportCommon.hpp (TreeSupportMeshGroupSettings and TreeSupportSettings).

//! What follows from the settings of trees, in units and layers.

use std::f64::consts::PI;

use crabslicer_geometry::{Scale, math};
use crabslicer_toolpaths::ToolpathError;

use crate::params::Sizes;
use crate::{EPSILON, Model, SupportParams, TreeParams};

/// How much wider a branch on the model may get where it joins one on the bed, in millimetres.
const GROWTH_ON_MODEL: f64 = 1.0;

/// A branch that stands on the model is at least this high, in millimetres.
const LEAST_HEIGHT_ON_MODEL: f64 = 1.0;

/// How wide branches are on the bed, in millimetres.
const FOOT_DIAMETER: f64 = 7.5;

/// How fast branches may get wider towards the bed, in radians.
const FOOT_ANGLE: f64 = 0.7;

#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub scale: Scale,
    pub line_width: i64,
    pub layer_height: i64,
    pub branch_radius: i64,
    pub tip_radius: i64,

    /// How far a branch may move from one layer to the next, and how far it should.
    pub fast: i64,
    pub slow: i64,

    /// Over how many layers a tip gets as wide as a branch.
    pub tip_layers: usize,

    /// How much wider branches get with each layer.
    pub growth: f64,
    pub foot_growth: f64,

    /// Below this layer, branches may get wider for the bed.
    pub foot_layers: i64,

    pub growth_on_model: i64,
    pub least_layers_on_model: usize,
    pub stands_on_model: bool,

    /// Beside the model, and how little of that will do near what hangs over.
    pub side_gap: i64,
    pub least_side_gap: i64,

    /// In layers.
    pub top_gap: usize,
    pub bottom_gap: usize,
    pub top_interface_layers: usize,
    pub bottom_interface_layers: usize,
    pub touches_above: bool,

    /// Between lines that hold up a branch each.
    pub branch_distance: i64,

    /// How much of what hangs over is held up, in percent.
    pub tip_density: f64,
    pub resolution: i64,

    /// What OrcaSlicer takes for the size of the smallest feature.
    pub least_feature: i64,

    /// The tops of the layers below the model: those of a raft, and others up to the model. They come before those of
    /// the model wherever layers are counted.
    below_model: Vec<f64>,

    /// The top of the first layer of the model and the height of all others, in millimetres.
    first_top: f64,
    height: f64,
}

impl Settings {
    pub fn new(params: &SupportParams, tree: &TreeParams, model: &Model) -> Result<Self, ToolpathError> {
        let scaled = |length: f64| params.scale.scaled(length) as i64;
        let sizes = Sizes::new(params, model)?;

        let layer_height = scaled(params.layer_height);
        let line_width = params.flow.scaled_width(params.scale);
        let branch_diameter = scaled(tree.branch_diameter);
        let branch_radius = branch_diameter / 2;
        let tip_radius = scaled(tree.tip_diameter).clamp(0, branch_diameter) / 2;

        if layer_height <= 0 || line_width < 3 || branch_radius <= 0 || tip_radius <= 0 {
            return Err(ToolpathError::OutOfRange);
        }

        let tip_layers = ((branch_radius - tip_radius) / (line_width / 3)).max(branch_radius / layer_height);

        if tip_layers <= 0 {
            return Err(ToolpathError::OutOfRange);
        }

        let upright = 0.5 * PI - EPSILON;
        let radians = |degrees: f64, most: f64| (degrees * PI / 180.0).clamp(0.0, most.max(0.0));
        let angle = radians(tree.angle, upright);
        let slow_angle = radians(tree.slow_angle, angle - EPSILON);
        let growth = math::tan(radians(tree.diameter_angle, upright)) * layer_height as f64;
        let foot_growth = (math::tan(FOOT_ANGLE) * layer_height as f64).min(0.5 * line_width as f64);
        let foot_radius = scaled(FOOT_DIAMETER) / 2;

        let side_gap = scaled(params.side_gap);
        let widths = model.regions.iter().map(|region| f64::from(region.lines.outer_wall.width()));
        let least_side_gap = side_gap.min(scaled(0.5 * widths.fold(0.0, f64::max)));
        let touches_above = params.top_gap < EPSILON;
        let least_side_gap = if touches_above { least_side_gap.max(scaled(0.1)) } else { least_side_gap };
        let in_layers = |gap: f64| (scaled(gap) as f64 / layer_height as f64).round() as usize;

        Ok(Self {
            scale: params.scale,
            line_width,
            layer_height,
            branch_radius,
            tip_radius,
            fast: (math::tan(angle) * layer_height as f64) as i64,
            slow: (math::tan(slow_angle) * layer_height as f64) as i64,
            tip_layers: tip_layers as usize,
            growth,
            foot_growth,
            foot_layers: ((foot_radius - branch_radius) as f64 / foot_growth) as i64,
            growth_on_model: scaled(GROWTH_ON_MODEL) / 2,
            least_layers_on_model: divide_up(scaled(LEAST_HEIGHT_ON_MODEL), layer_height) as usize,
            stands_on_model: !params.is_on_bed_only,
            side_gap: side_gap.max(least_side_gap),
            least_side_gap,
            top_gap: in_layers(sizes.top_gap),
            bottom_gap: in_layers(sizes.bottom_gap),
            top_interface_layers: params.top_interface_layers as usize,
            bottom_interface_layers: params.bottom_interface_layers as usize,
            touches_above: sizes.touches_above,
            branch_distance: scaled(tree.branch_distance),
            tip_density: tree.tip_density,
            resolution: scaled(tree.resolution),
            least_feature: scaled(tree.least_feature),
            first_top: if params.raft.is_some() {
                params.model_bottom() + params.layer_height
            } else {
                sizes.first_layer
            },
            below_model: layers_below_model(params, &sizes),
            height: params.layer_height,
        })
    }

    pub fn scaled(&self, length: f64) -> i64 {
        self.scale.scaled(length) as i64
    }

    /// Areas smaller than this count as none, in square units.
    pub fn tiny_area(&self) -> f64 {
        let side = self.scale.scaled(0.001);

        side * side
    }

    pub fn has_least_side_gap(&self) -> bool {
        self.side_gap > self.least_side_gap
    }

    /// How wide a branch is this far below its tip, where `foot` counts how many times it got wider for the bed.
    pub fn radius(&self, below_tip: usize, foot: f64) -> i64 {
        let radius = if below_tip <= self.tip_layers {
            let share = (self.branch_radius - self.tip_radius) as u64 * below_tip as u64 / self.tip_layers as u64;

            (self.tip_radius as u64 + share) as f64
        } else {
            self.branch_radius as f64 + (below_tip - self.tip_layers) as f64 * self.growth
        };

        (radius + foot * (self.foot_growth - self.growth).max(0.0)) as i64
    }

    /// How wide a branch on the bed should be at least, in a layer.
    pub fn least_radius(&self, layer: usize) -> i64 {
        let layers = (self.foot_layers - layer as i64) as f64;

        if layers > 0.0 { (self.branch_radius as f64 + layers * self.foot_growth) as i64 } else { 0 }
    }

    /// How many layers are below the model. Without a raft there are none.
    pub fn layers_below_model(&self) -> usize {
        self.below_model.len()
    }

    /// The top of a layer, in millimetres.
    pub fn top(&self, layer: usize) -> f64 {
        match self.below_model.get(layer) {
            Some(&top) => top,
            None => self.first_top + (layer - self.below_model.len()) as f64 * self.height,
        }
    }

    pub fn bottom(&self, layer: usize) -> f64 {
        if layer > 0 { self.top(layer - 1) } else { 0.0 }
    }

    /// The lowest layer whose top is that high, and the highest one whose top is not above it.
    pub fn layer_from(&self, height: f64) -> usize {
        if self.is_below_model(height) {
            return self.below_model.partition_point(|&top| top < height - EPSILON);
        }

        self.below_model.len() + ((height - self.first_top) / self.height).ceil().max(0.0) as usize
    }

    pub fn layer_up_to(&self, height: f64) -> usize {
        if self.is_below_model(height) {
            return self.below_model.partition_point(|&top| top <= height + EPSILON).saturating_sub(1);
        }

        self.below_model.len() + ((height - self.first_top) / self.height).floor().max(0.0) as usize
    }

    fn is_below_model(&self, height: f64) -> bool {
        !self.below_model.is_empty() && height < self.first_top - EPSILON
    }

    /// The difference between layers, in millimetres.
    pub fn height(&self) -> f64 {
        self.height
    }
}

fn layers_below_model(params: &SupportParams, sizes: &Sizes) -> Vec<f64> {
    let mut tops = Vec::new();

    if params.raft.is_none() {
        return tops;
    }

    let raft = &sizes.raft;
    let mut top = sizes.first_layer;
    tops.push(top);

    for _ in 2..raft.count() {
        top += raft.height;
        tops.push(top);
    }

    if raft.is_thick() {
        top = raft.top;
        tops.push(top);
    }

    let rest = raft.model_bottom - top;

    if rest > EPSILON {
        let count = ((rest - EPSILON) / params.most_height).ceil();

        for _ in 0..count as usize {
            top += rest / count;
            tops.push(top);
        }
    }

    tops
}

pub(crate) fn divide_up(dividend: i64, divisor: i64) -> i64 {
    (dividend + divisor - 1) / divisor
}
