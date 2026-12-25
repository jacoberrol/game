//! Parts of the world with flat sides, to find out what does not need to be drawn. Makes no
//! graphics calls.

use glam::{Mat4, Vec3, Vec4, Vec4Swizzles};

/// All places that are on the inner side of every edge.
#[derive(Clone, Debug)]
pub struct Region {
    /// A place `p` is on the inner side if `edge.dot(p.extend(1.0))` is at least 0.
    edges: Vec<Vec4>,
}

impl Region {
    /// What an image shows. `projection` maps world space to clip space. Has no far end.
    pub fn of_image(projection: &Mat4) -> Self {
        let [x, y, z, w] = [0, 1, 2, 3].map(|row| projection.row(row));
        Self {
            edges: vec![w + x, w - x, w + y, w - y, z],
        }
    }

    /// The smallest box around some boxes, each with its lowest and highest corner. `None` if
    /// there are none.
    pub fn around(boxes: impl Iterator<Item = [Vec3; 2]>) -> Option<Self> {
        let [low, high] = boxes.reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])?;
        let edges = Vec3::AXES
            .into_iter()
            .flat_map(|axis| [axis.extend(-low.dot(axis)), (-axis).extend(high.dot(axis))]);
        Some(Self {
            edges: edges.collect(),
        })
    }

    /// What is in both.
    pub fn and(mut self, other: &Self) -> Self {
        self.edges.extend(&other.edges);
        self
    }

    /// With everything up to `distance` away.
    pub fn grown(mut self, distance: f32) -> Self {
        for edge in &mut self.edges {
            edge.w += distance * edge.xyz().length();
        }
        self
    }

    /// Everything from which a straight line in the opposite of `direction` leads into this.
    pub fn stretched(&self, direction: Vec3) -> Self {
        let along = |edge: &Vec4| edge.xyz().dot(direction);
        let (kept, left): (Vec<_>, Vec<_>) =
            (self.edges.iter().copied()).partition(|edge| along(edge) >= 0.0);
        // Going far enough leaves each of the other edges behind, but may cross a kept one
        // first. The sum of both, such that the way there does not matter, tells if it does.
        let sums =
            (left.iter()).flat_map(|a| (kept.iter()).map(move |b| *a * along(b) - *b * along(a)));
        let edges = sums.chain(kept.iter().copied()).collect();
        Self { edges }
    }

    /// Whether any part of a box can be inside. May be true for a box just outside.
    pub fn touches(&self, [low, high]: [Vec3; 2]) -> bool {
        self.edges.iter().all(|edge| {
            // The corner that is furthest in.
            let corner = Vec3::select(edge.xyz().cmpge(Vec3::ZERO), high, low);
            edge.dot(corner.extend(1.0)) >= 0.0
        })
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use glam::IVec3;

    use super::*;
    use crate::camera::Camera;
    use crate::mesh::hash;

    #[test]
    fn sees_boxes_in_front_and_not_elsewhere() {
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let view = Region::of_image(&camera.view_projection(1.0));
        let sees =
            |center: Vec3, size: f32| view.touches([center - size / 2.0, center + size / 2.0]);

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
    fn what_is_in_view_is_never_left_out() {
        let mut state = 0;
        let mut random = |low: f32, high: f32| {
            state += 1;
            low + (high - low) * hash(IVec3::splat(state), 0)
        };
        let (mut seen, mut left_out) = (0, 0);
        for _ in 0..3000 {
            let position = Vec3::new(1000.0, random(20.0, 90.0), -3000.0);
            let camera = Camera::new(position, random(0.0, TAU), random(-1.5, 1.5));
            let image = camera.view_projection(16.0 / 9.0);
            let low = position + Vec3::from_array([0; 3].map(|_| random(-80.0, 80.0)));
            let size = Vec3::from_array([0; 3].map(|_| random(1.0, 17.0)));
            let is_kept = Region::of_image(&image).touches([low, low + size]);

            // Look at many places in the box.
            let is_seen = (0..500).any(|_| {
                let part = Vec3::from_array([0; 3].map(|_| random(0.0, 1.0)));
                let at = image * (low + size * part).extend(1.0);
                at.x.abs() <= at.w && at.y.abs() <= at.w && at.z >= 0.0
            });
            assert!(is_kept || !is_seen, "{camera:?} {low} {size}");
            seen += u32::from(is_seen);
            left_out += u32::from(!is_kept);
        }
        assert!(seen > 300 && left_out > 1500, "{seen} {left_out}");
    }
}
