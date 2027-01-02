// SPDX-License-Identifier: AGPL-3.0-only

use std::f32::consts::FRAC_PI_2;

use glam::{Mat3, Mat4, Vec2, Vec3};

/// How much of the height is in view, as an angle.
const FIELD_OF_VIEW: f32 = 0.6;

/// Looks at one place from a distance, with the z axis always up. Lengths are in millimetres, angles in radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub target: Vec3,
    pub distance: f32,

    /// How far it has gone around the target, counter-clockwise from the front.
    pub turn: f32,

    /// How high it stands: zero is beside the target, a right angle above it. Below zero it looks up from under the bed.
    pub tilt: f32,
}

impl Camera {
    /// From above the front right corner, so that a ball of this radius is in view.
    pub fn home(target: Vec3, radius: f32) -> Self {
        Self { target, distance: radius.max(1.0) / (FIELD_OF_VIEW / 2.0).sin() * 1.15, turn: 0.72, tilt: 0.56 }
    }

    /// Follows a pointer that moved by this many pixels.
    pub fn orbit(&mut self, moved: Vec2) {
        self.turn -= moved.x * 0.007;
        self.tilt = (self.tilt + moved.y * 0.006).clamp(-FRAC_PI_2, FRAC_PI_2);
    }

    /// Moves what is under the pointer along with it. `height` is that of the picture, in the same pixels.
    pub fn pan(&mut self, moved: Vec2, height: f32) {
        let scale = 2.0 * self.distance * (FIELD_OF_VIEW / 2.0).tan() / height.max(1.0);
        self.target += self.rotation().transpose() * Vec3::new(-moved.x, moved.y, 0.0) * scale;
    }

    /// More than one is closer.
    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance / factor).clamp(1.0, 10_000.0);
    }

    pub fn eye(&self) -> Vec3 {
        self.target + self.rotation().transpose() * Vec3::new(0.0, 0.0, self.distance)
    }

    /// From above the camera's left shoulder, or from below it when it looks up. Else what looks down would be dark.
    pub(crate) fn light(&self) -> Vec3 {
        let up = 0.45 * (self.tilt / 0.35).clamp(-1.0, 1.0);

        (self.rotation().transpose() * Vec3::new(-0.35, up, 0.8)).normalize()
    }

    /// `shift` is where the target is drawn, from the middle: 1 is the right or upper edge.
    pub(crate) fn to_clip(self, aspect: f32, shift: Vec2) -> Mat4 {
        let project = Mat4::perspective_rh(FIELD_OF_VIEW, aspect, self.distance * 0.02, self.distance * 4.0 + 2_000.0);
        let look = Mat4::from_translation(Vec3::new(0.0, 0.0, -self.distance)) * Mat4::from_mat3(self.rotation());
        let shift = Mat4::from_translation(shift.extend(0.0));

        shift * project * look * Mat4::from_translation(-self.target)
    }

    /// From the world's axes to the picture's: right, up and out of it.
    fn rotation(&self) -> Mat3 {
        Mat3::from_rotation_x(self.tilt - FRAC_PI_2) * Mat3::from_rotation_z(-self.turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(camera: Camera, place: Vec3) -> Vec3 {
        camera.to_clip(1.5, Vec2::ZERO).project_point3(place)
    }

    #[test]
    fn the_target_is_in_the_middle_unless_shifted() {
        let camera = Camera::home(Vec3::new(5.0, -3.0, 10.0), 40.0);
        let shifted = camera.to_clip(1.5, Vec2::new(0.25, -0.1)).project_point3(camera.target);

        assert!(seen(camera, camera.target).truncate().length() < 1e-5);
        assert!((shifted.truncate() - Vec2::new(0.25, -0.1)).length() < 1e-5);
    }

    #[test]
    fn up_is_up_and_right_is_right() {
        let mut camera = Camera { target: Vec3::ZERO, distance: 100.0, turn: 0.0, tilt: 0.0 };

        assert!(camera.eye().abs_diff_eq(Vec3::new(0.0, -100.0, 0.0), 1e-3));
        assert!(seen(camera, Vec3::Z).y > 0.0 && seen(camera, Vec3::X).x > 0.0);

        // From above, the back of the bed is up.
        camera.tilt = FRAC_PI_2;

        assert!(seen(camera, Vec3::Y).y > 0.0 && seen(camera, Vec3::X).x > 0.0);

        // From the right, the back is to the right.
        camera = Camera { turn: FRAC_PI_2, tilt: 0.0, ..camera };

        assert!(camera.eye().x > 99.0 && seen(camera, Vec3::Y).x > 0.0);
    }

    #[test]
    fn home_shows_all_of_a_model() {
        let camera = Camera::home(Vec3::ZERO, 50.0);

        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            assert!(seen(camera, axis * 50.0).abs().max_element() < 1.0);
            assert!(seen(camera, axis * -50.0).abs().max_element() < 1.0);
        }
    }

    #[test]
    fn panning_keeps_the_place_under_the_pointer() {
        let before = Camera::home(Vec3::ZERO, 50.0);
        let mut after = before;
        after.pan(Vec2::new(60.0, -30.0), 400.0);

        // The picture is 600 by 400 pixels, so 2 by 2 in clip space.
        assert!((seen(after, Vec3::ZERO).truncate() - Vec2::new(0.2, 0.15)).length() < 1e-3);
    }

    #[test]
    fn goes_below_the_bed_but_never_over_the_top() {
        let mut camera = Camera::home(Vec3::ZERO, 50.0);
        camera.orbit(Vec2::new(0.0, 1e6));

        assert_eq!(camera.tilt, FRAC_PI_2);

        camera.orbit(Vec2::new(0.0, -1e6));

        assert_eq!(camera.tilt, -FRAC_PI_2);
        assert!(camera.eye().z < -100.0);

        // Up is still up just before that.
        camera.orbit(Vec2::new(0.0, 50.0));

        assert!(seen(camera, Vec3::Z * 10.0).y > seen(camera, Vec3::ZERO).y);
    }
}
