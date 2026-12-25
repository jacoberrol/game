//! Where light comes from, its colors, and the maps for shadows. Makes no graphics calls.

use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::{Mat4, Vec3, Vec3Swizzles, Vec4};

use crate::terrain::VIEW_DISTANCE;

/// Width and height of a shadow map in texels.
pub const SHADOW_SIZE: u32 = 3072;
/// Half the width of what the sharp and the wide shadow map show, in blocks.
pub const SHADOW_REACH: [f32; 2] = [26.0, 130.0];
/// How far to look for what throws a shadow, towards the sun and away from it. Reaches past
/// all land that is loaded, because the shadows of a low sun are that long.
const SHADOW_DEPTH: f32 = 1.5 * (VIEW_DISTANCE + 3.0 * CHUNK_SIZE as f32) + WORLD_HEIGHT as f32;
/// How far the direction of shadows moves at a time, in radians, for a sun straight above.
/// The shadow of something 10 blocks high then moves by about a third of a block.
const SHADOW_STEP: f32 = 0.03;

/// The light at one time of the day.
#[derive(Clone, Copy, Debug)]
pub struct Daylight {
    /// To the sun, with a length of 1. Must be above the horizon.
    pub direction: Vec3,
    /// What sunlight and shade do to colors. These and all others are linear.
    pub sunlit: Vec3,
    pub shade: Vec3,
    /// What everything far away tends to.
    pub haze: Vec3,
    /// The sky just above the ground and high up.
    pub horizon: Vec3,
    pub zenith: Vec3,
    pub cloud: Vec3,
    /// The lower part of clouds.
    pub cloud_foot: Vec3,
}

impl Default for Daylight {
    /// A clear day.
    fn default() -> Self {
        Self {
            direction: Vec3::new(-0.42, 0.68, 0.46).normalize(),
            sunlit: Vec3::new(1.0, 0.97, 0.90),
            shade: Vec3::new(0.50, 0.50, 0.66),
            haze: Vec3::new(0.90, 0.80, 0.62),
            horizon: Vec3::new(0.93, 0.83, 0.64),
            zenith: Vec3::new(0.42, 0.66, 0.68),
            cloud: Vec3::new(0.97, 0.91, 0.78),
            cloud_foot: Vec3::new(0.80, 0.78, 0.70),
        }
    }
}

/// The directions that shadows are drawn for.
///
/// When the direction of a shadow map changes, all its texels fall on other places, and the
/// edges of shadows would seem to crawl. So the direction changes only in steps, and shadows
/// always fade from those for one to those for the next, as fast as the sun moves.
pub struct ShadowSteps {
    pub new: Vec3,
    pub old: Vec3,
    /// How much of the light comes from the new direction. The old one does not count at 1.
    pub part: f32,
}

impl ShadowSteps {
    pub fn new(sun: Vec3) -> Self {
        Self {
            new: sun,
            old: sun,
            part: 1.0,
        }
    }

    pub fn follow(&mut self, sun: Vec3) {
        // The lower the sun, the faster its shadows move.
        let step = SHADOW_STEP * sun.y.powi(2).max(0.002);
        let turned = self.new.distance(sun);
        if turned > 3.0 * step {
            // Too fast to look steady anyway, and each frame has only one direction to draw.
            *self = Self::new(sun);
        } else if turned > step {
            (self.old, self.new, self.part) = (self.new, sun, 0.0);
        } else if self.part < 1.0 {
            // Never back, if the sun does not go straight on.
            self.part = self.part.max(turned / step).min(1.0);
        }
    }
}

/// Where the middle of the shadow maps is. That is the camera, or the land below one that is
/// high up. `tops` are the highest places of the parts of the land.
pub fn shadow_center(camera: Vec3, tops: impl Iterator<Item = Vec3>) -> Vec3 {
    // Parts count less and less towards this distance, so that the center never jumps.
    const NEAR: f32 = 96.0;
    let (mut sum, mut weights) = (0.0, 0.0);
    for top in tops {
        let weight = (1.0 - top.xz().distance(camera.xz()) / NEAR)
            .max(0.0)
            .powi(2);
        sum += top.y * weight;
        weights += weight;
    }
    if weights > 0.0 {
        camera.with_y(camera.y.min(sum / weights))
    } else {
        camera
    }
}

