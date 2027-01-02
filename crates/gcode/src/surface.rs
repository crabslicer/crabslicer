// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode/SeamPlacer.cpp, TriangleSetSampling.cpp, AABBTreeIndirect.hpp.

//! Which places on a model are easy to see, and which are hidden by the rest of it.

use std::f32::consts::PI;

use crabslicer_geometry::{PointTree, math, partition};
use crabslicer_mesh::{Transform, TriangleMesh};

use crate::random::Random;
use crate::seam_paint::{is_mirrored, place_corners};
use crate::thinning::{SEED, face_normal, thinned};
use crate::vectors::{cross, dot, length_squared, minus, normalized};
use crate::{GcodeError, for_each_layer};

/// How many places on the surface are looked at.
const SAMPLES: usize = 30_000;

/// How many triangles are enough for that.
const TRIANGLES: usize = 16_000;

/// The square root of how many ways one looks from each place.
const LOOKS: usize = 5;

/// How far above the surface one starts to look, in millimetres.
const ABOVE: f32 = 0.01;

/// A part of a model.
#[derive(Clone, Copy, Debug)]
pub struct SurfacePart<'a> {
    pub mesh: &'a TriangleMesh,

    /// From the part to the model.
    pub transform: Transform,

    /// Whether it is taken out of the other ones.
    pub is_cut_out: bool,
}

/// The surface of a model, for seams to go where nobody sees them.
pub struct ModelSurface {
    samples: Vec<Sample>,
    tree: PointTree<f32, 3>,

    /// How far a sample may be away to count, in millimetres.
    reach: f32,
}

#[derive(Clone, Copy)]
struct Sample {
    place: [f32; 3],
    normal: [f32; 3],

    /// In how many ways the view is blocked.
    hidden: usize,
}

/// How much of a surface is seen from outside.
pub struct Visibility<'a> {
    surface: &'a ModelSurface,

    /// For each sample, 0 if it is hidden and 1 if it is in the open. More if it faces the front, where seams should go
    /// to the back.
    seen: Vec<f32>,
}

impl ModelSurface {
    /// `transform` is from the model to where it is sliced. A corner of a triangle that is not there is an error.
    pub fn new(
        parts: &[SurfacePart],
        transform: &Transform,
        is_cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, GcodeError> {
        let whole = |is_cut_out: bool| {
            let mut whole = TriangleMesh::default();

            for part in parts.iter().filter(|part| part.is_cut_out == is_cut_out) {
                add(&mut whole, moved(part.mesh, &part.transform)?);
            }

            thinned(&whole, TRIANGLES, is_cancelled)
        };

        let mut mesh = whole(false)?;
        let solid = mesh.triangles.len();
        add(&mut mesh, whole(true)?);

        let mesh = moved(&mesh, transform)?;
        let faces = mesh.triangles.iter().map(|face| face.map(|corner| mesh.vertices[corner as usize])).collect();

        Self::of_faces(faces, solid, is_cancelled)
    }

    /// The first `solid` ones are of the model, and the others are cut out of it.
    fn of_faces(
        faces: Vec<[[f32; 3]; 3]>,
        solid: usize,
        is_cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, GcodeError> {
        /// The number of samples that count for a place is more than this, nine times out of ten.
        const LEAST: f32 = 4.0;

        /// The logarithm of 0.9.
        const LOGARITHM: f32 = -0.105_360_545;

        let (places, area) = samples(&faces);
        let density = SAMPLES as f32 / area;
        let around = LEAST / (-LOGARITHM * density);
        let reach = (f64::from(around) / std::f64::consts::PI).sqrt() as f32;
        let looks = looks();
        let rays = Rays::new(faces);

        let look = |index: usize| {
            if index.is_multiple_of(64) && is_cancelled() {
                return Err(GcodeError::Cancelled);
            }

            let (place, normal, face) = places[index];
            let ways = looks.iter().map(|&way| turned(way, normal));

            let hidden = if solid == rays.faces.len() {
                ways.filter(|&way| rays.is_blocked(above(place, normal, ABOVE), way)).count()
            } else {
                // What is cut out is looked at from the inside.
                let side = if face >= solid { -1.0 } else { 1.0 };
                let from = above(place, normal, side * ABOVE);

                ways.filter(|way| rays.is_blocked_beside_cuts(from, way.map(|value| side * value), solid)).count()
            };

            Ok(Sample { place, normal, hidden })
        };

        let samples = for_each_layer(places.len(), look)?;
        let places: Vec<[f32; 3]> = samples.iter().map(|sample| sample.place).collect();

        Ok(Self { tree: PointTree::new(&places), samples, reach })
    }

    /// `prefers_back` has the front count as easier to see.
    pub fn visibility(&self, prefers_back: bool) -> Visibility<'_> {
        const STEP: f32 = 1.0 / (LOOKS * LOOKS) as f32;

        let seen = |sample: &Sample| {
            let front = (dot(sample.normal, [0.0, -1.0, 0.0]) + 1.2) * 0.5;
            let all = if prefers_back { 1.0 + front.clamp(0.0, 1.0) } else { 1.0 };

            (0..sample.hidden).fold(all, |left, _| left - STEP)
        };

        Visibility { surface: self, seen: self.samples.iter().map(seen).collect() }
    }
}

impl std::fmt::Debug for ModelSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("ModelSurface").field("samples", &self.samples.len()).field("reach", &self.reach).finish()
    }
}

