// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PrintObject.cpp, PrintRegion.cpp, LayerRegion.cpp and Fill/Fill.cpp.

//! Fills the inside of each layer with lines.

mod chain;
mod close_ends;
mod connect;
mod edge_grid;
mod fills;
mod groups;
mod line_tree;
mod lines;
mod monotonic;
mod over_sparse;
mod patterns;
mod support;
#[cfg(test)]
mod tests;

use crabslicer_clipper::{FillRule, Operation, clip};
use crabslicer_geometry::{Polygon, Region, Scale};
use crabslicer_slicing::{LayerHeights, Surface};

use crate::regions::by_region;
use crate::solid::{Exposed, FillArea, FillKind, FillRegion, add_shells, grow_exposed, inside_walls};
use crate::{BridgeLines, Flow, LayerWalls, Length, ToolpathError, for_each_layer, polygons};

pub use fills::{FillStyle, Infill, LineSpeeds, make_infill, make_region_infill};
pub use support::{SupportFilling, SupportPattern};

/// How lines are laid in an area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// Lines there and back, square to those of the layer below.
    Rectilinear,

    /// Lines there and back, in the same direction in every layer.
    AlignedRectilinear,

    /// Lines that are all printed from the same side to the other, which gives an even shine.
    Monotonic,

    /// As [`Pattern::Monotonic`], but the lines are not joined at their ends.
    MonotonicLine,

    /// Two sets of lines that cross in every layer.
    Grid,

    /// Three sets of lines that meet in points.
    Triangles,

    /// Three sets of lines that form triangles and hexagons.
    Stars,

    /// Three sets of lines that move with the height, so that they form cubes on their corners.
    Cubic,

    /// Lines that turn by a right angle every few layers, with waves in between.
    CrossHatch,
}

/// Widths of lines in millimetres.
#[derive(Clone, Copy, Debug)]
pub struct LineWidths {
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub sparse: f64,
    pub solid: f64,
    pub top: f64,

    /// For all lines of the first layer, instead of the others.
    pub first_layer: Option<f64>,
}

/// How to fill layers. Lengths are in millimetres and densities in percent.
#[derive(Clone, Copy, Debug)]
pub struct InfillParams {
    pub scale: Scale,
    pub nozzle_diameter: f32,
    pub first_layer_height: f64,
    pub layer_height: f64,
    pub widths: LineWidths,

    /// How many walls a layer has, the outer one included.
    pub walls: u32,

    /// How many layers at the top are filled up, and how thick those are at least.
    pub top_layers: u32,
    pub top_thickness: f64,
    pub bottom_layers: u32,
    pub bottom_thickness: f64,
    pub sparse_pattern: Pattern,
    pub top_pattern: Pattern,
    pub bottom_pattern: Pattern,

    /// For solid areas that are not seen.
    pub solid_pattern: Pattern,
    pub sparse_density: f64,
    pub top_density: f64,
    pub bottom_density: f64,

    /// In degrees counter-clockwise from the x axis.
    pub sparse_direction: f64,
    pub solid_direction: f64,

    /// How far a sparse line runs along the wall to hold on to it. A percentage is of the width of a line.
    pub anchor: Length,

    /// Two sparse lines are joined along the wall when that takes no more than this.
    pub longest_anchor: Length,

    /// Prints bridges with round threads as thick as the nozzle, rather than with lines as high as the layer.
    pub has_thick_bridges: bool,
    pub has_thick_internal_bridges: bool,
    pub bridges: BridgeLines,

    /// In mm². Sparse areas up to this size are filled up.
    pub least_sparse_area: f64,

    /// In percent, up to 125, where the lines overlap.
    pub bridge_density: f64,
    pub internal_bridge_density: f64,

    /// Vase mode: there are no tops, and nothing above the bottom layers is filled up.
    pub is_vase: bool,

    /// Layers of a raft below the model, which count where lines turn from layer to layer. With any, no layer of the
    /// model lies on the bed.
    pub raft_layers: usize,
}

/// What a line is for, which decides how wide it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineKind {
    OuterWall,
    InnerWall,
    Sparse,
    Solid,
    Top,
}

/// Lengths above this are not worth supporting, and could lead to coordinates that are out of range. In units.
const MAX_LENGTH: f64 = 1e12;

/// Lines closer together than this could take forever. In units.
const LEAST_SPACING: i64 = 10_000;

/// In percent. With less, lines would be too far apart to count.
const LEAST_DENSITY: f64 = 0.1;
/// Lines of a bridge may overlap this much.
const MOST_BRIDGE_DENSITY: f64 = 125.0;

