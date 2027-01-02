// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TriangleMeshSlicer.cpp (slice_facet, slice_facet_at_zs,
// transform_mesh_vertices_for_slicing).

//! Cutting one triangle with horizontal planes.

use crabslicer_geometry::Point;
use crabslicer_mesh::{Transform, TriangleMesh};

use crate::SliceParams;

/// Where on the mesh a cut's end lies: on a vertex or on an edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MeshRef {
    pub vertex: Option<i32>,
    pub edge: Option<i32>,
}

impl MeshRef {
    pub fn vertex(id: u32) -> Self {
        Self { vertex: Some(id as i32), edge: None }
    }

    pub fn edge(id: i32) -> Self {
        Self { vertex: None, edge: Some(id) }
    }

    /// Whether both lie on the same edge, or both on the same vertex.
    pub fn meets(self, other: MeshRef) -> bool {
        (self.edge.is_some() && self.edge == other.edge) || (self.vertex.is_some() && self.vertex == other.vertex)
    }
}

/// The cut through one triangle, with the solid on its left.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Segment {
    pub a: Point,
    pub b: Point,
    pub a_ref: MeshRef,
    pub b_ref: MeshRef,
}

impl Segment {
    pub fn reversed(self) -> Self {
        Self { a: self.b, b: self.a, a_ref: self.b_ref, b_ref: self.a_ref }
    }
}

/// The mesh's vertices, transformed, with X and Y in units and Z left in millimetres.
pub(crate) fn scale_vertices(mesh: &TriangleMesh, params: &SliceParams, height_count: usize) -> Vec<[f32; 3]> {
    let mm_per_unit = params.scale.mm_per_unit();

    if params.transform == Transform::IDENTITY {
        // OrcaSlicer divides for a single plane and multiplies for several, which can differ in the last bit.
        if height_count <= 1 {
            let divisor = mm_per_unit as f32;

            return mesh.vertices.iter().map(|&[x, y, z]| [x / divisor, y / divisor, z]).collect();
        }

        let factor = (1.0 / mm_per_unit) as f32;

        return mesh.vertices.iter().map(|&[x, y, z]| [x * factor, y * factor, z]).collect();
    }

    let factor = 1.0 / mm_per_unit;
    let [row_x, row_y, row_z] = params.transform.0;

    let rows = [
        row_x.map(|value| (value * factor) as f32),
        row_y.map(|value| (value * factor) as f32),
        row_z.map(|value| value as f32),
    ];

    mesh.vertices.iter().map(|&[x, y, z]| rows.map(|row| row[0] * x + row[1] * y + row[2] * z + row[3])).collect()
}

/// Cuts a triangle at every height it reaches, adding each cut to its layer.
pub(crate) fn cut_at_heights(
    vertices: &[[f32; 3]],
    triangle: &[u32; 3],
    edge_ids: &[i32; 3],
    heights: &[f32],
    layers: &mut [Vec<Segment>],
) {
    let corners = triangle.map(|index| vertices[index as usize]);
    let min_z = corners[0][2].min(corners[1][2]).min(corners[2][2]);
    let max_z = corners[0][2].max(corners[1][2]).max(corners[2][2]);

    // A flat triangle adds nothing: the walls that meet it give the contour.
    if min_z == max_z {
        return;
    }

    let first = heights.partition_point(|&height| height < min_z);
    let end = heights.partition_point(|&height| height <= max_z);

    let lowest = lowest_corner(&corners);

    for layer in first..end {
        if let Some(segment) = cut(heights[layer], &corners, triangle, edge_ids, lowest) {
            layers[layer].push(segment);
        }
    }
}

/// The first one from the second on, if there are several.
pub(crate) fn lowest_corner(corners: &[[f32; 3]; 3]) -> usize {
    let min_z = corners[0][2].min(corners[1][2]).min(corners[2][2]);

    [1, 2].into_iter().find(|&corner| corners[corner][2] == min_z).unwrap_or(0)
}

pub(crate) fn to_point(corner: &[f32; 3]) -> Point {
    Point::new(corner[0] as i64, corner[1] as i64)
}

pub(crate) fn cut(
    height: f32,
    corners: &[[f32; 3]; 3],
    ids: &[u32; 3],
    edge_ids: &[i32; 3],
    lowest: usize,
) -> Option<Segment> {
    let mut ends: Vec2 = Vec2::default();

    // Starting from the lowest corner makes every cut run the same way round the solid.
    for step in 0..3 {
        let from = (lowest + step) % 3;
        let to = (from + 1) % 3;
        let (a, b) = (&corners[from], &corners[to]);

        if a[2] == height && b[2] == height {
            // The edge lies in the plane. It belongs to the layer only as the triangle's upper edge.
            let is_upper = corners.iter().any(|corner| corner[2] < height);

            return is_upper.then(|| Segment {
                a: to_point(b),
                b: to_point(a),
                a_ref: MeshRef::vertex(ids[to]),
                b_ref: MeshRef::vertex(ids[from]),
            });
        }

        if a[2] == height {
            ends.push_vertex(a, ids[from]);
        } else if b[2] == height {
            ends.push_vertex(b, ids[to]);
        } else if (a[2] < height) != (b[2] < height) {
            // Taking the edge from its lower-numbered end gives both its triangles the same point.
            let (a, a_id, b, b_id) =
                if ids[from] > ids[to] { (b, ids[to], a, ids[from]) } else { (a, ids[from], b, ids[to]) };

            let t = (height as f64 - b[2] as f64) / (a[2] as f64 - b[2] as f64);

            if t <= 0.0 {
                ends.push_vertex(a, a_id);
            } else if t >= 1.0 {
                ends.push_vertex(b, b_id);
            } else {
                let between = |axis: usize| {
                    let (a, b) = (a[axis] as f64, b[axis] as f64);

                    (b + (a - b) * t + 0.5).floor() as i64
                };

                ends.push((Point::new(between(0), between(1)), MeshRef::edge(edge_ids[from])));
            }
        }
    }

    match ends {
        Vec2 { items: [Some((b, b_ref)), Some((a, a_ref))], .. } => Some(Segment { a, b, a_ref, b_ref }),
        _ => None,
    }
}

/// The at most two points where a plane crosses a triangle.
#[derive(Default)]
struct Vec2 {
    items: [Option<(Point, MeshRef)>; 2],
    last_vertex: Option<u32>,
}

impl Vec2 {
    fn push(&mut self, item: (Point, MeshRef)) {
        if let Some(free) = self.items.iter_mut().find(|slot| slot.is_none()) {
            *free = Some(item);
        }
    }

    /// Both edges at a corner find it, so it is added once.
    fn push_vertex(&mut self, corner: &[f32; 3], id: u32) {
        if self.last_vertex == Some(id) {
            return;
        }

        self.last_vertex = Some(id);
        self.push((to_point(corner), MeshRef::vertex(id)));
    }
}
