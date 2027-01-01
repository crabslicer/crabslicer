// SPDX-License-Identifier: AGPL-3.0-only

//! A print as its G-code tells it: lines, travels and retractions, in the order that the printer makes them.

use glam::Vec3;

use crate::{Corner, Lines, NOZZLE_COLOR, Stroke, TRAVEL_COLOR};

/// Seen a little above the lines, in millimetres.
const ABOVE: f32 = 0.05;

#[derive(Default)]
pub struct Print {
    pub lines: Lines,
    pub(crate) travels: Vec<[Corner; 2]>,
    pub(crate) retractions: Vec<[f32; 3]>,
}

impl Print {
    /// The nozzle moves without printing.
    pub fn add_travel(&mut self, from: [f32; 3], to: [f32; 3]) {
        self.travels.push(travel(from, to));
    }

    /// The filament is pulled back.
    pub fn add_retraction(&mut self, [x, y, z]: [f32; 3]) {
        self.retractions.push([x, y, z + 3.0 * ABOVE]);
    }
}

/// How far a [`Print`] has come, and what of it is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Moment {
    /// How many lines are done, and the one that the nozzle is on, as far as that.
    pub lines: usize,
    pub line: Option<Stroke>,
    /// The first that is shown, and the first after it that is not.
    pub travels: [usize; 2],
    pub travel: Option<[[f32; 3]; 2]>,
    pub retractions: [usize; 2],
    /// How wide a retraction is, in pixels.
    pub dot: f32,
    /// Where its tip is.
    pub nozzle: Option<Vec3>,
    /// Lines whose upper side is below this are close to the color of the model.
    pub pale_below: Option<f32>,
    /// Lines have the color of their speed, and not of their kind.
    pub colors_speed: bool,
}

pub(crate) fn travel(from: [f32; 3], to: [f32; 3]) -> [Corner; 2] {
    [from, to].map(|[x, y, z]| Corner { position: [x, y, z + ABOVE], color: TRAVEL_COLOR })
}

/// Triangles around the tip.
pub(crate) fn nozzle() -> Vec<Corner> {
    const SIDES: usize = 12;
    /// How far out and how high, from below.
    const TIP: &[[f32; 2]] = &[[0.0, 0.0], [0.5, 0.0], [2.6, 3.0], [3.5, 3.0], [3.5, 6.0], [0.0, 6.0]];
    const BLOCK: &[[f32; 2]] = &[[0.0, 6.0], [2.2, 6.0], [2.2, 13.0], [0.0, 13.0]];

    let mut corners = Vec::new();

    for (rings, color) in [(TIP, NOZZLE_COLOR), (BLOCK, NOZZLE_COLOR + 1)] {
        for ring in rings.windows(2) {
            for side in 0..SIDES {
                let corner = |[away, up]: [f32; 2], side: usize| {
                    let (sine, cosine) = (side as f32 * std::f32::consts::TAU / SIDES as f32).sin_cos();
                    Corner { position: [away * cosine, away * sine, up], color }
                };
                let [a, b] = [corner(ring[0], side), corner(ring[0], side + 1)];
                let [c, d] = [corner(ring[1], side + 1), corner(ring[1], side)];
                corners.extend([a, b, c, a, c, d]);
            }
        }
    }

    corners
}
