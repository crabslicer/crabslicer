// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportParameters.hpp, Slicing.cpp (create_from_config) and SupportMaterial.cpp
// (SupportGridParams).

use crabslicer_geometry::Scale;
use crabslicer_toolpaths::{BridgeLines, Flow, Length, ToolpathError};

use crate::{EPSILON, Model, ShapeParams, ShapeStyle};

/// No layer is lower than this, in millimetres.
const LEAST_HEIGHT: f64 = 0.01;

/// The largest length that makes sense, in millimetres.
const MAX_LENGTH: f64 = 1e6;

/// How far something may hang over without a support.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Threshold {
    /// In degrees from the bed. What is steeper needs none.
    Angle(f64),

    /// How much of its width the outer wall must rest on the layer below.
    Overlap(Length),
}

/// How the dense layers next to the model are laid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterfacePattern {
    /// Rings where the support touches the model, and else lines.
    Auto,

    /// Lines square to those of the rest of the support.
    Rectilinear,

    /// Lines that change their direction from layer to layer.
    Interlaced,
    Grid,
    Concentric,
}

/// What a brim needs of the first layer. A side without one has none of the gap either.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrimRoom {
    /// Around the model.
    pub is_outside: bool,

    /// In its holes.
    pub is_inside: bool,

    /// Between the model and the brim, in millimetres.
    pub gap: f64,
}

/// Lengths are in millimetres.
#[derive(Clone, Copy, Debug)]
pub struct SupportParams {
    pub scale: Scale,
    pub style: ShapeStyle,

    /// The room between two lines of the support.
    pub line_gap: f64,

    /// Which way the lines go, in degrees.
    pub angle: f64,

    /// The lines of the support, on any layer but the first.
    pub flow: Flow,

    /// The same on the first layer.
    pub first_layer_flow: Flow,

    /// Lays the lines of every other layer across those of the one below it.
    pub is_crossed: bool,

    /// Draws a wall around every layer of the support, and not only around the first one.
    pub has_wall: bool,

    /// How much of the first layer is filled, in percent.
    pub first_layer_density: f64,

    /// How much wider the support is on the bed.
    pub first_layer_expansion: f64,

    /// Beside the model on the first layer.
    pub first_layer_gap: f64,
    pub brim: Option<BrimRoom>,

    /// Looks for what needs support. Otherwise there is some only under [`Self::enforced_layers`].
    pub finds_overhangs: bool,
    pub threshold: Threshold,

    /// Below this many layers, everything that hangs over gets support.
    pub enforced_layers: usize,

    /// Nothing stands on the model.
    pub is_on_bed_only: bool,

    /// Leaves out what can be printed as a bridge.
    pub leaves_out_bridges: bool,

    /// Leaves out what is small enough to hold by itself.
    pub leaves_out_small: bool,

    /// How much wider the supports are than what they hold.
    pub expansion: f64,

    /// Between the support and the model above it.
    pub top_gap: f64,

    /// Between the model and the support on it.
    pub bottom_gap: f64,

    /// Beside the model.
    pub side_gap: f64,

    /// Dense layers, next to the model.
    pub top_interface_layers: u32,
    pub bottom_interface_layers: u32,
    pub interface_pattern: InterfacePattern,

    /// The room between two lines of the dense layers below the model, and of those on it.
    pub top_interface_gap: f64,
    pub bottom_interface_gap: f64,

    /// Layers of supports are as high as is best for them. Otherwise they are those of the model.
    pub has_own_heights: bool,
    pub least_height: f64,
    pub most_height: f64,

    /// Of the model, but for its first layer.
    pub layer_height: f64,
    pub nozzle_diameter: f64,

    /// How wide a line is where nothing else is set.
    pub line_width: f64,
    pub outer_wall: Flow,
    pub inner_wall: Flow,
    pub bridges: BridgeLines,

    /// Prints bridges with round threads as thick as the nozzle.
    pub has_thick_bridges: bool,

    /// Prints walls with nothing below them as bridges.
    pub has_overhang_walls: bool,
}

impl SupportParams {
    /// OrcaSlicer's own settings, with the same height for all layers.
    pub fn usual(nozzle_diameter: f32, layer_height: f64) -> Result<Self, ToolpathError> {
        let line = Flow::new(Flow::usual_width(nozzle_diameter), layer_height as f32)?;

        Ok(Self {
            scale: Scale::default(),
            style: ShapeStyle::Grid,
            line_gap: 2.5,
            angle: 0.0,
            flow: line,
            first_layer_flow: line,
            is_crossed: false,
            has_wall: false,
            first_layer_density: 90.0,
            first_layer_expansion: 2.0,
            first_layer_gap: 0.2,
            brim: None,
            finds_overhangs: true,
            threshold: Threshold::Angle(30.0),
            enforced_layers: 0,
            is_on_bed_only: false,
            leaves_out_bridges: false,
            leaves_out_small: true,
            expansion: 0.0,
            top_gap: 0.2,
            bottom_gap: 0.2,
            side_gap: 0.35,
            top_interface_layers: 3,
            bottom_interface_layers: 3,
            interface_pattern: InterfacePattern::Auto,
            top_interface_gap: 0.5,
            bottom_interface_gap: 0.5,
            has_own_heights: true,
            least_height: 0.07,
            most_height: 0.75 * f64::from(nozzle_diameter),
            layer_height,
            nozzle_diameter: nozzle_diameter.into(),
            line_width: line.width().into(),
            outer_wall: line,
            inner_wall: line,
            bridges: BridgeLines { width: None, ratio: 1.0 },
            has_thick_bridges: false,
            has_overhang_walls: true,
        })
    }

