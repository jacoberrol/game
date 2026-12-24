//! A free-flying camera. Y is up; at yaw 0 the camera looks along negative Z.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::Duration;

use glam::camera::rh::proj::directx::perspective;
use glam::camera::rh::view::look_to_mat4;
use glam::{Mat4, Vec3, Vec4};

const VERTICAL_FOV: f32 = 60.0_f32.to_radians();
const NEAR: f32 = 0.1;
const FAR: f32 = 1000.0;
/// Just short of straight up, where the view direction would be parallel to "up".
const MAX_PITCH: f32 = FRAC_PI_2 - 0.01;
/// Blocks per second.
const SPEED: f32 = 8.0;
/// Radians turned per unit of mouse movement.
const LOOK_SENSITIVITY: f32 = 0.002;

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub position: Vec3,
    /// Radians, growing to the right.
    yaw: f32,
    /// Radians, growing upwards.
    pitch: f32,
}

impl Camera {
    /// Angles are in radians: `yaw` grows to the right and `pitch` upwards.
    pub fn new(position: Vec3, yaw: f32, pitch: f32) -> Self {
        Self {
            position,
            yaw,
            pitch,
        }
    }

    /// Turns by a mouse movement, with positive values to the right and down.
    pub fn look(&mut self, right: f32, down: f32) {
        self.yaw = (self.yaw + right * LOOK_SENSITIVITY).rem_euclid(TAU);
        self.pitch = (self.pitch - down * LOOK_SENSITIVITY).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Flies for `elapsed` in `direction`: X is right, Y is up and Z is forward. Forward
    /// stays level with the ground wherever the camera looks.
    pub fn fly(&mut self, direction: Vec3, elapsed: Duration) {
        let (sin, cos) = self.yaw.sin_cos();
        let right = Vec3::new(cos, 0.0, sin);
        let forward = Vec3::new(sin, 0.0, -cos);
        let direction = direction.normalize_or_zero();
        let velocity =
            (right * direction.x + Vec3::Y * direction.y + forward * direction.z) * SPEED;
        self.position += velocity * elapsed.as_secs_f32();
    }

    /// Maps world space to clip space for an image of the given width divided by height.
    pub fn view_projection(&self, aspect_ratio: f32) -> Mat4 {
        let (yaw_sin, yaw_cos) = self.yaw.sin_cos();
        let (pitch_sin, pitch_cos) = self.pitch.sin_cos();
        let direction = Vec3::new(yaw_sin * pitch_cos, pitch_sin, -yaw_cos * pitch_cos);
        perspective(VERTICAL_FOV, aspect_ratio, NEAR, FAR)
            * look_to_mat4(self.position, direction, Vec3::Y)
    }
}

/// Whether any part of a box can be in view. `view_projection` is that of the camera. May be
/// true for a box just outside the view.
pub fn sees_box(view_projection: &Mat4, min: Vec3, size: Vec3) -> bool {
    let corners: [Vec4; 8] = std::array::from_fn(|index| {
        let far = Vec3::from_array([0, 1, 2].map(|axis| (index >> axis & 1) as f32));
        *view_projection * (min + far * size).extend(1.0)
    });
    // The box is out of view if all corners are beyond the same edge.
    let beyond = |edge: fn(Vec4) -> bool| corners.iter().all(|&corner| edge(corner));
    !(beyond(|c| c.x < -c.w)
        || beyond(|c| c.x > c.w)
        || beyond(|c| c.y < -c.w)
        || beyond(|c| c.y > c.w)
        || beyond(|c| c.z < 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);
    const FORWARD: Vec3 = Vec3::Z;
    /// Mouse movement for a quarter turn.
    const QUARTER_TURN: f32 = FRAC_PI_2 / LOOK_SENSITIVITY;

    fn camera() -> Camera {
        Camera {
            position: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
        }
    }

    #[track_caller]
    fn assert_close(actual: Vec3, expected: Vec3) {
        assert!(
            actual.abs_diff_eq(expected, 1e-3),
            "{actual} is not {expected}"
        );
    }

    /// Where a world point lands on a square image: X right, Y up, Z depth.
    fn project(camera: &Camera, point: Vec3) -> Vec3 {
        camera.view_projection(1.0).project_point3(point)
    }

    #[test]
    fn projects_what_is_ahead_to_the_center() {
        let near = project(&camera(), Vec3::new(0.0, 0.0, -5.0));
        let far = project(&camera(), Vec3::new(0.0, 0.0, -50.0));

        assert_close(near.with_z(0.0), Vec3::ZERO);
        assert_close(far.with_z(0.0), Vec3::ZERO);
        assert!(0.0 < near.z && near.z < far.z && far.z < 1.0);
    }

    #[test]
    fn projects_right_and_up_the_right_way() {
        let point = project(&camera(), Vec3::new(1.0, 2.0, -5.0));

        assert!(point.x > 0.0 && point.y > point.x, "{point}");
    }

    #[test]
    fn a_wide_image_does_not_stretch() {
        let point = camera()
            .view_projection(2.0)
            .project_point3(Vec3::new(1.0, 1.0, -5.0));

        assert!((point.x * 2.0 - point.y).abs() < 1e-5, "{point}");
    }

    #[test]
    fn sees_boxes_in_front_and_not_elsewhere() {
        let sees = |center: Vec3, size: f32| {
            let size = Vec3::splat(size);
            sees_box(&camera().view_projection(1.0), center - size / 2.0, size)
        };

        assert!(sees(Vec3::new(0.0, 0.0, -5.0), 1.0));
        // Around the camera, and larger than the view.
        assert!(sees(Vec3::ZERO, 1.0));
        assert!(sees(Vec3::new(0.0, 0.0, -5.0), 1000.0));
        // Partly in view.
        assert!(sees(Vec3::new(3.0, 0.0, -5.0), 2.0));
        for outside in [
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(5.0, 0.0, -5.0),
            Vec3::new(-5.0, 0.0, -5.0),
            Vec3::new(0.0, 5.0, -5.0),
            Vec3::new(0.0, -5.0, -5.0),
        ] {
            assert!(!sees(outside, 2.0), "{outside}");
        }
    }

    #[test]
    fn mouse_turns_right_and_down() {
        let mut camera = camera();
        camera.look(QUARTER_TURN, 0.0);
        assert_close(
            project(&camera, Vec3::new(5.0, 0.0, 0.0)).with_z(0.0),
            Vec3::ZERO,
        );

        camera.look(0.0, QUARTER_TURN / 2.0);
        assert_close(
            project(&camera, Vec3::new(5.0, -5.0, 0.0)).with_z(0.0),
            Vec3::ZERO,
        );
    }

    #[test]
    fn looking_stops_short_of_straight_up_and_down() {
        for (down, ahead) in [(-1e6, Vec3::Y), (1e6, Vec3::NEG_Y)] {
            let mut camera = camera();
            camera.look(0.0, down);

            // Still the right way up: what is in front is not behind.
            let point = project(&camera, ahead * 5.0 + Vec3::NEG_Z);
            assert!(point.is_finite());
            assert_eq!(point.y > 0.0, down > 0.0, "{point}");
        }
    }

    #[test]
    fn flies_level_wherever_it_looks() {
        let mut camera = camera();
        camera.look(QUARTER_TURN, 300.0);

        camera.fly(FORWARD, SECOND);
        assert_close(camera.position, Vec3::X * SPEED);

        camera.position = Vec3::ZERO;
        camera.fly(Vec3::X, SECOND);
        assert_close(camera.position, Vec3::Z * SPEED);

        camera.position = Vec3::ZERO;
        camera.fly(Vec3::Y, SECOND);
        assert_close(camera.position, Vec3::Y * SPEED);
    }

    #[test]
    fn speed_does_not_depend_on_frame_rate_or_direction() {
        let mut one_step = camera();
        one_step.fly(FORWARD + Vec3::X, SECOND);
        let mut many_steps = camera();
        for _ in 0..100 {
            many_steps.fly(FORWARD + Vec3::X, SECOND / 100);
        }

        assert_close(many_steps.position, one_step.position);
        assert!((one_step.position.length() - SPEED).abs() < 1e-3);
    }

    #[test]
    fn stays_still_without_a_direction() {
        let mut camera = camera();
        camera.fly(Vec3::ZERO, SECOND);
        assert_eq!(camera.position, Vec3::ZERO);
    }
}
