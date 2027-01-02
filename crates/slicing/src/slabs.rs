// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TriangleMeshSlicer.cpp (slice_mesh_slabs and what it calls, for what looks down) and
// TriangleMesh.cpp (its_face_edge_ids).

//! Finds which part of each layer lies above some of a model's faces, such as those that are painted.

use crabslicer_geometry::{Point, Polygon};
use crabslicer_mesh::{TriangleMesh, face_neighbors};

use crate::facet::{MeshRef, Segment, cut, lowest_corner, scale_vertices, to_point};
use crate::{SliceError, SliceParams, check_mesh, loops, map_layers};

/// A face that stands upright, and so has nothing above it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UprightFace {
    /// In units along the layer, and in millimetres upwards.
    pub middle: [f32; 3],

    /// Which way it looks, in the same mix of lengths.
    pub normal: [f32; 3],
}

/// Faces of a model, as the layers see them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Projection {
    /// What of each layer lies right above the faces that look down. These may overlap.
    pub layers: Vec<Vec<Polygon>>,
    pub upright: Vec<UprightFace>,
}

#[derive(Clone, Copy, PartialEq)]
enum Facing {
    Up,
    Down,
    Upright,

    /// Two of its corners are the same.
    Nowhere,
}

/// How a cut lies in its triangle. The order matters where cuts are the same otherwise.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Across,

    /// Along the upper side of a triangle.
    Top,

    /// Along the lower side.
    Bottom,

    /// Between a triangle below and one above.
    Both,

    /// The side of a triangle between two planes.
    Side,
}

type Cut = (Segment, Kind);

/// Cuts at every height, and what lies between each height and the one below it.
struct Cuts {
    at: Vec<Vec<Cut>>,
    between: Vec<Vec<Cut>>,
}

/// Finds what of the layers, which are cut at `heights`, lies above the faces of `mesh`. These need not enclose
/// anything.
pub fn project_up(
    mesh: &TriangleMesh,
    heights: &[f32],
    params: &SliceParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Projection, SliceError> {
    // As for several heights, also if there is one.
    let vertices = scale_vertices(mesh, params, heights.len().max(2));
    check_mesh(mesh, heights, &vertices)?;

    // 1. See which way each face looks.
    let corners_of = |face: usize| mesh.triangles[face].map(|index| vertices[index as usize]);
    let is_mirrored = is_mirrored(params);
    let facing: Vec<_> = (0..mesh.triangles.len()).map(|face| facing(corners_of(face), is_mirrored)).collect();

    let upright = facing
        .iter()
        .enumerate()
        .filter(|&(_, &facing)| facing == Facing::Upright)
        .map(|(face, _)| upright_face(corners_of(face)))
        .collect();

    // 2. Cut those that look down.
    let neighbors = face_neighbors(mesh);
    let (edge_ids, edge_count) = edge_ids(mesh, &neighbors);

    let mut cuts = Cuts { at: vec![Vec::new(); heights.len()], between: vec![Vec::new(); heights.len()] };
    let looks_down = |face: usize| matches!(facing[face], Facing::Down | Facing::Nowhere);

    for face in (0..mesh.triangles.len()).filter(|&face| looks_down(face)) {
        if face & 0xffff == 0 && is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        let triangle = Triangle {
            corners: corners_of(face),
            ids: mesh.triangles[face],
            edge_ids: edge_ids[face],
            is_open: neighbors[face].map(|neighbor| !neighbor.is_some_and(looks_down)),
            edge_count,
        };

        triangle.cut(heights, &mut cuts);
    }

    // 3. Join the cuts above and below each layer with what is between them.
    for cuts in cuts.at.iter_mut().chain(&mut cuts.between) {
        cuts.sort_by_key(|(Segment { a, b, a_ref, b_ref }, kind)| {
            ((a_ref.edge, b_ref.edge), (a_ref.vertex, b_ref.vertex), (a.x, a.y), (b.x, b.y), *kind)
        });
    }

    let layers = map_layers((0..heights.len()).collect(), |_, layer| {
        if is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        let below = layer.checked_sub(1).map_or(&[][..], |below| &cuts.at[below]);
        let below = below.iter().filter(|(_, kind)| *kind != Kind::Top).map(|&(segment, _)| segment);
        let between = cuts.between[layer].iter().map(|&(segment, _)| segment);

        // Edges go through both planes, so those above get numbers of their own.
        let raised = |end: MeshRef| MeshRef { edge: end.edge.map(|edge| edge + edge_count), ..end };

        let above = cuts.at[layer].iter().filter(|(_, kind)| *kind != Kind::Bottom).map(|&(segment, _)| {
            let Segment { a, b, a_ref, b_ref } = segment.reversed();

            Segment { a, b, a_ref: raised(a_ref), b_ref: raised(b_ref) }
        });

        Ok(loops::make_closed_loops(&below.chain(between).chain(above).collect::<Vec<_>>()))
    })?;

    Ok(Projection { layers, upright })
}

fn is_mirrored(params: &SliceParams) -> bool {
    let [[a, b, c, _], [d, e, f, _], [g, h, i, _]] = params.transform.0;

    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g) < 0.0
}

