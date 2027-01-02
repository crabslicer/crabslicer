// SPDX-License-Identifier: AGPL-3.0-only

//! Shapes around a model: where it should have supports or seams and where not, what is cut out of it, and where it is
//! printed with other settings.

use std::f32::consts::{PI, SQRT_2, TAU};
use std::sync::Arc;

use crabslicer_gcode::SeamKind;
use crabslicer_mesh::TriangleMesh;
use crabslicer_supports::Wish;
use crabslicer_view::glam::{Mat3, Vec2, Vec3};

use crate::place::Placement;
use crate::project::boxed;
use crate::settings::Changes;

/// Around a cylinder or a sphere.
const SIDES: u32 = 48;

/// The least side of a shape, in millimetres.
const LEAST: f32 = 0.1;

const MOST: f32 = 1000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Box,
    Cylinder,
    Sphere,

    /// One from a file, which has a mesh of its own.
    Free,
}

/// What a shape is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// There should be supports in it.
    Wanted,

    /// There should be none.
    Blocked,

    /// Is taken out of the model.
    Cut,

    /// The model has other settings inside it.
    Modify,

    /// Seams go where this says.
    Seam(SeamKind),
}

/// What can be painted on a model, and have shapes too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Supports,
    Seams,
}

impl Topic {
    pub const ALL: [Self; 2] = [Self::Supports, Self::Seams];
}

impl Purpose {
    pub const ALL: [Self; 10] = [
        Self::Wanted,
        Self::Blocked,
        Self::Cut,
        Self::Modify,
        Self::Seam(SeamKind::Center),
        Self::Seam(SeamKind::Left),
        Self::Seam(SeamKind::Right),
        Self::Seam(SeamKind::Wanted),
        Self::Seam(SeamKind::Blocked),
        Self::Seam(SeamKind::Neutral),
    ];

    /// None if it changes the model itself.
    pub fn topic(self) -> Option<Topic> {
        match self {
            Self::Wanted | Self::Blocked => Some(Topic::Supports),
            Self::Seam(_) => Some(Topic::Seams),
            Self::Cut | Self::Modify => None,
        }
    }

    /// What it says of supports, if that is what it is for.
    pub fn wish(self) -> Option<Wish> {
        match self {
            Self::Wanted => Some(Wish::Wanted),
            Self::Blocked => Some(Wish::Blocked),
            Self::Cut | Self::Modify | Self::Seam(_) => None,
        }
    }
}

/// A shape as it is on the bed. Lengths are in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub form: Form,
    pub purpose: Purpose,
    pub middle: Vec3,

    /// Along its own sides.
    pub size: [f32; 3],

    /// In degrees around its own upright axis.
    pub turn: f32,
}

/// A shape as it is beside the model in its file, so that it goes with the model wherever that is put.
#[derive(Clone, Debug)]
pub struct Kept {
    pub id: u64,
    zone: Zone,

    /// How it stood against the model before it was turned itself.
    base: Mat3,

    /// Of [`Form::Free`], with corners from -1 to 1.
    surface: Option<Arc<TriangleMesh>>,

    /// Of [`Purpose::Modify`]: what is printed otherwise inside.
    pub settings: Arc<Changes>,
}

impl PartialEq for Kept {
    /// A shape keeps its mesh.
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.zone, self.base, &self.settings) == (other.id, other.zone, other.base, &other.settings)
    }
}

/// From a model in its file to where it is on the bed.
#[derive(Clone, Copy)]
pub struct Frame {
    rotation: Mat3,
    scale: f32,

    /// What is taken from a place after it is turned and scaled.
    origin: Vec3,
}

impl Frame {
    /// The same corner of the model in its file and as it stands on the middle of the bed tells how it was moved.
    pub fn new(placement: &Placement, original: &TriangleMesh, placed: &TriangleMesh) -> Self {
        let (rotation, scale) = (placement.rotation(), placement.scale / 100.0);
        let first = |mesh: &TriangleMesh| mesh.vertices.first().map_or(Vec3::ZERO, |&corner| corner.into());
        let origin = rotation * first(original) * scale - first(placed) - Vec2::from(placement.at).extend(0.0);

        Self { rotation, scale, origin }
    }