impl Visibility<'_> {
    pub fn at(&self, place: [f32; 3]) -> f32 {
        let ModelSurface { samples, tree, reach } = self.surface;
        let nearby = tree.within(place, *reach);

        if nearby.is_empty() {
            return 1.0;
        }

        let (mut all, mut whole) = (0.0f32, 0.0f32);

        for index in nearby {
            let to = minus(place, samples[index].place);
            let weight = reach - dot(to, samples[index].normal).abs();
            let weight = weight + (reach - length_squared(to).sqrt());
            all += weight * self.seen[index];
            whole += weight;
        }

        all / whole
    }
}

fn above(place: [f32; 3], normal: [f32; 3], height: f32) -> [f64; 3] {
    std::array::from_fn(|axis| f64::from(place[axis] + normal[axis] * height))
}

fn moved(mesh: &TriangleMesh, transform: &Transform) -> Result<TriangleMesh, GcodeError> {
    let count = mesh.vertices.len();

    if mesh.triangles.iter().flatten().any(|&corner| corner as usize >= count) {
        return Err(GcodeError::OutOfRange);
    }

    let vertices: Vec<[f32; 3]> =
        mesh.vertices.iter().map(|&vertex| place_corners([vertex; 1], transform)[0]).collect();

    if vertices.iter().flatten().any(|value| !value.is_finite()) {
        return Err(GcodeError::OutOfRange);
    }

    let mut triangles = mesh.triangles.clone();

    // So that they are still counter-clockwise from outside.
    if is_mirrored(transform) {
        triangles.iter_mut().for_each(|corners| corners.swap(0, 1));
    }

    Ok(TriangleMesh { vertices, triangles })
}

fn add(whole: &mut TriangleMesh, part: TriangleMesh) {
    let first = whole.vertices.len() as u32;
    whole.vertices.extend(part.vertices);
    whole.triangles.extend(part.triangles.into_iter().map(|corners| corners.map(|corner| corner + first)));
}

/// A place, the way out of the part there, and the triangle that it is on.
type Spot = ([f32; 3], [f32; 3], usize);

/// Places all over the triangles, as many on each as it is large, and how large all are together. None if they have no
/// area.
fn samples(faces: &[[[f32; 3]; 3]]) -> (Vec<Spot>, f32) {
    let mut area = 0.0f32;

    // How large all are up to each.
    let sums: Vec<f32> = faces
        .iter()
        .map(|&[a, b, c]| {
            area += 0.5 * length_squared(cross(minus(b, a), minus(c, a))).sqrt();

            area
        })
        .collect();

    let has_area = area.is_finite() && area > 0.0;
    let mut random = Random::new(SEED);

    let places = (0..if has_area { SAMPLES } else { 0 }).map(|_| {
        let [at, u, v] = std::array::from_fn(|_| random.share());
        let at = at * f64::from(area);
        let after = sums.partition_point(|&sum| f64::from(sum) <= at).min(sums.len() - 1);

        // Of those without an area, the last one counts for all.
        let same = sums[after..].partition_point(|&sum| sum <= sums[after]);
        let face = after + same.max(1) - 1;
        let [a, b, c] = faces[face];
        let u = u.sqrt();
        let [of_a, of_b, of_c] = [1.0 - u, u * (1.0 - v), v * u].map(|share| share as f32);
        let place = std::array::from_fn(|axis| a[axis] * of_a + b[axis] * of_b + c[axis] * of_c);

        (place, normalized(cross(minus(b, a), minus(c, b))), face)
    });

    (places.collect(), area)
}