    pub(crate) fn check(&self) -> Result<(), ToolpathError> {
        let is_length = |length: f64| (0.0..=MAX_LENGTH).contains(&length);
        let is_height = |height: f64| (LEAST_HEIGHT..=MAX_LENGTH).contains(&height);

        let is_threshold = match self.threshold {
            Threshold::Angle(angle) => angle > 0.0 && angle <= 90.0,
            Threshold::Overlap(overlap) => is_length(overlap.of(self.outer_wall.width().into())),
        };

        let brim_gap = self.brim.map_or(0.0, |brim| brim.gap);
        let gaps = [self.line_gap, self.top_gap, self.bottom_gap, self.side_gap, self.first_layer_gap, brim_gap];
        let more_lengths = [self.top_interface_gap, self.bottom_interface_gap, self.line_width];
        let lengths = gaps.into_iter().chain(more_lengths).chain([self.first_layer_expansion]);

        let is_usable = is_threshold
            && { lengths }.all(is_length)
            && [self.most_height, self.layer_height, self.nozzle_diameter].into_iter().all(is_height)
            && is_length(self.least_height)
            && is_length(self.expansion.abs())
            && self.angle.is_finite()
            && (1.0..=100.0).contains(&self.first_layer_density)
            && is_length(self.bridges.ratio);

        if is_usable { Ok(()) } else { Err(ToolpathError::OutOfRange) }
    }

    pub(crate) fn scaled(&self, length: f64) -> f32 {
        self.scale.scaled(length) as f32
    }

    pub(crate) fn shapes(&self) -> ShapeParams {
        let line_width = f64::from(self.flow.spacing());

        ShapeParams {
            style: self.style,
            spacing: self.line_gap + line_width,
            angle: self.angle.to_radians_as_orca(),
            line_width,
        }
    }

    /// As high as a bridge is thick.
    pub(crate) fn bridge_height(&self) -> f64 {
        // The average for the six kinds of lines, which rounds.
        let sum: f64 = std::iter::repeat_n(self.nozzle_diameter, 6).sum();

        sum / 6.0 * self.bridges.ratio.sqrt()
    }
}

pub(crate) trait Degrees {
    /// Rounded as in OrcaSlicer.
    fn to_radians_as_orca(self) -> f64;
}

impl Degrees for f64 {
    fn to_radians_as_orca(self) -> f64 {
        std::f64::consts::PI * self / 180.0
    }
}

/// What follows from the settings, in millimetres.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sizes {
    /// The support touches the model above it.
    pub touches_above: bool,

    /// The support touches the model below it.
    pub touches_below: bool,
    pub top_gap: f64,
    pub bottom_gap: f64,

    /// How high a layer is that lies on the model.
    pub bottom_height: f64,

    /// Layers closer than this become one.
    pub least_height: f64,
    pub first_layer: f64,
}

impl Sizes {
    pub fn new(params: &SupportParams, model: &Model) -> Result<Self, ToolpathError> {
        let touches_above = params.top_interface_layers > 0 && params.top_gap == 0.0;
        let touches_below = params.bottom_interface_layers > 0 && (params.bottom_gap == 0.0 || params.top_gap == 0.0);

        let gap = |length: f64, is_none: bool| match (is_none, params.has_own_heights) {
            (true, _) => 0.0,
            (false, true) => length,
            (false, false) => (length / params.layer_height + EPSILON).round() * params.layer_height,
        };

        let bottom = if touches_below || !params.has_thick_bridges {
            params.flow.with_ratio(params.bridges.ratio)?
        } else {
            Flow::bridge((params.bridges.ratio * f64::from(params.nozzle_diameter as f32)) as f32)?
        };

        let lowest = (0..model.heights.count()).map(|layer| model.height(layer));
        let least_height = lowest.fold(params.least_height, f64::min).max(LEAST_HEIGHT);

        Ok(Self {
            touches_above,
            touches_below,
            top_gap: gap(params.top_gap, touches_above),
            bottom_gap: gap(params.bottom_gap, touches_below),
            bottom_height: bottom.height().into(),
            least_height,
            first_layer: model.top(0),
        })
    }
}

/// How much of each kind of layer is filled, from 0 to 1.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Densities {
    /// Of dense layers below the model.
    pub top: f64,

    /// Of dense layers on it.
    pub bottom: f64,

    /// Of all others.
    pub base: f64,
}

impl Densities {
    pub fn new(params: &SupportParams) -> Self {
        let spacing = f64::from(params.flow.spacing());
        let with_gap = |gap: f64| (spacing / (gap + spacing)).min(1.0);
        let base = with_gap(params.line_gap);

        Self {
            top: if params.top_interface_layers > 0 { with_gap(params.top_interface_gap) } else { base },
            bottom: with_gap(params.bottom_interface_gap),
            base,
        }
    }
}