/// Maps world space to a shadow map of [`SHADOW_SIZE`] that shows `reach` blocks to each side
/// of `center`, as seen from the sun.
pub fn shadow_projection(center: Vec3, sun: Vec3, reach: f32) -> Mat4 {
    let right = sun.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::X);
    let up = right.cross(sun);
    // From a low sun, land looks flat, and shadows are so long that they need finer texels.
    // Still leaves room for hills.
    let high = reach * (sun.y + 0.4 * up.y).min(1.0);
    // Texels stay at the same places in the world when the camera moves.
    let row = |along: Vec3, reach: f32| {
        let texel = 2.0 * reach / SHADOW_SIZE as f32;
        let middle = (center.dot(along) / texel).round() * texel;
        (along / reach).extend(-middle / reach)
    };
    let depth = (-sun).extend(center.dot(sun)) / (2.0 * SHADOW_DEPTH) + Vec4::W * 0.5;
    Mat4::from_cols(row(right, reach), row(up, high), depth, Vec4::W).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Suns from just above the horizon to straight up, all around.
    fn suns() -> impl Iterator<Item = Vec3> {
        [1.0_f32, 5.0, 11.0, 47.0, 89.0, 90.0]
            .into_iter()
            .flat_map(|height| (0..8).map(move |turn| sun(height, turn as f32 * 45.0)))
    }

    fn sun(height: f32, turn: f32) -> Vec3 {
        let (sin, cos) = height.to_radians().sin_cos();
        let (z, x) = turn.to_radians().sin_cos();
        Vec3::new(x * cos, sin, z * cos)
    }

    #[test]
    fn shadows_stay_in_place_when_the_camera_moves() {
        let point = Vec3::new(1010.3, 61.0, 1070.2);
        for sun in suns() {
            for reach in SHADOW_REACH {
                let texel = |center: Vec3| {
                    let place = shadow_projection(center, sun, reach).project_point3(point);
                    // Where in its texel the point is.
                    (place.truncate() * SHADOW_SIZE as f32 / 2.0).to_array()
                };
                let start = Vec3::new(1006.3, 61.6, 1066.4);
                let before = texel(start);
                for step in 1..100 {
                    let after = texel(start + Vec3::new(0.071, 0.013, -0.037) * step as f32);
                    for (a, b) in before.into_iter().zip(after) {
                        let moved = a - b;
                        assert!((moved - moved.round()).abs() < 0.05, "{sun} {moved}");
                    }
                }
            }
        }
    }

    #[test]
    fn shadow_maps_reach_far_enough() {
        let center = Vec3::new(1000.0, 60.0, 1000.0);
        for sun in suns() {
            for reach in SHADOW_REACH {
                let map = shadow_projection(center, sun, reach);
                for around in suns().flat_map(|direction| [direction, -direction]) {
                    // On level ground and on hills.
                    let around = Vec3::new(1.0, 0.3, 1.0) * around;
                    let place = map.project_point3(center + around * reach * 0.99);
                    assert!(place.truncate().abs().max_element() < 1.0, "{sun} {around}");
                }
            }
            // Loaded land is never beyond the ends, however far away what throws a shadow is.
            let map = shadow_projection(center, sun, SHADOW_REACH[1]);
            let far = VIEW_DISTANCE + 3.0 * CHUNK_SIZE as f32;
            for corner in 0..8 {
                let part = |bit: i32| (corner >> bit & 1) as f32;
                let at = Vec3::new(
                    center.x + far * (2.0 * part(0) - 1.0),
                    WORLD_HEIGHT as f32 * part(1),
                    center.z + far * (2.0 * part(2) - 1.0),
                );
                let depth = map.project_point3(at).z;
                assert!(depth > 0.0 && depth < 1.0, "{sun} {at}: {depth}");
            }
            // What is nearer to the sun is in front.
            let depth = |point| map.project_point3(point).z;
            assert!(depth(center + sun) < depth(center));
        }
    }

    #[test]
    fn a_camera_high_up_sees_shadows_on_the_land_below() {
        // Hills between 60 and 90 high.
        let tops = || {
            (0..400).map(|part| {
                let (x, z) = ((part % 20) as f32, (part / 20) as f32);
                Vec3::new(x * 32.0, 75.0 + 15.0 * (x + z).sin(), z * 32.0)
            })
        };
        let low = Vec3::new(300.0, 62.0, 300.0);
        assert_eq!(shadow_center(low, tops()), low);
        let mut last = shadow_center(low.with_y(500.0), tops());
        for step in 1..500 {
            let camera = Vec3::new(300.0 + 0.1 * step as f32, 500.0, 300.0);
            let center = shadow_center(camera, tops());
            assert_eq!(center.xz(), camera.xz());
            assert!(center.y > 60.0 && center.y < 90.0);
            assert!((center.y - last.y).abs() < 0.2);
            last = center;
        }
        // No land yet.
        assert_eq!(shadow_center(low, std::iter::empty()), low);
    }

    #[test]
    fn shadows_fade_from_one_direction_to_the_next() {
        // 3 degrees a minute, at 60 frames a second.
        let speed = 3.0_f32.to_radians() / 3600.0;
        for height in [5.0_f32, 11.0, 47.0] {
            let at = |frame: i32| sun(height + (speed * frame as f32).to_degrees(), 30.0);
            let mut steps = ShadowSteps::new(at(0));
            let mut changes = 0;
            for frame in 1..5000 {
                let before = (steps.new, steps.old, steps.part);
                steps.follow(at(frame));
                if steps.new == before.0 {
                    let faded = steps.part - before.2;
                    assert!((0.0..0.1).contains(&faded), "{height} {faded}");
                } else {
                    // The shadows of the direction before are still almost all there is.
                    assert_eq!((steps.old, steps.part), (before.0, 0.0));
                    assert!(changes == 0 || before.2 > 0.9);
                    changes += 1;
                }
                // The shadow of something 10 high is less than half a block off.
                let tip = |sun: Vec3| -10.0 * sun / sun.y;
                assert!(tip(steps.new).distance(tip(at(frame))) < 0.4);
            }
            assert!(changes > 2, "{height}: {changes}");
        }
    }

    #[test]
    fn a_fast_or_resting_sun_needs_only_one_direction() {
        let mut steps = ShadowSteps::new(sun(11.0, 0.0));
        for degree in (11..90).step_by(6) {
            let sun = sun(degree as f32, 0.0);
            for _ in 0..3 {
                steps.follow(sun);
                assert_eq!((steps.new, steps.part), (sun, 1.0), "{degree}");
            }
        }
    }
}
