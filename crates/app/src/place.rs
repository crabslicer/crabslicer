// SPDX-License-Identifier: AGPL-3.0-only

//! How the model stands on the bed, and what of it is under the pointer.

use crabslicer_mesh::TriangleMesh;
use crabslicer_view::glam::{EulerRot, Mat3, Quat, Vec3};

/// How far apart two places in a plane may be, in millimetres, as files round their numbers.
const FLATNESS: f32 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// In percent of the size in the file.
    pub scale: f32,

    /// In degrees around the x, y and z axis, in that order. The axes are the bed's.
    pub turn: [f32; 3],

    /// Of the model's middle from the bed's, in millimetres.
    pub at: [f32; 2],

    /// How high its middle is above the bed, in millimetres. Without, it stands on the bed.
    pub middle: Option<f32>,
}

impl Default for Placement {
    fn default() -> Self {
        Self { scale: 100.0, turn: [0.0; 3], at: [0.0; 2], middle: None }
    }
}

impl Placement {
    pub fn rotation(&self) -> Mat3 {
        let [x, y, z] = self.turn.map(f32::to_radians);
        let exact = |value: f32| if value.abs() < 1e-6 { 0.0 } else { value };
        let columns = Mat3::from_euler(EulerRot::ZYX, z, y, x).to_cols_array().map(exact);

        Mat3::from_cols_array(&columns)
    }

    /// Turned further around an axis of the bed.
    pub fn turned(self, axis: usize, degrees: f32) -> Self {
        self.with_rotation(Mat3::from_axis_angle(Vec3::AXES[axis], degrees.to_radians()) * self.rotation())
    }

    /// Turned so that what now faces this way is down, and on the bed.
    pub fn laid_on(self, normal: Vec3) -> Self {
        let turn = Mat3::from_quat(Quat::from_rotation_arc(normal.normalize(), Vec3::NEG_Z));

        Self { middle: None, ..self }.with_rotation(turn * self.rotation())
    }

    /// As much of the model stays below the bed as before, for its size.
    pub fn scaled(self, scale: f32) -> Self {
        Self { scale, middle: self.middle.map(|middle| middle * scale / self.scale), ..self }
    }

    /// With the lowest place of a model of this height so far above the bed, or below it if that is negative.
    pub fn lifted(self, height: f32, lift: f32) -> Self {
        /// In millimetres. Less is from rounding.
        const LEAST: f32 = 0.001;

        Self { middle: (lift.abs() >= LEAST).then_some(lift + height / 2.0), ..self }
    }

    pub fn with_rotation(self, rotation: Mat3) -> Self {
        let (z, y, x) = rotation.to_euler(EulerRot::ZYX);

        // A quarter turn stays exactly that, and zero has no sign.
        let exact =
            |degrees: f32| if (degrees - degrees.round()).abs() < 1e-3 { degrees.round() + 0.0 } else { degrees };

        Self { turn: [x, y, z].map(|angle| exact(angle.to_degrees())), ..self }
    }
}

/// What a ray meets first: the number of a triangle, and where.
pub fn pick(mesh: &TriangleMesh, origin: Vec3, direction: Vec3) -> Option<(usize, Vec3)> {
    let mut nearest = f32::INFINITY;
    let mut found = None;

    for triangle in 0..mesh.triangles.len() {
        let [a, b, c] = corners(mesh, triangle);
        let (ab, ac) = (b - a, c - a);
        let across = direction.cross(ac);
        let size = ab.dot(across);

        if size == 0.0 {
            continue;
        }

        let from_a = origin - a;
        let u = from_a.dot(across) / size;
        let around = from_a.cross(ab);
        let v = direction.dot(around) / size;
        let distance = ac.dot(around) / size;

        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && distance > 0.0 && distance < nearest {
            nearest = distance;
            found = Some(triangle);
        }
    }

    found.map(|triangle| (triangle, origin + direction * nearest))
}

/// A flat side that the model can lie on.
pub struct Face {
    /// Out of the model.
    pub normal: Vec3,

    /// The numbers of all triangles in it.
    pub triangles: Vec<usize>,
}

/// The side with this triangle, as seen in this direction. None when something sticks out further, so that the model
/// would not lie on it.
pub fn face(mesh: &TriangleMesh, triangle: usize, direction: Vec3) -> Option<Face> {
    let [a, b, c] = corners(mesh, triangle);
    let normal = (b - a).cross(c - a).try_normalize()?;
    let normal = if normal.dot(direction) > 0.0 { -normal } else { normal };
    let height = |place: Vec3| normal.dot(place - a);
    let is_in_face = |triangle: &usize| corners(mesh, *triangle).into_iter().all(|corner| height(corner) > -FLATNESS);
    let triangles: Vec<usize> = (0..mesh.triangles.len()).filter(is_in_face).collect();

    let sticks_out = mesh.triangles.iter().flatten().any(|&corner| {
        let corner = Vec3::from(mesh.vertices[corner as usize]);

        height(corner) > FLATNESS
    });

    (!sticks_out).then_some(Face { normal, triangles })
}