impl InfillParams {
    /// OrcaSlicer's own settings, with the same height for all layers.
    pub fn usual(nozzle_diameter: f32, layer_height: f64) -> Self {
        let width = f64::from(Flow::usual_width(nozzle_diameter));

        Self {
            scale: Scale::default(),
            nozzle_diameter,
            first_layer_height: layer_height,
            layer_height,
            widths: LineWidths {
                outer_wall: width,
                inner_wall: width,
                sparse: width,
                solid: width,
                top: width,
                first_layer: None,
            },
            walls: 2,
            top_layers: 4,
            top_thickness: 0.6,
            bottom_layers: 3,
            bottom_thickness: 0.0,
            sparse_pattern: Pattern::CrossHatch,
            top_pattern: Pattern::MonotonicLine,
            bottom_pattern: Pattern::Monotonic,
            solid_pattern: Pattern::Monotonic,
            sparse_density: 20.0,
            top_density: 100.0,
            bottom_density: 100.0,
            sparse_direction: 45.0,
            solid_direction: 45.0,
            anchor: Length::Percent(400.0),
            longest_anchor: Length::Millimetres(20.0),
            has_thick_bridges: false,
            has_thick_internal_bridges: true,
            bridges: BridgeLines::usual(nozzle_diameter),
            least_sparse_area: 15.0,
            bridge_density: 100.0,
            internal_bridge_density: 100.0,
            is_vase: false,
            raft_layers: 0,
        }
    }

    /// Whether every setting is within bounds, and every line can be printed.
    pub fn check(&self) -> Result<(), ToolpathError> {
        let is_usable = |length: f64| length >= 0.0 && self.scale.scaled(length) <= MAX_LENGTH;
        let is_height = |height: f64| height > 0.0 && is_usable(height);
        let is_density = |percent: f64| (LEAST_DENSITY..=100.0).contains(&percent);
        let is_bridge_density = |percent: f64| (LEAST_DENSITY..=MOST_BRIDGE_DENSITY).contains(&percent);
        let is_density_or_none = |percent: f64| percent == 0.0 || is_density(percent);
        let is_direction = |degrees: f64| (-360.0..=360.0).contains(&degrees);

        let is_length = |length: Length| match length {
            Length::Millimetres(length) => is_usable(length),
            Length::Percent(percent) => (0.0..=1e6).contains(&percent),
        };

        if !is_height(self.first_layer_height)
            || !is_height(self.layer_height)
            || !is_height(self.nozzle_diameter.into())
            || ![self.top_thickness, self.bottom_thickness, self.least_sparse_area].into_iter().all(is_usable)
            || ![self.sparse_density, self.top_density].into_iter().all(is_density_or_none)
            || !is_density(self.bottom_density)
            || ![self.bridge_density, self.internal_bridge_density].into_iter().all(is_bridge_density)
            || ![self.sparse_direction, self.solid_direction].into_iter().all(is_direction)
            || !is_length(self.anchor)
            || !is_length(self.longest_anchor)
        {
            return Err(ToolpathError::OutOfRange);
        }

        for layer in [0, 1] {
            for kind in [LineKind::OuterWall, LineKind::InnerWall, LineKind::Sparse, LineKind::Solid, LineKind::Top] {
                let flow = self.try_flow(kind, layer)?;

                if flow.scaled_spacing(self.scale) < LEAST_SPACING {
                    return Err(ToolpathError::LineTooNarrow);
                }

                if !is_usable(flow.width().into()) {
                    return Err(ToolpathError::OutOfRange);
                }
            }
        }

        if !(0.01..=100.0).contains(&self.bridges.ratio) {
            return Err(ToolpathError::OutOfRange);
        }

        for (is_thick, layer) in [(true, 1), (self.has_thick_bridges, 1), (self.has_thick_internal_bridges, 1)] {
            let flow = self.try_bridge_flow(is_thick, layer)?;

            if flow.scaled_spacing(self.scale) < LEAST_SPACING {
                return Err(ToolpathError::LineTooNarrow);
            }

            if !is_usable(flow.width().into()) || !is_usable(flow.height().into()) {
                return Err(ToolpathError::OutOfRange);
            }
        }

        Ok(())
    }

    fn try_flow(&self, kind: LineKind, layer: usize) -> Result<Flow, ToolpathError> {
        let widths = &self.widths;

        let usual = match kind {
            LineKind::OuterWall => widths.outer_wall,
            LineKind::InnerWall => widths.inner_wall,
            LineKind::Sparse => widths.sparse,
            LineKind::Solid => widths.solid,
            LineKind::Top => widths.top,
        };

        let width = widths.first_layer.filter(|_| self.is_on_bed(layer)).unwrap_or(usual);

        Flow::new(width as f32, self.height_of(layer) as f32)
    }

    /// The cross-section of a line. The settings were checked, so it always has one.
    pub(crate) fn flow(&self, kind: LineKind, layer: usize) -> Flow {
        self.try_flow(kind, layer).expect("the widths of the lines were checked")
    }

    fn try_bridge_flow(&self, is_thick: bool, layer: usize) -> Result<Flow, ToolpathError> {
        self.bridges.flow(self.nozzle_diameter, self.try_flow(LineKind::Solid, layer)?, is_thick)
    }