    pub fn put(&self, place: Vec3) -> Vec3 {
        self.rotation * place * self.scale - self.origin
    }

    pub fn take(&self, place: Vec3) -> Vec3 {
        self.rotation.transpose() * (place + self.origin) / self.scale
    }
}

impl Kept {
    /// A new one has its sides along those of the bed.
    pub fn new(id: u64, zone: Zone, frame: &Frame) -> Self {
        let mut kept = Self { id, zone, base: frame.rotation.transpose(), surface: None, settings: Arc::default() };
        kept.set(zone, frame);

        kept
    }

    /// One from a file. `mesh` is beside the model as that is in its file.
    pub fn free(id: u64, purpose: Purpose, mesh: &TriangleMesh, settings: Changes) -> Self {
        let (surface, middle, size) = boxed(mesh);
        let zone = Zone { form: Form::Free, purpose, middle, size: size.to_array(), turn: 0.0 };

        Self { id, zone, base: Mat3::IDENTITY, surface: Some(surface), settings: settings.into() }
    }

    pub fn set(&mut self, zone: Zone, frame: &Frame) {
        let size = zone.size.map(|length| length.clamp(LEAST, MOST) / frame.scale);

        self.zone = Zone { middle: frame.take(zone.middle), size, ..zone };
    }

    pub fn on_bed(&self, frame: &Frame) -> Zone {
        let size = self.zone.size.map(|length| length * frame.scale);

        Zone { middle: frame.put(self.zone.middle), size, ..self.zone }
    }

    pub fn purpose(&self) -> Purpose {
        self.zone.purpose
    }

    /// Where it is on the bed.
    pub fn mesh(&self, frame: &Frame) -> TriangleMesh {
        let Zone { form, middle, size, turn, .. } = self.zone;
        let rotation = self.base * Mat3::from_rotation_z(turn.to_radians());
        let half = Vec3::from(size) / 2.0;

        let (corners, triangles) = match &self.surface {
            Some(mesh) => (mesh.vertices.iter().map(|&corner| corner.into()).collect(), mesh.triangles.clone()),
            None => form.surface(),
        };

        let place = |corner: Vec3| frame.put(middle + rotation * (corner * half)).to_array();

        TriangleMesh::new(corners.into_iter().map(place).collect(), triangles)
    }
}

impl Form {
    /// Those that can be added.
    pub const ALL: [Self; 3] = [Self::Box, Self::Cylinder, Self::Sphere];