pub fn corners(mesh: &TriangleMesh, triangle: usize) -> [Vec3; 3] {
    mesh.triangles[triangle].map(|corner| mesh.vertices[corner as usize].into())
}

#[cfg(test)]
mod tests {
    use crate::job::Model;

    use super::*;

    /// 10 by 20 by 30 mm.
    fn block() -> Model {
        let mut mesh = Model::read("a.obj", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap();
        let vertices = mesh.mesh.vertices.iter().map(|[x, y, z]| [x / 2.0, *y, z * 1.5]).collect();
        mesh.mesh = TriangleMesh::new(vertices, mesh.mesh.triangles.clone()).into();
        mesh.size = [10.0, 20.0, 30.0];

        mesh
    }

    fn sizes(model: &Model) -> [f32; 3] {
        model.size.map(|length| (length * 1000.0).round() / 1000.0)
    }

    #[test]
    fn a_turned_model_stands_on_the_bed() {
        let usual = Placement::default();

        for (axis, expected) in [(0, [10.0, 30.0, 20.0]), (1, [30.0, 20.0, 10.0]), (2, [20.0, 10.0, 30.0])] {
            let model = block().placed(&usual.turned(axis, 90.0));

            assert_eq!(model.size, expected);
            assert_eq!(model.mesh.vertices.iter().map(|vertex| vertex[2]).fold(f32::MAX, f32::min), 0.0);
        }

        assert_eq!(block().placed(&Placement { scale: 200.0, ..usual }).size, [20.0, 40.0, 60.0]);
        assert_eq!(usual.turned(1, 90.0).turned(2, 90.0).turned(2, -90.0).turned(1, -90.0), usual);
        assert!(usual.turned(2, 25.0).turn.iter().all(|angle| angle.is_sign_positive()));
    }

    #[test]
    fn turns_follow_the_axes_of_the_bed() {
        // The top goes to the front, and from there to the right.
        let placement = Placement::default().turned(0, 90.0).turned(2, 90.0);

        assert!((placement.rotation() * Vec3::Z).abs_diff_eq(Vec3::X, 1e-5));
    }

    #[test]
    fn finds_what_is_under_the_pointer() {
        let block = block();
        let (_, place) = pick(&block.mesh, Vec3::new(1.0, 2.0, 100.0), Vec3::NEG_Z).unwrap();

        assert!(place.abs_diff_eq(Vec3::new(1.0, 2.0, 30.0), 1e-3));
        assert!(pick(&block.mesh, Vec3::new(6.0, 2.0, 100.0), Vec3::NEG_Z).is_none());
        // Behind the pointer.
        assert!(pick(&block.mesh, Vec3::new(1.0, 2.0, 100.0), Vec3::Z).is_none());
    }

    #[test]
    fn a_model_is_laid_on_the_face_that_was_picked() {
        let tilted = Placement { turn: [20.0, -35.0, 70.0], ..Placement::default() };
        let model = block().placed(&tilted);

        for side in Vec3::AXES.into_iter().flat_map(|axis| [axis, -axis]) {
            let outwards = tilted.rotation() * side;
            let middle = Vec3::new(0.0, 0.0, model.size[2] / 2.0);
            let (triangle, _) = pick(&model.mesh, middle + outwards * 100.0, -outwards).unwrap();
            let face = face(&model.mesh, triangle, -outwards).unwrap();

            assert_eq!(face.triangles.len(), 2);
            assert!(face.normal.abs_diff_eq(outwards, 1e-4));

            let laid = tilted.laid_on(face.normal);

            assert!((laid.rotation() * side).abs_diff_eq(Vec3::NEG_Z, 1e-4));

            let height = side.abs().dot(Vec3::new(10.0, 20.0, 30.0));

            assert_eq!(sizes(&block().placed(&laid))[2], height);
        }
    }

    #[test]
    fn a_model_does_not_lie_on_what_is_further_in() {
        // Two steps up from the left: the lower one is no side to lie on.
        let steps = "v 0 0 0\nv 9 0 0\nv 0 9 0\nv 20 0 5\nv 29 0 5\nv 20 9 5\nf 1 2 3\nf 4 5 6\n";
        let model = Model::read("steps.obj", steps.as_bytes()).unwrap();

        assert!(face(&model.mesh, 0, Vec3::NEG_Z).is_none());
        assert!(face(&model.mesh, 1, Vec3::NEG_Z).is_some());
        assert!(face(&model.mesh, 0, Vec3::Z).is_some());
    }
}