/// Ways to look, all over the half of a ball that is up.
fn looks() -> Vec<[f32; 3]> {
    let share = |index: usize| {
        let step = 1.0 / LOOKS as f32;

        (f64::from(index as f32 * step) + f64::from(step) / 2.0) as f32
    };

    (0..LOOKS * LOOKS)
        .map(|index| {
            let [x, y] = [index / LOOKS, index % LOOKS].map(share);
            let angle = 2.0 * PI * x;
            let out = 2.0 * (y - y * y).sqrt();

            [math::cosf(angle) * out, math::sinf(angle) * out, (1.0 - 2.0 * y).abs()]
        })
        .collect()
}

/// A way to look, with up as the way out of the part.
fn turned([x, y, z]: [f32; 3], normal: [f32; 3]) -> [f32; 3] {
    let up = normalized(normal);
    let beside = if up[0].abs() > 0.99 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
    let second = normalized(cross(up, beside));
    let first = cross(second, up);

    std::array::from_fn(|axis| x * first[axis] + y * second[axis] + z * up[axis])
}

/// Triangles in boxes, each of which is halved across its longest side. The halves of node `n` are `2n + 1` and `2n + 2`.
struct Rays {
    faces: Vec<[[f32; 3]; 3]>,
    normals: Vec<[f32; 3]>,
    nodes: Vec<Node>,
}

#[derive(Clone, Copy, Default)]
struct Node {
    min: [f32; 3],
    max: [f32; 3],

    /// If it is a single one.
    face: Option<usize>,
}

struct Ray {
    from: [f64; 3],
    way: [f64; 3],
    inverse: [f64; 3],
}

impl Ray {
    fn new(from: [f64; 3], way: [f32; 3]) -> Self {
        let way = way.map(f64::from);

        Self { from, way, inverse: way.map(|value| 1.0 / value) }
    }

    /// Whether it goes through a box no further than `limit` from where it starts.
    fn meets(&self, node: &Node, limit: f64) -> bool {
        let ends = |axis: usize| {
            let [low, high] = [node.min, node.max].map(|corner| f64::from(corner[axis]));
            let (near, far) = if self.inverse[axis] < 0.0 { (high, low) } else { (low, high) };

            [near, far].map(|end| (end - self.from[axis]) * self.inverse[axis])
        };

        // Written so that what is not a number lets it through, as in OrcaSlicer.
        let [mut first, mut last] = ends(0);

        for axis in [1, 2] {
            let [near, far] = ends(axis);

            if first > far || near > last {
                return false;
            }

            if near > first {
                first = near;
            }

            if far < last {
                last = far;
            }
        }

        first < limit && last > 0.0
    }

    /// How far it goes to a triangle.
    fn length_to(&self, face: &[[f32; 3]; 3]) -> Option<f64> {
        /// Smaller ones are as good as parallel.
        const PARALLEL: f64 = 0.000_001;

        let minus = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] { std::array::from_fn(|axis| a[axis] - b[axis]) };
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

        let cross = |a: [f64; 3], b: [f64; 3]| {
            [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
        };

        let [a, b, c] = face.map(|corner| corner.map(f64::from));
        let (ab, ac) = (minus(b, a), minus(c, a));
        let across = cross(self.way, ac);
        let whole = dot(ab, across);

        if !(whole > PARALLEL || whole < -PARALLEL) {
            return None;
        }

        // Of either sign.
        let is_outside = |share: f64, whole: f64| {
            if whole > 0.0 { share < 0.0 || share > whole } else { share > 0.0 || share < whole }
        };

        let to = minus(self.from, a);
        let u = dot(to, across);

        if is_outside(u, whole) {
            return None;
        }

        let along = cross(to, ab);
        let v = dot(self.way, along);
        let is_past = if whole > 0.0 { v < 0.0 || u + v > whole } else { v > 0.0 || u + v < whole };

        if is_past {
            return None;
        }

        Some(dot(ac, along) * (1.0 / whole)).filter(|&length| length > 0.0)
    }
}