    pub fn name(self) -> &'static str {
        match self {
            Self::Box => "Box",
            Self::Cylinder => "Cylinder",
            Self::Sphere => "Sphere",
            Self::Free => "From the file",
        }
    }

    /// Corners from -1 to 1, and triangles that look outwards. All forms are made of rings around the upright axis.
    fn surface(self) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        // How wide each ring is, and how high.
        let (sides, rings): (u32, Vec<[f32; 2]>) = match self {
            Self::Box => (4, vec![[SQRT_2, -1.0], [SQRT_2, 1.0]]),
            Self::Cylinder => (SIDES, vec![[1.0, -1.0], [1.0, 1.0]]),
            Self::Sphere => {
                let angles = (1..SIDES / 2).map(|ring| ring as f32 * TAU / SIDES as f32);

                (SIDES, angles.map(|angle| [angle.sin(), -angle.cos()]).collect())
            }
            // It has its own.
            Self::Free => return (Vec::new(), Vec::new()),
        };

        let mut corners = vec![Vec3::NEG_Z];

        for [radius, height] in &rings {
            corners.extend((0..sides).map(|side| {
                // So that a box has its sides along the axes.
                let angle = (side as f32 * 2.0 + 1.0) * PI / sides as f32;

                Vec3::new(radius * angle.cos(), radius * angle.sin(), *height)
            }));
        }

        let top = corners.len() as u32;
        corners.push(Vec3::Z);

        let corner = |ring: u32, side: u32| 1 + ring * sides + side % sides;
        let last = rings.len() as u32 - 1;
        let mut triangles = Vec::new();

        for side in 0..sides {
            triangles.push([0, corner(0, side + 1), corner(0, side)]);

            for ring in 0..last {
                let [a, b] = [corner(ring, side), corner(ring, side + 1)];
                let [c, d] = [corner(ring + 1, side + 1), corner(ring + 1, side)];
                triangles.extend([[a, b, c], [a, c, d]]);
            }

            triangles.push([top, corner(last, side), corner(last, side + 1)]);
        }

        (corners, triangles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Six times what is inside, if all triangles look outwards.
    fn volume(corners: &[Vec3], triangles: &[[u32; 3]]) -> f32 {
        let corner = |index: u32| corners[index as usize];

        triangles.iter().map(|&[a, b, c]| corner(a).dot(corner(b).cross(corner(c)))).sum::<f32>() / 6.0
    }

    #[test]
    fn surfaces_are_closed_and_look_outwards() {
        for (form, expected) in [(Form::Box, 8.0), (Form::Cylinder, TAU), (Form::Sphere, 4.0 / 3.0 * PI)] {
            let (corners, triangles) = form.surface();
            let sides = triangles.iter().flat_map(|&[a, b, c]| [[a, b], [b, c], [c, a]]);
            let sides: std::collections::BTreeSet<[u32; 2]> = sides.collect();

            assert_eq!(sides.len(), 3 * triangles.len());
            assert!(sides.iter().all(|&[from, to]| sides.contains(&[to, from])));

            let found = volume(&corners, &triangles);

            assert!(found <= expected + 1e-4 && found > 0.98 * expected, "{form:?}: {found}");
        }
    }

    #[test]
    fn a_shape_goes_with_the_model() {
        let original = TriangleMesh::new(vec![[10.0, 0.0, 0.0]], Vec::new());
        let plain = Placement::default();
        let here = Frame::new(&plain, &original, &original);

        let zone = Zone {
            form: Form::Box,
            purpose: Purpose::Wanted,
            middle: Vec3::new(20.0, 0.0, 5.0),
            size: [2.0, 4.0, 6.0],
            turn: 0.0,
        };

        let kept = Kept::new(1, zone, &here);

        // A quarter turn, twice as large and moved by 100 mm.
        let placed = TriangleMesh::new(vec![[0.0, 20.0, 0.0]], Vec::new());
        let there = Placement { scale: 200.0, at: [100.0, 0.0], ..plain.turned(2, 90.0) };
        let there = Frame::new(&there, &original, &placed);
        let moved = kept.on_bed(&there);

        assert!(moved.middle.abs_diff_eq(Vec3::new(100.0, 40.0, 10.0), 1e-4));
        assert_eq!(moved.size, [4.0, 8.0, 12.0]);

        // Its longer side is along the other axis now.
        let corners = kept.mesh(&there).vertices;
        let reach = |axis: usize| corners.iter().map(|corner| corner[axis]).fold(f32::MIN, f32::max);

        assert!((reach(0) - 104.0).abs() < 1e-3 && (reach(1) - 42.0).abs() < 1e-3 && (reach(2) - 16.0).abs() < 1e-3);

        // What is set is what there is.
        let mut kept = kept;
        let wanted = Zone { middle: Vec3::new(90.0, 1.0, 2.0), size: [1.0, 2.0, 3.0], turn: 30.0, ..moved };
        kept.set(wanted, &there);
        let found = kept.on_bed(&there);

        assert!(found.middle.abs_diff_eq(wanted.middle, 1e-4) && found.size == wanted.size && found.turn == 30.0);
    }
}