fn facing(corners: [[f32; 3]; 3], is_mirrored: bool) -> Facing {
    let [a, b, c] = corners.map(|corner| to_point(&corner));
    let side = |from: Point, to: Point| [i128::from(to.x - from.x), i128::from(to.y - from.y)];
    let (ab, bc) = (side(a, b), side(b, c));
    let turn = (ab[0] * bc[1] - ab[1] * bc[0]) * if is_mirrored { -1 } else { 1 };
    let [a, b, c] = corners;

    match turn {
        1.. => Facing::Up,
        ..0 => Facing::Down,
        0 if a == b || a == c || b == c => Facing::Nowhere,
        0 => Facing::Upright,
    }
}

fn upright_face([a, b, c]: [[f32; 3]; 3]) -> UprightFace {
    let minus = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let (u, v) = (minus(b, a), minus(c, a));
    let normal = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let squared = normal[0] * normal[0] + (normal[1] * normal[1] + normal[2] * normal[2]);
    let length = if squared > 0.0 { squared.sqrt() } else { 1.0 };

    UprightFace {
        middle: std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.0),
        normal: normal.map(|part| part / length),
    }
}

/// A number for each side of each face, the same for two that are neighbors, and how many there are.
fn edge_ids(mesh: &TriangleMesh, neighbors: &[[Option<usize>; 3]]) -> (Vec<[i32; 3]>, i32) {
    let mut ids = vec![[-1; 3]; neighbors.len()];
    let mut count = 0;

    for (face, beside) in neighbors.iter().enumerate() {
        for side in 0..3 {
            // The first of two neighbors has given it a number already.
            if beside[side].is_some_and(|other| other < face) {
                continue;
            }

            ids[face][side] = count;

            if let Some(other) = beside[side] {
                let (from, to) = (mesh.triangles[face][side], mesh.triangles[face][(side + 1) % 3]);
                let corners = mesh.triangles[other];

                if let Some(side) = (0..3).find(|&side| corners[side] == to && corners[(side + 1) % 3] == from) {
                    ids[other][side] = count;
                }
            }

            count += 1;
        }
    }

    (ids, count)
}

struct Triangle {
    corners: [[f32; 3]; 3],
    ids: [u32; 3],
    edge_ids: [i32; 3],

    /// Whether nothing that looks the same way is beside it.
    is_open: [bool; 3],
    edge_count: i32,
}

impl Triangle {
    fn open_sides(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        (0..3).filter(|&side| self.is_open[side]).map(|side| (side, (side + 1) % 3))
    }

    fn side(&self, from: usize, to: usize) -> Segment {
        Segment {
            a: to_point(&self.corners[from]),
            b: to_point(&self.corners[to]),
            a_ref: MeshRef::vertex(self.ids[from]),
            b_ref: MeshRef::vertex(self.ids[to]),
        }
    }

