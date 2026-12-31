// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: TriangleMeshSlicer.cpp (slice_mesh and what it calls).

//! Cuts a mesh with horizontal planes and joins the cuts into closed contours.

mod closest;
mod facet;
mod loops;

use std::fmt;

use orca_geometry::{Polygon, Scale};
use orca_mesh::{Transform, TriangleMesh, face_edge_ids};

use facet::Segment;

/// How the contours of a layer are treated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SlicingMode {
    /// Every contour as the mesh gives it: outlines counter-clockwise, holes clockwise.
    #[default]
    Regular,
    /// The same contours. A later stage fills them by the even-odd rule.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceError {
    Cancelled,
    /// The heights must be finite and may not go down.
    HeightsNotAscending,
    /// A triangle names a vertex the mesh does not have.
    NoSuchVertex,
}

impl fmt::Display for SliceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            SliceError::Cancelled => "slicing was cancelled",
            SliceError::HeightsNotAscending => "the layer heights must be finite and in ascending order",
            SliceError::NoSuchVertex => "a triangle names a vertex the mesh does not have",
        })
    }
}

impl std::error::Error for SliceError {}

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
    let is_ascending = heights.windows(2).all(|pair| pair[0] <= pair[1]);

    if !is_ascending || heights.iter().any(|height| !height.is_finite()) {
        return Err(SliceError::HeightsNotAscending);
    }

    if mesh.triangles.iter().flatten().any(|&vertex| vertex as usize >= mesh.vertices.len()) {
        return Err(SliceError::NoSuchVertex);
    }

    // 1. Cut every triangle at the heights it reaches.
    let edge_ids = face_edge_ids(mesh);
    let vertices = facet::scale_vertices(mesh, params, heights.len());
    let mut layers: Vec<Vec<Segment>> = vec![Vec::new(); heights.len()];

    for (index, (triangle, edges)) in mesh.triangles.iter().zip(&edge_ids).enumerate() {
        if index & 0xffff == 0 && is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        facet::cut_at_heights(&vertices, triangle, edges, heights, &mut layers);
    }

    // 2. Join each layer's cuts into contours.
    join_layers(layers, |layer, segments| {
        if is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        let mode = if layer < params.normal_below_layer { params.mode_below } else { params.mode };

        Ok(apply_mode(loops::make_loops(segments, params.scale), mode))
    })
}

type Layers = Result<Vec<Vec<Polygon>>, SliceError>;

#[cfg(feature = "parallel")]
fn join_layers<F>(layers: Vec<Vec<Segment>>, join: F) -> Layers
where
    F: Fn(usize, Vec<Segment>) -> Result<Vec<Polygon>, SliceError> + Sync,
{
    use rayon::prelude::*;

    layers.into_par_iter().enumerate().map(|(layer, segments)| join(layer, segments)).collect()
}

#[cfg(not(feature = "parallel"))]
fn join_layers<F>(layers: Vec<Vec<Segment>>, join: F) -> Layers
where
    F: Fn(usize, Vec<Segment>) -> Result<Vec<Polygon>, SliceError>,
{
    layers.into_iter().enumerate().map(|(layer, segments)| join(layer, segments)).collect()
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
