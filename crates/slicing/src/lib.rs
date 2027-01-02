// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TriangleMeshSlicer.cpp (slice_mesh, slice_mesh_ex and what they call).

//! Cuts a mesh with horizontal planes, joins the cuts into closed contours, and those into solid regions with holes.
//! Then finds which parts of each layer are a top or a bottom of the model.

mod closest;
mod facet;
mod flat;
mod heights;
mod loops;
mod parts;
mod regions;
mod slabs;
mod surfaces;

use std::fmt;

use crabslicer_clipper::ClipError;
use crabslicer_geometry::{Polygon, Scale};
use crabslicer_mesh::{Transform, TriangleMesh, face_edge_ids};

use facet::Segment;

pub use heights::LayerHeights;
pub use parts::{Arrangement, Part, PartKind};
pub use regions::{RegionParams, slice_regions};
pub use slabs::{Projection, UprightFace, project_up};
pub use surfaces::{
    ExpansionDirection, ExpansionLines, Surface, SurfaceKind, SurfaceParams, TopExpansion, find_surfaces,
    find_surfaces_among,
};

/// How the contours of a layer are treated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SlicingMode {
    /// Every contour as the mesh gives it: outlines counter-clockwise, holes clockwise.
    #[default]
    Regular,

    /// The same contours, but regions are filled by the even-odd rule.
    EvenOdd,

    /// Every contour counter-clockwise, which closes holes.
    Positive,

    /// Only the contour with the largest area, counter-clockwise. For vase mode.
    PositiveLargestContour,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SliceParams {
    pub scale: Scale,
    pub mode: SlicingMode,

    /// The layers below this one use `mode_below` instead; 0 for none.
    pub normal_below_layer: usize,
    pub mode_below: SlicingMode,

    /// Applied to the mesh before it is cut.
    pub transform: Transform,
}

impl SliceParams {
    fn mode_of(&self, layer: usize) -> SlicingMode {
        if layer < self.normal_below_layer { self.mode_below } else { self.mode }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceError {
    Cancelled,

    /// The heights must be finite and may not go down.
    HeightsNotAscending,

    /// A triangle names a vertex the mesh does not have.
    NoSuchVertex,

    /// The model reaches too far from the origin, or is not made of finite numbers.
    OutOfRange,

    /// The contours of a layer could not be united into regions.
    Unresolved,
}

/// The furthest a point may lie from the origin, in units: a kilometre at the standard scale. Well inside what whole
/// numbers can hold, so that distances between points cannot overflow.
const MAX_COORDINATE: f32 = 1e12;

impl fmt::Display for SliceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            SliceError::Cancelled => "slicing was cancelled",
            SliceError::HeightsNotAscending => "the layer heights must be finite and in ascending order",
            SliceError::NoSuchVertex => "a triangle names a vertex the mesh does not have",
            SliceError::OutOfRange => "the model is too large or too far from the origin",
            SliceError::Unresolved => "the contours of a layer could not be united",
        })
    }
}

impl std::error::Error for SliceError {}

impl From<ClipError> for SliceError {
    fn from(error: ClipError) -> Self {
        match error {
            ClipError::Failed => SliceError::Unresolved,
            ClipError::OutOfRange => SliceError::OutOfRange,
        }
    }
}

/// The contours of `mesh` at each of `heights` (millimetres, ascending).
///
/// A plane that exactly meets a flat face takes a face looking up as part of the layer and one looking down as not.
/// `is_cancelled` is asked now and then, possibly from several threads.
pub fn slice_mesh(
    mesh: &TriangleMesh,
    heights: &[f32],
    params: &SliceParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Polygon>>, SliceError> {
    // 1. Cut every triangle at the heights it reaches.
    let vertices = facet::scale_vertices(mesh, params, heights.len());
    check_mesh(mesh, heights, &vertices)?;

    let edge_ids = face_edge_ids(mesh);
    let is_flat = flat::flat_edges(mesh, &edge_ids, params);

    let mut layers: Vec<Vec<Segment>> = vec![Vec::new(); heights.len()];

    for (index, (triangle, edges)) in mesh.triangles.iter().zip(&edge_ids).enumerate() {
        if index & 0xffff == 0 && is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        facet::cut_at_heights(&vertices, triangle, edges, heights, &mut layers);
    }

    // 2. Join each layer's cuts into contours.
    map_layers(layers, |layer, segments| {
        if is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        Ok(apply_mode(loops::make_loops(segments, &is_flat, params.scale), params.mode_of(layer)))
    })
}

/// Looks whether a mesh, whose vertices are given scaled too, can be cut at all.
fn check_mesh(mesh: &TriangleMesh, heights: &[f32], vertices: &[[f32; 3]]) -> Result<(), SliceError> {
    let is_ascending = heights.windows(2).all(|pair| pair[0] <= pair[1]);

    if !is_ascending || heights.iter().any(|height| !height.is_finite()) {
        return Err(SliceError::HeightsNotAscending);
    }

    if mesh.triangles.iter().flatten().any(|&vertex| vertex as usize >= mesh.vertices.len()) {
        return Err(SliceError::NoSuchVertex);
    }

    if !vertices.iter().all(|[x, y, z]| x.abs() <= MAX_COORDINATE && y.abs() <= MAX_COORDINATE && z.is_finite()) {
        return Err(SliceError::OutOfRange);
    }

    Ok(())
}

#[cfg(feature = "parallel")]
fn map_layers<T, U, F>(layers: Vec<T>, map: F) -> Result<Vec<U>, SliceError>
where
    T: Send,
    U: Send,
    F: Fn(usize, T) -> Result<U, SliceError> + Sync,
{
    use rayon::prelude::*;

    layers.into_par_iter().enumerate().map(|(layer, value)| map(layer, value)).collect()
}

#[cfg(not(feature = "parallel"))]
fn map_layers<T, U, F>(layers: Vec<T>, map: F) -> Result<Vec<U>, SliceError>
where
    F: Fn(usize, T) -> Result<U, SliceError>,
{
    layers.into_iter().enumerate().map(|(layer, value)| map(layer, value)).collect()
}

fn apply_mode(mut polygons: Vec<Polygon>, mode: SlicingMode) -> Vec<Polygon> {
    match mode {
        SlicingMode::Regular | SlicingMode::EvenOdd => polygons,
        SlicingMode::Positive => {
            polygons.iter_mut().for_each(Polygon::make_counter_clockwise);

            polygons
        }
        SlicingMode::PositiveLargestContour => {
            let mut largest: Option<(f64, usize)> = None;

            for (index, polygon) in polygons.iter().enumerate() {
                let area = polygon.area();

                if area.abs() > largest.map_or(0.0, |(largest, _)| largest.abs()) {
                    largest = Some((area, index));
                }
            }

            let Some((area, index)) = largest else {
                return Vec::new();
            };

            let mut polygon = polygons.swap_remove(index);

            if area < 0.0 {
                polygon.points.reverse();
            }

            vec![polygon]
        }
    }
}