    fn cut(&self, heights: &[f32], cuts: &mut Cuts) {
        let [a, b, c] = self.corners.map(|corner| corner[2]);
        let (min_z, max_z) = (a.min(b).min(c), a.max(b).max(c));
        let first = heights.partition_point(|&height| height < min_z);
        let end = first + heights[first..].partition_point(|&height| height <= max_z);

        if min_z == max_z && heights.get(first) == Some(&min_z) {
            // It lies in a plane, where a layer has what is below it. So it belongs to the next one.
            if let Some(cuts) = cuts.at.get_mut(first + 1) {
                cuts.extend(self.open_sides().map(|(from, to)| (self.side(from, to), Kind::Top)));
            }
        } else if first == end {
            // It is between two planes.
            if let Some(cuts) = cuts.between.get_mut(first) {
                cuts.extend(self.open_sides().map(|(from, to)| (self.side(to, from), Kind::Side)));
            }
        } else {
            self.cut_at(heights, first..end, cuts);
        }
    }

    fn cut_at(&self, heights: &[f32], layers: std::ops::Range<usize>, cuts: &mut Cuts) {
        let lowest = lowest_corner(&self.corners);
        let mut below = None;

        for layer in layers.clone() {
            let height = heights[layer];
            let found = cut(height, &self.corners, &self.ids, &self.edge_ids, lowest);

            if let Some((segment, kind)) = self.in_plane(height, found) {
                cuts.at[layer].push((segment.reversed(), kind));
            }

            let from = (layer > layers.start).then(|| heights[layer - 1]);

            self.add_sides(from, Some(height), [below, found], &mut cuts.between[layer]);
            below = found;
        }

        if let Some(cuts) = cuts.between.get_mut(layers.end) {
            self.add_sides(Some(heights[layers.end - 1]), None, [below, None], cuts);
        }
    }

    /// What a cut adds to its plane. A side in the plane is there for both of its triangles, and is added once.
    fn in_plane(&self, height: f32, found: Option<Segment>) -> Option<Cut> {
        let is_in = |corner: usize| self.corners[corner][2] == height;
        let Some((from, to)) = (0..3).map(|side| (side, (side + 1) % 3)).find(|&(from, to)| is_in(from) && is_in(to))
        else {
            return found.map(|segment| (segment, Kind::Across));
        };

        match found {
            Some(segment) if self.is_open[from] => Some((segment, Kind::Top)),
            Some(segment) => Some((segment, Kind::Both)),
            None if self.is_open[from] => Some((self.side(from, to), Kind::Bottom)),
            None => None,
        }
    }

    /// The parts of open sides between two planes, given the cuts of the triangle with both.
    fn add_sides(&self, from: Option<f32>, to: Option<f32>, found: [Option<Segment>; 2], cuts: &mut Vec<Cut>) {
        for (i, j) in self.open_sides() {
            let edge = self.edge_ids[i];
            let (zi, zj) = (self.corners[i][2], self.corners[j][2]);
            let rises = zj > zi;
            let (lower, upper) = if rises { (i, j) } else { (j, i) };

            let crossing = |segment: Option<Segment>| {
                let Segment { a, b, a_ref, b_ref } = segment?;

                if a_ref.edge == Some(edge) { Some(a) } else { (b_ref.edge == Some(edge)).then_some(b) }
            };

            let corner = |corner: usize| (to_point(&self.corners[corner]), MeshRef::vertex(self.ids[corner]));
            let raised = edge + self.edge_count;

            let ends = match found.map(crossing) {
                [Some(a), Some(b)] => Some(((a, MeshRef::edge(edge)), (b, MeshRef::edge(raised)))),
                [None, Some(b)] => Some((corner(lower), (b, MeshRef::edge(raised)))),
                [Some(a), None] => Some(((a, MeshRef::edge(edge)), corner(upper))),
                [None, None] => None,
            };

            if let Some(((a, a_ref), (b, b_ref))) = ends {
                let segment = Segment { a, b, a_ref, b_ref };

                cuts.push((if rises { segment.reversed() } else { segment }, Kind::Side));
                continue;
            }

            // All of it is between them, and not in one of them.
            let is_below = to.is_none_or(|to| zi < to || zj < to);
            let is_above = from.is_none_or(|from| zi > from || zj > from);

            if is_below && is_above {
                cuts.push((self.side(j, i), Kind::Side));
            }
        }
    }
}