    /// The first layer lies on the bed and has none.
    fn bridge_flow(&self, is_thick: bool, layer: usize) -> Flow {
        self.try_bridge_flow(is_thick, layer.max(1)).expect("the lines of bridges were checked")
    }

    /// Of all layers but the first.
    fn usual_sparse_flow(&self) -> Flow {
        self.flow(LineKind::Sparse, 1)
    }

    fn bridge_pattern(&self) -> Pattern {
        match self.top_pattern {
            Pattern::Monotonic | Pattern::MonotonicLine => Pattern::Monotonic,
            _ => Pattern::Rectilinear,
        }
    }

    /// In whole units.
    pub(crate) fn spacing(&self, kind: LineKind, layer: usize) -> i64 {
        self.flow(kind, layer).scaled_spacing(self.scale)
    }

    /// How wide the outer walls of a layer are, in millimetres.
    pub fn outer_wall_width(&self, layer: usize) -> f64 {
        self.widths.first_layer.filter(|_| self.is_on_bed(layer)).unwrap_or(self.widths.outer_wall)
    }

    /// How high a layer is.
    pub(crate) fn height_of(&self, layer: usize) -> f64 {
        if self.is_on_bed(layer) { self.first_layer_height } else { self.layer_height }
    }

    fn is_on_bed(&self, layer: usize) -> bool {
        layer + self.raft_layers == 0
    }
}

/// Finds out how each part inside the walls is filled, for every layer from the lowest up.
///
/// `heights` and `surfaces` are those of the same layers, the latter from [`crabslicer_slicing::find_surfaces`], and
/// `walls` those from [`crate::make_walls`]. `is_cancelled` is asked now and then, possibly from several threads.
pub fn find_fill_areas(
    layers: &[Vec<Region>],
    heights: &LayerHeights,
    surfaces: &[Vec<Surface>],
    walls: &[LayerWalls],
    params: &InfillParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<FillArea>>, ToolpathError> {
    let only = [FillRegion { layers, surfaces, walls, params, speeds: LineSpeeds::default() }];

    Ok(find_region_fill_areas(&only, layers, heights, is_cancelled)?.pop().unwrap_or_default())
}

/// As [`find_fill_areas`], for each region of an object whose regions have settings of their own. `whole` is from
/// [`crate::unite_regions`].
pub fn find_region_fill_areas(
    regions: &[FillRegion],
    whole: &[Vec<Region>],
    heights: &LayerHeights,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Vec<FillArea>>>, ToolpathError> {
    for region in regions {
        region.params.check()?;

        if [heights.count(), region.layers.len(), region.surfaces.len(), region.walls.len()] != [whole.len(); 4] {
            return Err(ToolpathError::LayersDiffer);
        }
    }

    let Some(first) = regions.first() else {
        return Ok(Vec::new());
    };

    let go_on = || if is_cancelled() { Err(ToolpathError::Cancelled) } else { Ok(()) };
    let bottom_layers = first.params.bottom_layers as usize;
    let has_shells = if first.params.is_vase { whole.len().min(bottom_layers) } else { whole.len() };

    let exposed = for_each_layer(has_shells, |layer| {
        go_on()?;

        Ok(Exposed::new(layer, regions, &whole[layer])?)
    })?;

    let areas = for_each_layer(whole.len(), |layer| {
        let mut all = Vec::with_capacity(regions.len());

        for (index, region) in regions.iter().enumerate() {
            go_on()?;
            let params = region.params;
            let mut areas = inside_walls(&region.surfaces[layer], &region.walls[layer].infill, params)?;

            if layer < has_shells {
                add_shells(layer, &mut areas, &exposed, whole, heights, params)?;
            }

            go_on()?;
            let held = held_beside(layer, index, &areas, regions, whole)?;
            all.push(grow_exposed(layer, &areas, &held, params)?);
        }

        Ok(all)
    })?;

    let areas = over_sparse::add_bridges(areas, heights, regions, is_cancelled)?;

    Ok(by_region(areas, regions.len()))
}

/// The parts of other regions that bridges of one can lie on, if it has any.
fn held_beside(
    layer: usize,
    index: usize,
    areas: &[FillArea],
    regions: &[FillRegion],
    whole: &[Vec<Region>],
) -> Result<Vec<Polygon>, ToolpathError> {
    let has_bridge = areas.iter().any(|area| area.kind == FillKind::Bridge);

    let Some(below) = layer.checked_sub(1).filter(|_| has_bridge) else {
        return Ok(Vec::new());
    };

    let mut held = Vec::new();

    for (_, other) in regions.iter().enumerate().filter(|&(other, _)| other != index) {
        let own = other.surfaces[layer].iter().flat_map(|surface| surface.region.polygons());
        held.append(&mut clip(Operation::Intersection, own, polygons(&whole[below]), FillRule::NonZero)?);
    }

    Ok(held)
}