impl Rays {
    fn new(faces: Vec<[[f32; 3]; 3]>) -> Self {
        const THIRD: f32 = (1.0 / 3.0) as f32;

        let middle = |&[a, b, c]: &[[f32; 3]; 3]| std::array::from_fn(|axis| THIRD * (a[axis] + b[axis] + c[axis]));
        let middles: Vec<[f32; 3]> = faces.iter().map(middle).collect();
        let mut order: Vec<usize> = (0..faces.len()).collect();
        let count = if faces.is_empty() { 0 } else { 2 * faces.len().next_power_of_two() - 1 };
        let normals = faces.iter().map(|&face| face_normal(face)).collect();
        let mut rays = Self { faces, normals, nodes: vec![Node::default(); count] };

        if count > 0 {
            rays.build(&middles, &mut order, 0);
        }

        rays
    }

    fn build(&mut self, middles: &[[f32; 3]], part: &mut [usize], node: usize) {
        let corners = part.iter().flat_map(|&face| self.faces[face]);

        let (min, max) = corners.fold(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]), |(min, max), corner| {
            (
                std::array::from_fn(|axis| min[axis].min(corner[axis])),
                std::array::from_fn(|axis| max[axis].max(corner[axis])),
            )
        });

        if let [face] = part {
            self.nodes[node] = Node { min, max, face: Some(*face) };

            return;
        }

        self.nodes[node] = Node { min, max, face: None };
        let size = minus(max, min);
        let longest = (1..3).fold(0, |longest, axis| if size[axis] > size[longest] { axis } else { longest });
        let middle = (part.len() - 1) / 2;
        partition(middles, part, longest, middle);

        let (low, high) = part.split_at_mut(middle + 1);
        self.build(middles, low, 2 * node + 1);
        self.build(middles, high, 2 * node + 2);
    }

    /// Whether the first thing on the way is the outside of the part.
    fn is_blocked(&self, from: [f64; 3], way: [f32; 3]) -> bool {
        if self.nodes.is_empty() {
            return false;
        }

        let first = self.first(&Ray::new(from, way), 0, f64::INFINITY);

        first.is_some_and(|(face, _)| dot(self.normals[face], way) <= 0.0)
    }

    /// The closest triangle, and how far it is.
    fn first(&self, ray: &Ray, node: usize, limit: f64) -> Option<(usize, f32)> {
        let Node { face, .. } = self.nodes[node];

        if !ray.meets(&self.nodes[node], limit) {
            return None;
        }

        if let Some(face) = face {
            return ray.length_to(&self.faces[face]).map(|length| (face, length as f32));
        }

        let is_closer = |limit: f64| move |&(_, length): &(usize, f32)| f64::from(length) < limit;
        let low = self.first(ray, 2 * node + 1, limit).filter(is_closer(limit));
        let limit = low.map_or(limit, |(_, length)| length.into());

        self.first(ray, 2 * node + 2, limit).filter(is_closer(limit)).or(low)
    }

    /// Whether a part is on the way, where some are cut out. It is looked at from the far end, which is outside of all.
    fn is_blocked_beside_cuts(&self, from: [f64; 3], way: [f32; 3], solid: usize) -> bool {
        if self.nodes.is_empty() {
            return false;
        }

        let ray = Ray::new(from, way);
        let mut waiting = vec![0];
        let mut depth = 0;
        let mut has_any = false;

        while let Some(node) = waiting.pop() {
            if !ray.meets(&self.nodes[node], f64::INFINITY) {
                continue;
            }

            let Some(face) = self.nodes[node].face else {
                waiting.extend([2 * node + 1, 2 * node + 2]);
                continue;
            };

            if ray.length_to(&self.faces[face]).is_some() {
                let along = dot(self.normals[face], way);
                let side = i32::from(along > 0.0) - i32::from(along < 0.0);
                depth += if face < solid { side } else { -side };
                has_any = true;
            }
        }

        has_any && depth == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seam_paint::tests::cube;

    fn part(mesh: &TriangleMesh, shift: f64, is_cut_out: bool) -> SurfacePart<'_> {
        let mut transform = Transform::IDENTITY;
        transform.0[0][3] = shift;

        SurfacePart { mesh, transform, is_cut_out }
    }

    fn surface(parts: &[SurfacePart]) -> ModelSurface {
        ModelSurface::new(parts, &Transform::IDENTITY, &|| false).unwrap()
    }

    #[test]
    fn all_of_a_cube_is_seen() {
        let cube = cube(20.0);
        let surface = surface(&[part(&cube, 0.0, false)]);

        assert_eq!(surface.visibility(false).at([10.0, 0.0, 10.0]), 1.0);
        // Nothing is there.
        assert_eq!(surface.visibility(false).at([90.0, 0.0, 10.0]), 1.0);
        // The front is seen more than the back.
        assert_eq!(surface.visibility(true).at([10.0, 0.0, 10.0]), 2.0);
        assert!((surface.visibility(true).at([10.0, 20.0, 10.0]) - 1.1).abs() < 1e-3);
    }

    #[test]
    fn a_narrow_gap_is_hidden() {
        let cube = cube(20.0);
        let surface = surface(&[part(&cube, 0.0, false), part(&cube, 21.0, false)]);
        let visibility = surface.visibility(false);

        assert!(visibility.at([20.0, 10.0, 10.0]) < 0.2);
        assert_eq!(visibility.at([0.0, 10.0, 10.0]), 1.0);
    }

    #[test]
    fn what_is_cut_out_leaves_a_hidden_place() {
        let cube = cube(20.0);
        let mut slot = cube.clone();
        // Through all of it from front to back, and 1 mm wide.
        slot.vertices.iter_mut().for_each(|[x, y, z]| {
            *x = 9.5 + *x / 20.0;
            *y = 2.0 * *y - 10.0;
            *z += 5.0;
        });

        let whole = surface(&[part(&cube, 0.0, false)]);
        let cut = surface(&[part(&cube, 0.0, false), part(&slot, 0.0, true)]);

        assert_eq!(whole.visibility(false).at([0.0, 10.0, 12.0]), 1.0);
        assert!(cut.visibility(false).at([9.5, 10.0, 12.0]) < 0.4);
        assert!(cut.visibility(false).at([0.0, 10.0, 12.0]) > 0.9);
    }

    #[test]
    fn a_mirrored_model_is_seen_from_outside() {
        let cube = cube(20.0);
        let mirror = Transform([[-1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);
        let surface = ModelSurface::new(&[part(&cube, 0.0, false)], &mirror, &|| false).unwrap();

        assert_eq!(surface.visibility(false).at([-10.0, 0.0, 10.0]), 1.0);
    }

    #[test]
    fn bad_models_do_no_harm() {
        let flat = TriangleMesh::new(vec![[1.0; 3]; 3], vec![[0, 1, 2]]);
        let broken = TriangleMesh { vertices: vec![[0.0; 3]; 2], triangles: vec![[0, 1, 2]] };
        let endless = TriangleMesh::new(vec![[0.0; 3], [f32::NAN; 3], [1.0; 3]], vec![[0, 1, 2]]);

        let of = |mesh: &TriangleMesh| ModelSurface::new(&[part(mesh, 0.0, false)], &Transform::IDENTITY, &|| false);

        assert_eq!(of(&TriangleMesh::default()).unwrap().visibility(false).at([0.0; 3]), 1.0);
        assert_eq!(of(&flat).unwrap().visibility(false).at([1.0; 3]), 1.0);
        assert_eq!(of(&broken).unwrap_err(), GcodeError::OutOfRange);
        assert_eq!(of(&endless).unwrap_err(), GcodeError::OutOfRange);

        let cancelled = ModelSurface::new(&[part(&cube(20.0), 0.0, false)], &Transform::IDENTITY, &|| true);

        assert_eq!(cancelled.unwrap_err(), GcodeError::Cancelled);
    }
}
