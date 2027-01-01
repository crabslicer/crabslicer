// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TriangleMeshSlicer.cpp (coplanar_edges).

//! Finds the edges that only divide a flat face into triangles.

use crabslicer_mesh::TriangleMesh;

use crate::SliceParams;

struct Plane {
    origin: [f64; 3],

    /// Of length one. `None` for a triangle without an area.
    normal: Option<[f64; 3]>,
}

impl Plane {
    fn of([a, b, c]: [[f64; 3]; 3]) -> Self {
        let (u, v) = (minus(b, a), minus(c, a));
        let normal = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let length = dot(normal, normal).sqrt();

        Self { origin: a, normal: (length > 0.0).then(|| normal.map(|part| part / length)) }
    }
}

fn minus(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// For each edge number, whether the two triangles there lie in one plane and look the same way. A contour needs no
/// point where it crosses such an edge.
pub(crate) fn flat_edges(mesh: &TriangleMesh, edge_ids: &[[i32; 3]], params: &SliceParams) -> Vec<bool> {
    let rows = params.transform.0;

    let vertices: Vec<[f64; 3]> = mesh
        .vertices
        .iter()
        .map(|vertex| {
            let [x, y, z] = vertex.map(f64::from);

            rows.map(|row| row[0] * x + row[1] * y + row[2] * z + row[3])
        })
        .collect();

    let corners = |face: usize| mesh.triangles[face].map(|vertex| vertices[vertex as usize]);
    let planes: Vec<Plane> = (0..mesh.triangles.len()).map(|face| Plane::of(corners(face))).collect();
    let count = edge_ids.iter().flatten().max().map_or(0, |&most| (most + 1) as usize);
    let tolerance = params.scale.mm_per_unit();

    let mut is_flat = vec![false; count];
    // The triangle that has the edge already, and the corner of it that is not on the edge.
    let mut first: Vec<Option<(usize, [f64; 3])>> = vec![None; count];

    for (face, ids) in edge_ids.iter().enumerate() {
        for (side, &id) in ids.iter().enumerate() {
            let id = id as usize;
            let opposite = corners(face)[(side + 2) % 3];

            let Some((other, other_opposite)) = first[id] else {
                first[id] = Some((face, opposite));
                continue;
            };

            let (a, b) = (&planes[other], &planes[face]);

            if let (Some(normal), Some(other_normal)) = (a.normal, b.normal) {
                is_flat[id] = dot(normal, other_normal) > 0.0
                    && dot(normal, minus(opposite, a.origin)).abs() <= tolerance
                    && dot(other_normal, minus(other_opposite, b.origin)).abs() <= tolerance;
            }
        }
    }

    is_flat
}
