// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Flow.cpp, ShortestPath.cpp and PerimeterGenerator.cpp.

//! Turns the solid regions of each layer into the lines a printer draws.

mod arachne;
mod bridges;
mod expansion;
mod flow;
mod infill;
mod order;
mod paths;
mod regions;
mod solid;
mod top;
mod travel;
mod walls;

use std::fmt;

use crabslicer_clipper::{ClipError, Corner, FillRule, Operation, clip_to_regions, offset_polygons};
use crabslicer_geometry::{Polygon, Region};

pub use arachne::VariableWidth;
pub use flow::{BridgeLines, Flow};
pub use infill::{
    FillStyle, Infill, InfillParams, LineSpeeds, LineWidths, Pattern, SupportFilling, SupportPattern, find_fill_areas,
    find_region_fill_areas, make_infill, make_region_infill,
};
pub use order::{order_by_distance, order_with_directions};
pub use paths::{order_outside_in, shorten};
pub use regions::{WallRegion, anchor_bridges, make_region_walls, unite_regions};
pub use solid::{FillArea, FillKind, FillRegion};
pub use travel::{order_round_trip, order_with_least_travel};
pub use walls::{
    Flows, LayerWalls, Length, LoopKind, OverhangReversal, WallDirection, WallKind, WallLoop, WallParams, WallPath,
    WallSequence, make_walls,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolpathError {
    Cancelled,

    /// The surfaces or the walls are not of the same layers.
    LayersDiffer,

    /// A line must be wider than its rounded sides are high.
    LineTooNarrow,

    /// A length is too large, negative, or not a number.
    OutOfRange,

    /// The outlines of a layer could not be cut or united.
    Unresolved,
}

impl fmt::Display for ToolpathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            ToolpathError::Cancelled => "making toolpaths was cancelled",
            ToolpathError::LayersDiffer => "the surfaces or the walls are of other layers",
            ToolpathError::LineTooNarrow => "a line is too narrow for its height",
            ToolpathError::OutOfRange => "a length is too large, negative or not a number",
            ToolpathError::Unresolved => "the outlines of a layer could not be united",
        })
    }
}

impl std::error::Error for ToolpathError {}

impl From<ClipError> for ToolpathError {
    fn from(error: ClipError) -> Self {
        match error {
            ClipError::Failed => ToolpathError::Unresolved,
            ClipError::OutOfRange => ToolpathError::OutOfRange,
        }
    }
}

/// Moves the clipping sides out a little, so that sides that all but coincide leave no slivers.
const SAFETY_OFFSET: f32 = 10.0;

fn polygons(regions: &[Region]) -> impl Iterator<Item = &Polygon> {
    regions.iter().flat_map(Region::polygons)
}

fn subtract<'a>(
    subject: impl IntoIterator<Item = &'a Polygon>,
    clip: impl IntoIterator<Item = &'a Polygon>,
) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Difference, subject, clip, FillRule::NonZero)
}

fn subtract_safely<'a>(
    subject: &[Region],
    clip: impl IntoIterator<Item = &'a Polygon>,
) -> Result<Vec<Region>, ClipError> {
    let clip = offset_polygons(clip, SAFETY_OFFSET, Corner::default())?;

    subtract(polygons(subject), &clip)
}

fn intersect(subject: &[Region], clip: &[Region]) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Intersection, polygons(subject), polygons(clip), FillRule::NonZero)
}

fn unite_both(a: &[Region], b: &[Region]) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Union, polygons(a).chain(polygons(b)), [], FillRule::NonZero)
}

#[cfg(feature = "parallel")]
fn for_each_layer<U: Send>(
    count: usize,
    make: impl Fn(usize) -> Result<U, ToolpathError> + Sync + Send,
) -> Result<Vec<U>, ToolpathError> {
    use rayon::prelude::*;

    (0..count).into_par_iter().map(make).collect()
}

#[cfg(not(feature = "parallel"))]
fn for_each_layer<U>(count: usize, make: impl Fn(usize) -> Result<U, ToolpathError>) -> Result<Vec<U>, ToolpathError> {
    (0..count).map(make).collect()
}
