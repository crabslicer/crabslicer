// SPDX-License-Identifier: AGPL-3.0-only

//! The rings around a model in the 3D view, which turn it around the axes of the bed.

use crabslicer_view::Picture;
use crabslicer_view::glam::{Vec2, Vec3};

use crate::job::Model;
use crate::place::Placement;

/// Each ring is drawn as so many lines.
const PARTS: usize = 72;

/// How close the pointer has to be, in points on the screen.
const REACH: f32 = 9.0;

/// Less than this, and a ring is seen too much from its side to find a place on it.
const LEAST_TILT: f32 = 0.25;

/// Where things are on the screen: from the middle of the 3D view, to the right and up.
#[derive(Clone, Copy)]
pub struct Screen<'a> {
    pub picture: &'a Picture,

    /// In points.
    pub size: Vec2,
}

impl Screen<'_> {
    pub fn find(&self, place: Vec3) -> Option<Vec2> {
        Some(self.picture.find(place)? * self.size / 2.0)
    }

    fn ray(&self, pointer: Vec2) -> (Vec3, Vec3) {
        self.picture.ray(pointer / self.size * 2.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rings {
    pub middle: Vec3,
    pub radius: f32,
}

impl Rings {
    /// Around a model that is here on the bed.
    pub fn around(at: Vec2, model: &Model) -> Self {
        Self { middle: at.extend(model.middle()), radius: (Vec3::from(model.size).length() / 2.0).max(5.0) * 1.1 }
    }

    /// `angle` is in radians, counter-clockwise with the axis towards you.
    fn place(&self, axis: usize, angle: f32) -> Vec3 {
        let (across, up) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
        self.middle + (across * angle.cos() + up * angle.sin()) * self.radius
    }

    /// The lines of a ring on the screen, and whether each is on the side towards you.
    pub fn lines(&self, axis: usize, screen: Screen) -> impl Iterator<Item = ([Vec2; 2], bool)> {
        let towards = screen.picture.camera.eye() - self.middle;

        (0..PARTS).filter_map(move |part| {
            let [from, to] = [part, part + 1].map(|end| self.place(axis, angle_of(end)));

            Some(([screen.find(from)?, screen.find(to)?], ((from + to) / 2.0 - self.middle).dot(towards) >= 0.0))
        })
    }

    /// The axis of the ring under the pointer.
    pub fn find(&self, screen: Screen, pointer: Vec2) -> Option<usize> {
        let distance = |axis| {
            let lines = self.lines(axis, screen).map(|(line, is_near)| {
                // Of two that cross, the one in front.
                distance_to(line, pointer) + if is_near { 0.0 } else { REACH / 3.0 }
            });

            lines.fold(f32::INFINITY, f32::min)
        };

        let (axis, distance) =
            (0..3).map(|axis| (axis, distance(axis))).min_by(|one, other| one.1.total_cmp(&other.1))?;

        (distance <= REACH).then_some(axis)
    }

    /// Where the pointer is around an axis, if the ring is not seen from its side.
    fn angle(&self, axis: usize, screen: Screen, pointer: Vec2) -> Option<f32> {
        let (eye, direction) = screen.ray(pointer);
        let to_middle = self.middle - eye;

        if to_middle.normalize()[axis].abs() < LEAST_TILT {
            return None;
        }

        let distance = to_middle[axis] / direction[axis];
        let place = eye + direction * distance - self.middle;

        (distance > 0.0 && distance.is_finite()).then(|| place[(axis + 2) % 3].atan2(place[(axis + 1) % 3]))
    }
}

fn angle_of(part: usize) -> f32 {
    part as f32 / PARTS as f32 * std::f32::consts::TAU
}

fn distance_to([from, to]: [Vec2; 2], place: Vec2) -> f32 {
    let along = to - from;
    let part = (place - from).dot(along) / along.length_squared().max(1e-6);

    place.distance(from + along * part.clamp(0.0, 1.0))
}

/// How the pointer's way becomes an angle.
#[derive(Clone, Copy)]
enum Way {
    /// Around the ring, from this angle.
    Around(f32),

    /// Along the ring where it was taken. So many points on the screen, in this direction, are a radian.
    Along(Vec2),
}

/// The model follows the pointer around an axis.
pub struct Turning {
    pub id: u64,
    pub axis: usize,

    /// They stay in place until the pointer lets go.
    pub rings: Rings,

    /// How the model stood before.
    stood: Placement,
    from: Vec2,
    way: Way,
    pub degrees: f32,
}

impl Turning {
    /// None when the pointer is on no ring.
    pub fn start(id: u64, stood: Placement, rings: Rings, screen: Screen, pointer: Vec2) -> Option<Self> {
        let axis = rings.find(screen, pointer)?;

        let way = match rings.angle(axis, screen, pointer) {
            Some(angle) => Way::Around(angle),
            None => {
                let places =
                    (0..PARTS).filter_map(|part| Some((part, screen.find(rings.place(axis, angle_of(part)))?)));

                let towards = screen.picture.camera.eye() - rings.middle;
                let is_near = |part| (rings.place(axis, angle_of(part)) - rings.middle).dot(towards) >= 0.0;
                let near = places.filter(|(part, _)| is_near(*part));

                let (part, _) =
                    near.min_by(|one, other| one.1.distance(pointer).total_cmp(&other.1.distance(pointer)))?;

                // A little further along the ring.
                let step = 0.01;
                let [here, there] = [0.0, step].map(|more| screen.find(rings.place(axis, angle_of(part) + more)));

                Way::Along((there? - here?) / step)
            }
        };

        Some(Self { id, axis, rings, stood, from: pointer, way, degrees: 0.0 })
    }

    /// How the model stands with the pointer here. It turns in whole steps of so many degrees.
    pub fn turn(&mut self, screen: Screen, pointer: Vec2, step: f32) -> Placement {
        let angle = match self.way {
            Way::Around(from) => self.rings.angle(self.axis, screen, pointer).map(|angle| angle - from),
            Way::Along(radian) => Some((pointer - self.from).dot(radian) / radian.length_squared().max(1.0)),
        };

        if let Some(angle) = angle {
            let degrees = (angle.to_degrees() / step).round() * step;
            // The short way round.
            self.degrees = degrees - (degrees / 360.0).round() * 360.0;
        }

        if self.degrees == 0.0 { self.stood } else { self.stood.turned(self.axis, self.degrees) }
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use crabslicer_view::{Camera, Shown};

    use crate::theme::Look;

    use super::*;

    const RINGS: Rings = Rings { middle: Vec3::new(10.0, -5.0, 20.0), radius: 30.0 };

    fn picture(turn: f32, tilt: f32) -> Picture {
        Picture {
            size: [800, 600],
            camera: Camera { turn, tilt, ..Camera::home(Vec3::new(0.0, 0.0, 20.0), 60.0) },
            shift: Vec2::new(0.1, 0.0),
            palette: Look::of(eframe::egui::Theme::Dark).palette(),
            shown: Shown::Models,
            models: Vec::new(),
        }
    }

    /// Drags from one angle on a ring to another. Gives by how many degrees the model turned.
    fn drag(picture: &Picture, axis: usize, from: f32, to: f32, step: f32) -> f32 {
        let screen = Screen { picture, size: Vec2::new(800.0, 600.0) };
        let [from, to] = [from, to].map(|angle| screen.find(RINGS.place(axis, angle.to_radians())).unwrap());
        let mut turning = Turning::start(1, Placement::default(), RINGS, screen, from).unwrap();
        assert_eq!(turning.axis, axis);
        let placement = turning.turn(screen, to, step);

        // As the numbers in the box would turn it.
        if turning.degrees != 0.0 {
            assert_eq!(placement, Placement::default().turned(axis, turning.degrees));
        }

        turning.degrees
    }

    #[test]
    fn a_model_follows_the_pointer_around_each_axis() {
        // From the top, the front, and the right.
        for (axis, turn, tilt) in [(2, 0.0, FRAC_PI_2), (1, 0.0, 0.0), (0, FRAC_PI_2, 0.0)] {
            let picture = picture(turn, tilt);

            assert_eq!(drag(&picture, axis, 20.0, 110.0, 5.0), 90.0);
            assert_eq!(drag(&picture, axis, 20.0, -50.0, 5.0), -70.0);
            assert_eq!(drag(&picture, axis, 20.0, 22.0, 5.0), 0.0);
            assert_eq!(drag(&picture, axis, 20.0, 22.0, 1.0), 2.0);
            // The short way past half a turn.
            assert_eq!(drag(&picture, axis, 20.0, 260.0, 5.0), -120.0);
        }
    }

    #[test]
    fn a_ring_seen_from_its_side_turns_too() {
        // The ring around z is a line from the front. Its near side is at -90 degrees.
        let turned = drag(&picture(0.0, 0.0), 2, -80.0, -60.0, 1.0);

        assert!((15.0..25.0).contains(&turned), "{turned}");
    }

    #[test]
    fn there_is_no_ring_beside_the_rings() {
        let picture = picture(0.7, 0.5);
        let screen = Screen { picture: &picture, size: Vec2::new(800.0, 600.0) };
        let outside = screen.find(RINGS.middle + Vec3::Z * RINGS.radius * 1.5).unwrap();

        assert!(RINGS.find(screen, outside).is_none());
        assert!(RINGS.find(screen, screen.find(RINGS.middle).unwrap()).is_none());
    }
}
