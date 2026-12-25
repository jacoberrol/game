//! A player to draw: who it is, where, and in what pose.

use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec3, Vec4};

use crate::body::{HEAD, HEIGHT};
use crate::people::Look;
use crate::pose::{BONES, Bones, Stance, Walk};

/// How far hands, feet and long coats reach from the middle at most, in blocks.
const REACH: f32 = 0.7;

pub struct Figure {
    /// The middle of the feet.
    pub feet: Vec3,
    pub(crate) look: Look,
    /// Already turned to where the player looks.
    bones: Bones,
}

/// A figure on the graphics device. The same as `Figure` in `player.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Placed {
    feet: Vec4,
    /// The rows of the matrix of each bone.
    bones: [[Vec4; 3]; BONES],
}

impl Figure {
    /// `yaw` is in radians, growing to the right.
    pub fn new(look: Look, feet: Vec3, yaw: f32, walk: &Walk) -> Self {
        let turn = glam::Affine3A::from_quat(Quat::from_rotation_y(-yaw));
        Self {
            feet,
            look,
            bones: walk
                .bones(&Stance::new(look.bearing))
                .map(|bone| turn * bone),
        }
    }

    pub fn head(&self) -> Vec3 {
        self.feet + Vec3::Y * HEAD.y
    }

    pub fn top(&self) -> Vec3 {
        self.feet + Vec3::Y * HEIGHT
    }

    /// The lowest and the highest corner of a box around it, in any pose.
    pub(crate) fn bounds(&self) -> [Vec3; 2] {
        let reach = Vec3::new(REACH, 0.2, REACH);
        [self.feet - reach, self.top() + reach]
    }

    pub(crate) fn placed(&self) -> Placed {
        let rows = |bone: &glam::Affine3A| {
            let matrix = glam::Mat4::from(*bone);
            [matrix.row(0), matrix.row(1), matrix.row(2)]
        };
        Placed {
            feet: self.feet.extend(0.0),
            bones: std::array::from_fn(|index| rows(&self.bones[index])),
        }
    }

    /// Whether a point is inside the body, from where only its insides could be seen.
    pub(crate) fn is_around(&self, point: Vec3) -> bool {
        let from_feet = point - self.feet;
        let level = glam::Vec2::new(from_feet.x, from_feet.z);
        level.length() < 0.4 && (0.0..HEIGHT + 0.1).contains(&from_feet.y)
    }
}
