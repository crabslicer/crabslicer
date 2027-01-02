// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ShortEdgeCollapse.cpp, NormalUtils.cpp.

//! Takes triangles out of a mesh that has more than are needed to see what it looks like.

use std::collections::HashMap;

use crabslicer_mesh::{TriangleMesh, face_neighbors};

use crate::GcodeError;
use crate::random::Random;
use crate::vectors::{cross, dot, length_squared, minus, normalized};

/// So that the same mesh always gives the same one.
pub const SEED: u64 = 27_644_437;

/// Pulls the ends of short edges together until at most about `most` triangles are left. Triangles without an area are
/// left out, and so are corners that no triangle has.
pub fn thinned(
    mesh: &TriangleMesh,
    most: usize,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<TriangleMesh, GcodeError> {
    let mut merged = Merged((0..mesh.vertices.len()).collect());
    let mut faces: Vec<usize> = (0..mesh.triangles.len()).collect();

    if faces.len() > most {
        pull_together(mesh, most, &mut merged, &mut faces, is_cancelled)?;
    }

    let mut numbers = HashMap::new();
    let mut vertices = Vec::new();
    let mut triangles = Vec::with_capacity(faces.len());

    for face in faces {
        let [a, b, c] = mesh.triangles[face].map(|corner| merged.find(corner as usize));

        if a == b || b == c || c == a {
            continue;
        }

        triangles.push([a, b, c].map(|corner| {
            *numbers.entry(corner).or_insert_with(|| {
                vertices.push(mesh.vertices[corner]);

                vertices.len() as u32 - 1
            })
        }));
    }

    Ok(TriangleMesh { vertices, triangles })
}

/// For each corner, the one that it was pulled to, or itself.
struct Merged(Vec<usize>);

impl Merged {
    fn find(&mut self, corner: usize) -> usize {
        let mut last = corner;

        while self.0[last] != last {
            last = self.0[last];
        }

        let mut index = corner;

        while self.0[index] != last {
            index = std::mem::replace(&mut self.0[index], last);
        }

        last
    }
}

fn pull_together(
    mesh: &TriangleMesh,
    most: usize,
    merged: &mut Merged,
    faces: &mut Vec<usize>,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), GcodeError> {
    let flat = flatness(mesh);
    let mut neighbors = face_neighbors(mesh);
    let mut is_gone = vec![false; mesh.triangles.len()];
    let mut random = Random::new(SEED);

    // Which share of the triangles went in the last round, and how long an edge may be, in millimetres.
    let mut share = 1.0f32;
    let mut reach = 0.2f32;

    while faces.len() > most {
        if is_cancelled() {
            return Err(GcodeError::Cancelled);
        }

        reach = (f64::from(reach) * (2.0 - f64::from(share))) as f32;
        random.shuffle(faces);
        let mut left = (faces.len() - most) as i64;

        for &face in faces.iter() {
            if is_gone[face] {
                continue;
            }

            for side in 0..3 {
                let corners = mesh.triangles[face];
                let [mut kept, mut lost] = [side, (side + 1) % 3].map(|corner| merged.find(corners[corner] as usize));

                if length_squared(minus(mesh.vertices[kept], mesh.vertices[lost])) > reach * reach {
                    continue;
                }

                // The sharper corner stays.
                if flat[lost] < flat[kept] {
                    std::mem::swap(&mut kept, &mut lost);
                }

                merged.0[lost] = merged.0[kept];

                let beside = neighbors[face][side];
                remove(Some(face), beside, &mut neighbors, &mut is_gone);
                remove(beside, Some(face), &mut neighbors, &mut is_gone);
                left -= 2;

                break;
            }

            if left <= 0 {
                break;
            }
        }

        let before = faces.len();
        faces.retain(|&face| !is_gone[face]);
        share = (before - faces.len()) as f32 / before as f32;
    }

    Ok(())
}

/// Takes out a triangle and the one `beside` it, so that those around them have each other as neighbors. OrcaSlicer
/// forgets the first triangle there, which has the number 0.
fn remove(face: Option<usize>, beside: Option<usize>, neighbors: &mut [[Option<usize>; 3]], is_gone: &mut [bool]) {
    let Some(face) = face else {
        return;
    };

    is_gone[face] = true;
    let [a, b, c] = neighbors[face];
    let first = if a != beside { a } else { b };
    let second = if c != beside { c } else { b };

    for (one, other) in [(first, second), (second, first)] {
        if let Some(one) = one.filter(|&one| one > 0)
            && let Some(side) = neighbors[one].iter_mut().find(|side| **side == Some(face))
        {
            *side = other;
        }
    }
}

/// For each corner, how flat the surface is around it: 1 if it is even, and less the sharper it is.
fn flatness(mesh: &TriangleMesh) -> Vec<f32> {
    let corners_of = |triangle: &[u32; 3]| triangle.map(|corner| mesh.vertices[corner as usize]);
    let mut sums = vec![([0.0f32; 3], 0.0f32); mesh.vertices.len()];

    for triangle in &mesh.triangles {
        let [a, b, c] = corners_of(triangle);
        let normal = normalized(cross(minus(b, a), minus(c, a)));
        let [ab, bc, ca] = [minus(a, b), minus(b, c), minus(c, a)].map(|side| length_squared(side).sqrt());

        for (&corner, weight) in triangle.iter().zip([ab * ca, ab * bc, bc * ca]) {
            let (sum, whole) = &mut sums[corner as usize];
            *sum = std::array::from_fn(|axis| sum[axis] + normal[axis] * weight);
            *whole += weight;
        }
    }

    let normals: Vec<[f32; 3]> = sums.into_iter().map(|(sum, whole)| sum.map(|value| value / whole)).collect();
    let mut flat = vec![1.0f32; mesh.vertices.len()];

    for triangle in &mesh.triangles {
        let normal = face_normal(corners_of(triangle));

        for &corner in triangle {
            let corner = corner as usize;
            let own = dot(normal, normals[corner]);

            if own < flat[corner] {
                flat[corner] = own;
            }
        }
    }

    flat
}

/// Out of the part, one millimetre long.
pub fn face_normal([a, b, c]: [[f32; 3]; 3]) -> [f32; 3] {
    // The second time can change the last digit.
    normalized(normalized(cross(minus(b, a), minus(c, b))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat square of 20 mm in `count` by `count` squares.
    fn sheet(count: u32) -> TriangleMesh {
        let step = 20.0 / count as f32;
        let places = (0..=count).flat_map(|y| (0..=count).map(move |x| [x as f32 * step, y as f32 * step, 0.0]));
        let corner = |x: u32, y: u32| y * (count + 1) + x;

        let squares = (0..count).flat_map(|y| (0..count).map(move |x| [x, y])).flat_map(|[x, y]| {
            let [a, b, c, d] = [corner(x, y), corner(x + 1, y), corner(x + 1, y + 1), corner(x, y + 1)];

            [[a, b, c], [a, c, d]]
        });

        TriangleMesh::new(places.collect(), squares.collect())
    }

    #[test]
    fn few_triangles_stay_as_they_are() {
        let mut mesh = sheet(2);
        mesh.triangles.push([3, 3, 4]);
        mesh.vertices.push([9.0; 3]);
        let found = thinned(&mesh, 100, &|| false).unwrap();

        assert_eq!((found.vertices.len(), found.triangles.len()), (9, 8));
    }

    #[test]
    fn many_become_few() {
        let mesh = sheet(60);
        let found = thinned(&mesh, 1000, &|| false).unwrap();

        assert!((500..=1000).contains(&found.triangles.len()), "{}", found.triangles.len());
        assert!(found.triangles.iter().flatten().all(|&corner| (corner as usize) < found.vertices.len()));
        assert!(matches!(thinned(&mesh, 1000, &|| true), Err(GcodeError::Cancelled)));
    }
}
