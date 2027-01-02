// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TriangleMesh.cpp (create_edge_map, its_face_edge_ids).

//! Triangle meshes that share their vertices, read from STL and OBJ files or made in memory.

mod files;
mod paint;

pub use files::{ReadError, read_obj, read_stl};
pub use paint::{Brush, Color, Paint, PaintError, face_neighbors};

/// A mesh in millimetres. Triangles index into `vertices`, counter-clockwise seen from outside.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TriangleMesh {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

impl TriangleMesh {
    pub fn new(vertices: Vec<[f32; 3]>, triangles: Vec<[u32; 3]>) -> Self {
        Self { vertices, triangles }
    }
}

/// An affine transform, row by row: `[[m00, m01, m02, tx], …]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform(pub [[f64; 4]; 3]);

impl Transform {
    pub const IDENTITY: Transform = Transform([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

struct EdgeToFace {
    low: u32,
    high: u32,
    face: usize,
    corner: usize,

    /// Whether the triangle runs along the edge from its higher vertex to its lower.
    flipped: bool,
    connected: bool,
}

/// Numbers every edge of the mesh, for each triangle's three edges in turn. The two triangles that meet at an edge get
/// the same number; where more than two meet, they are paired, those running in opposite directions first.
pub fn face_edge_ids(mesh: &TriangleMesh) -> Vec<[i32; 3]> {
    let mut ids = vec![[-1; 3]; mesh.triangles.len()];
    let mut edges = Vec::with_capacity(mesh.triangles.len() * 3);

    // 1. List every triangle's edges, and bring equal ones together.
    for (face, triangle) in mesh.triangles.iter().enumerate() {
        for corner in 0..3 {
            let from = triangle[corner];
            let to = triangle[(corner + 1) % 3];

            edges.push(EdgeToFace {
                low: from.min(to),
                high: from.max(to),
                face,
                corner,
                flipped: from > to,
                connected: false,
            });
        }
    }

    edges.sort_by_key(|edge| (edge.low, edge.high));

    // 2. Pair them up.
    let mut next_id = 0;

    for i in 0..edges.len() {
        if edges[i].connected {
            continue;
        }

        let same_edge =
            edges[i + 1..].iter().take_while(|other| other.low == edges[i].low && other.high == edges[i].high).count();

        let candidates = i + 1..i + 1 + same_edge;

        let partner = candidates
            .clone()
            .find(|&j| !edges[j].connected && edges[j].flipped != edges[i].flipped)
            .or_else(|| candidates.clone().find(|&j| !edges[j].connected));

        ids[edges[i].face][edges[i].corner] = next_id;

        if let Some(j) = partner {
            ids[edges[j].face][edges[j].corner] = next_id;
            edges[j].connected = true;
        }

        next_id += 1;
    }

    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_share_an_edge_number() {
        let mesh = TriangleMesh::new(vec![[0.0; 3]; 4], vec![[0, 1, 2], [0, 2, 3]]);
        let ids = face_edge_ids(&mesh);

        assert_eq!(ids[0][2], ids[1][0]);

        let mut all: Vec<i32> = ids.concat();
        all.sort();
        all.dedup();

        assert_eq!(all, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_third_triangle_on_an_edge_gets_its_own_number() {
        let mesh = TriangleMesh::new(vec![[0.0; 3]; 5], vec![[0, 1, 2], [1, 0, 3], [0, 1, 4]]);
        let ids = face_edge_ids(&mesh);

        assert_eq!(ids[0][0], ids[1][0]);
        assert_ne!(ids[0][0], ids[2][0]);
    }
}
