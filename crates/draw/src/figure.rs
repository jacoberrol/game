//! A player, an animal or a flake of its wool to draw: who it is, where, and in what pose.

use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec3, Vec4};

use crate::animal::{self, Bearing};
use crate::body::{self, Corner, HEAD, HEIGHT};
use crate::people::Look;
use crate::pose::{BONES, Bones, Stance, Walk};

/// How far hands, feet and long coats reach from the middle at most, in blocks.
const REACH: f32 = 0.7;

/// What a figure has the triangles of. Those who have the same shape share them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Person(Look),
    Animal,
    Flake,
}

impl Shape {
    pub fn mesh(self, detail: f32) -> (Vec<Corner>, Vec<u16>) {
        match self {
            Self::Person(look) => body::mesh(&look, detail),
            Self::Animal => animal::mesh(detail),
            Self::Flake => animal::flake(detail),
        }
    }

    /// The height of the head and of the top, and how far any part is from the middle at most.
    fn size(self) -> [f32; 3] {
        match self {
            Self::Person(_) => [HEAD.y, HEIGHT, REACH],
            Self::Animal => [animal::HEAD.y, animal::HEIGHT, animal::REACH],
            Self::Flake => [0.0, 0.0, 0.2],
        }
    }
}

pub struct Figure {
    /// The middle of the feet.
    pub feet: Vec3,
    pub(crate) shape: Shape,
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
            shape: Shape::Person(look),
            bones: walk
                .bones(&Stance::new(look.bearing))
                .map(|bone| turn * bone),
        }
    }

    /// `yaw` is in radians, growing to the right.
    pub fn animal(feet: Vec3, yaw: f32, bearing: &Bearing) -> Self {
        let size = Vec3::splat(bearing.size);
        let turn = Quat::from_rotation_y(-yaw);
        let turn = glam::Affine3A::from_scale_rotation_translation(size, turn, Vec3::ZERO);
        Self {
            feet,
            shape: Shape::Animal,
            bones: bearing.bones().map(|bone| turn * bone),
        }
    }

    /// A flake of wool that is `size` blocks large, at most 0.3, turned by an angle in radians.
    pub fn flake(at: Vec3, size: f32, turn: f32) -> Self {
        let axis = Vec3::new(0.6, 0.0, 0.8);
        let turn = Quat::from_axis_angle(axis, turn);
        let bone =
            glam::Affine3A::from_scale_rotation_translation(Vec3::splat(size), turn, Vec3::ZERO);
        Self {
            feet: at,
            shape: Shape::Flake,
            bones: [bone; BONES],
        }
    }

    pub fn head(&self) -> Vec3 {
        self.feet + Vec3::Y * self.shape.size()[0]
    }

    pub fn top(&self) -> Vec3 {
        self.feet + Vec3::Y * self.shape.size()[1]
    }

    /// The lowest and the highest corner of a box around it, in any pose.
    pub(crate) fn bounds(&self) -> [Vec3; 2] {
        let [.., reach] = self.shape.size();
        let reach = Vec3::new(reach, 0.2, reach);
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
        let [_, height, reach] = self.shape.size();
        level.length() < 0.57 * reach && (0.0..height + 0.1).contains(&from_feet.y)
    }
}
