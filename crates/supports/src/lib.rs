// SPDX-License-Identifier: AGPL-3.0-only

//! What holds up the parts of a model that have nothing below them, and rafts below all of it.
//!
//! [`find_support_areas`] gives the areas that supports cover on each of their layers, and [`draw_supports`] the lines
//! in them.

mod areas;
mod bridges;
mod contacts;
mod dropped;
mod interfaces;
mod lines;
mod overhangs;
mod params;
mod raster;
mod requests;
mod shapes;
mod smooth;
mod thinning;
mod trees;

use crabslicer_clipper::{ClipError, Corner, FillRule, Operation, clip, cut_paths, offset_polygons};
use crabslicer_geometry::{Bounds, Point, Polygon, Region};
use crabslicer_slicing::{LayerHeights, Surface};
use crabslicer_toolpaths::{FillArea, Infill, LayerWalls, ToolpathError};

pub use areas::{SupportAreas, find_support_areas};
pub use dropped::{BranchArea, BranchLayer, BranchPart};
pub use lines::{PrintedSupport, SupportLine, SupportPart, SupportPiece, draw_supports};
pub use params::{BrimRoom, InterfacePattern, RaftParams, SupportParams, Threshold, TreeKind, TreeParams};
pub use requests::{Request, Requests, WallPoint, Wish};
pub use shapes::{ShapeParams, ShapeStyle, SupportShapes};

/// Heights closer than this many millimetres are the same.
const EPSILON: f64 = 1e-4;

/// The same for lengths along a layer, in units.
const CLOSE: f32 = 100.0;

/// A model that is ready to be printed but for its supports. Each has an entry for every layer, lowest first.
#[derive(Clone, Copy, Debug)]
pub struct Model<'a> {
    pub heights: &'a LayerHeights,
    pub layers: &'a [Vec<Region>],
    pub surfaces: &'a [Vec<Surface>],
    pub walls: &'a [LayerWalls],
    pub areas: &'a [Vec<FillArea>],
    pub fills: &'a [Vec<Infill>],

    /// The outline of the bed, which trees stay on. With none, there is room everywhere.
    pub bed: &'a [Point],

    /// How wide and deep the model is around the origin, in units. Only trees that are not organic need it.
    pub size: [i64; 2],

    /// Where supports were asked for, or not wanted.
    pub requests: &'a Requests,
}

impl Model<'_> {
    fn check(&self, params: &SupportParams) -> Result<(), ToolpathError> {
        params.check()?;

        let counts = [self.layers.len(), self.surfaces.len(), self.walls.len(), self.areas.len(), self.fills.len()];

        if counts.iter().any(|&count| count != self.heights.count()) || !self.requests.are_for(self.layers.len()) {
            return Err(ToolpathError::LayersDiffer);
        }

        // It would hang above its raft, or be inside of it.
        if (self.heights.model_bottom() - params.model_bottom()).abs() > EPSILON {
            return Err(ToolpathError::OutOfRange);
        }

        Ok(())
    }

    fn top(&self, layer: usize) -> f64 {
        self.heights.top(layer)
    }

    fn height(&self, layer: usize) -> f64 {
        self.heights.height(layer)
    }

    /// Rounded in the same way as in OrcaSlicer, which keeps only the top and the height.
    fn bottom(&self, layer: usize) -> f64 {
        self.heights.bottom(layer)
    }
}

/// Areas of a support that are printed at one height. Heights are in millimetres.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupportLayer {
    pub top: f64,

    /// Where it may begin. What is printed of it is [`Self::height`] high, and the rest of it is a gap below that.
    pub bottom: f64,
    pub height: f64,

    /// Printed in the air, above the gap.
    pub is_bridge: bool,
    pub areas: Vec<Polygon>,

    /// What of the model it holds up, for a layer right below that.
    pub overhangs: Vec<Polygon>,
}

impl SupportLayer {
    pub fn printed_bottom(&self) -> f64 {
        self.top - self.height
    }
}

fn polygons(regions: &[Region]) -> Vec<Polygon> {
    regions.iter().flat_map(Region::polygons).cloned().collect()
}

fn unite(polygons: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    clip(Operation::Union, polygons, [], FillRule::NonZero)
}

fn subtract(subject: &[Polygon], other: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    clip(Operation::Difference, subject, other, FillRule::NonZero)
}

/// Moves the sides of `other` out a little first, so that sides that all but coincide leave no slivers.
fn subtract_safely(subject: &[Polygon], other: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    const SAFETY_OFFSET: f32 = 10.0;

    subtract(subject, &offset_polygons(other, SAFETY_OFFSET, Corner::default())?)
}

fn intersect(subject: &[Polygon], other: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    clip(Operation::Intersection, subject, other, FillRule::NonZero)
}

fn grow(polygons: &[Polygon], delta: f32) -> Result<Vec<Polygon>, ClipError> {
    offset_polygons(polygons, delta, Corner::Square)
}

/// Whether any of `some` shares a place with any of `others`.
fn do_overlap(some: &[Region], others: &[Region]) -> Result<bool, ClipError> {
    for region in some {
        for other in others {
            if overlaps(region, other)? {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

fn overlaps(region: &Region, other: &Region) -> Result<bool, ClipError> {
    let bounds = |region: &Region| Bounds::of_polygons([&region.outline]);

    let (Some(own), Some(others)) = (bounds(region), bounds(other)) else {
        return Ok(false);
    };

    if !own.overlaps(others) {
        return Ok(false);
    }

    if other.contains(region.outline.points[0]) {
        return Ok(true);
    }

    let closed = |polygon: &Polygon| polygon.points.iter().chain(polygon.points.first()).copied().collect();
    let sides: Vec<Vec<Point>> = other.polygons().map(closed).collect();

    Ok(!cut_paths(Operation::Intersection, sides.iter().map(Vec::as_slice), region.polygons())?.is_empty())
}

#[cfg(feature = "parallel")]
fn for_each<U: Send>(
    count: usize,
    make: impl Fn(usize) -> Result<U, ToolpathError> + Sync + Send,
) -> Result<Vec<U>, ToolpathError> {
    use rayon::prelude::*;

    (0..count).into_par_iter().map(make).collect()
}

#[cfg(not(feature = "parallel"))]
fn for_each<U>(count: usize, make: impl Fn(usize) -> Result<U, ToolpathError>) -> Result<Vec<U>, ToolpathError> {
    (0..count).map(make).collect()
}
