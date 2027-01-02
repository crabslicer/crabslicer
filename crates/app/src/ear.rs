// SPDX-License-Identifier: AGPL-3.0-only

//! Discs of brim that were put at a model by hand.

use std::f32::consts::TAU;

use crabslicer_mesh::TriangleMesh;
use crabslicer_view::glam::{Vec2, Vec3};

use crate::zone::Frame;

/// The least and the greatest radius, in millimetres.
pub const LEAST: f32 = 0.5;
pub const MOST: f32 = 100.0;

/// Further above the bed than this, in millimetres, is not by rounding.
const ON_BED: f32 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ear {
    pub id: u64,

    /// Beside the model as that is in its file, so that it goes with the model wherever that is put.
    place: Vec3,

    /// In millimetres, whatever the size of the model.
    pub radius: f32,
}

impl Ear {
    /// `place` is beside the model as that is in its file.
    pub fn in_file(id: u64, place: Vec3, radius: f32) -> Self {
        Self { id, place, radius }
    }

    pub fn new(id: u64, at: Vec2, radius: f32, frame: &Frame) -> Self {
        Self { id, place: frame.take(at.extend(0.0)), radius }
    }

    pub fn move_to(&mut self, at: Vec2, frame: &Frame) {
        self.place = frame.take(at.extend(0.0));
    }

    /// Where it is on the bed, if the model was not turned away from it.
    pub fn on_bed(&self, frame: &Frame) -> Option<Vec2> {
        let place = frame.put(self.place);

        (place.z <= ON_BED).then(|| place.truncate())
    }
}

/// An ear as it is drawn, with as many sides as it is printed with.
pub fn disc(middle: Vec2, radius: f32) -> TriangleMesh {
    const SIDES: u32 = 24;

    /// In millimetres, which is enough to be seen from the side.
    const HEIGHT: f32 = 0.3;

    let mut corners = vec![middle.extend(0.0), middle.extend(HEIGHT)];

    for side in 0..SIDES {
        let at = middle + radius * Vec2::from_angle(side as f32 * TAU / SIDES as f32);
        corners.extend([at.extend(0.0), at.extend(HEIGHT)]);
    }

    let triangles = (0..SIDES).flat_map(|side| {
        let [low, high] = [2 + 2 * side, 3 + 2 * side];
        let next = 2 + 2 * ((side + 1) % SIDES);

        [[0, next, low], [1, high, next + 1], [low, next, next + 1], [low, next + 1, high]]
    });

    TriangleMesh::new(corners.iter().map(Vec3::to_array).collect(), triangles.collect())
}
