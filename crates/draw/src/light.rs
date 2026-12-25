//! Where light comes from, its colors, and the maps for shadows. Makes no graphics calls.

use bytemuck::{Pod, Zeroable};
use game_core::clock::Clock;
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::{DVec3, Mat4, Vec3, Vec3Swizzles, Vec4};

use crate::region::Region;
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
/// The shader blurs the edges of shadows, and looks at most this far beside each place.
const SHADOW_BLUR: f32 = 1.0;

/// The light at one time of the day.
#[derive(Clone, Copy, Debug)]
pub struct Daylight {
    /// To the sun, with a length of 1. Below the horizon at night.
    pub(crate) direction: Vec3,
    /// How strong the light of the sun is, from 0 to 1. It fades out as the sun comes to the
    /// horizon, and with it the shadows and all else that depends on where the sun is.
    pub(crate) direct: f32,
    pub(crate) colors: Colors,
}

/// What the height of the sun decides. All colors are linear.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Colors {
    /// What sunlight and shade do to colors.
    pub sunlit: Vec3,
    pub shade: Vec3,
    /// Added to shade for what faces up, when there is little or no sun. Throws no shadows.
    pub above: Vec3,
    /// What everything far away tends to.
    pub haze: Vec3,
    /// The sky just above the ground and high up.
    pub horizon: Vec3,
    pub zenith: Vec3,
    /// The sky around a low sun, and how much of it there is.
    pub glow: Vec3,
    pub glow_part: f32,
    pub sun: Vec3,
    pub cloud: Vec3,
    /// The lower part of clouds.
    pub cloud_foot: Vec3,
    /// How bright ink is, where 1 is as on a clear day.
    pub ink: f32,
    /// How well stars can be seen.
    pub stars: f32,
}

impl Colors {
    fn mix(&self, other: &Self, part: f32) -> Self {
        let mut mixed = *self;
        let numbers: &mut [f32] = bytemuck::cast_slice_mut(std::slice::from_mut(&mut mixed));
        let others: &[f32] = bytemuck::cast_slice(std::slice::from_ref(other));
        for (number, other) in numbers.iter_mut().zip(others) {
            *number += (other - *number) * part;
        }
        mixed
    }
}

/// The colors for some heights of the sun in degrees, from low to high.
const COLORS: [(f32, Colors); 7] = [
    (-16.0, NIGHT),
    (-10.0, LATE_DUSK),
    (-5.0, DUSK),
    (0.0, SUNSET),
    (5.0, GOLDEN),
    (13.0, LOW_SUN),
    (22.0, DAY),
];

const DAY: Colors = Colors {
    sunlit: Vec3::new(1.0, 0.97, 0.90),
    shade: Vec3::new(0.50, 0.50, 0.66),
    above: Vec3::ZERO,
    haze: Vec3::new(0.90, 0.80, 0.62),
    horizon: Vec3::new(0.93, 0.83, 0.64),
    zenith: Vec3::new(0.42, 0.66, 0.68),
    glow: Vec3::new(1.0, 0.80, 0.48),
    glow_part: 0.0,
    sun: Vec3::new(1.0, 0.88, 0.50),
    cloud: Vec3::new(0.97, 0.91, 0.78),
    cloud_foot: Vec3::new(0.80, 0.78, 0.70),
    ink: 1.0,
    stars: 0.0,
};

const LOW_SUN: Colors = Colors {
    sunlit: Vec3::new(1.0, 0.92, 0.76),
    shade: Vec3::new(0.47, 0.47, 0.66),
    horizon: Vec3::new(0.93, 0.80, 0.60),
    zenith: Vec3::new(0.40, 0.60, 0.68),
    glow_part: 0.35,
    sun: Vec3::new(1.0, 0.84, 0.44),
    ..DAY
};

const GOLDEN: Colors = Colors {
    sunlit: Vec3::new(1.06, 0.84, 0.52),
    shade: Vec3::new(0.40, 0.37, 0.58),
    haze: Vec3::new(0.86, 0.66, 0.46),
    horizon: Vec3::new(0.88, 0.68, 0.50),
    zenith: Vec3::new(0.32, 0.46, 0.60),
    glow: Vec3::new(0.98, 0.60, 0.27),
    glow_part: 0.8,
    sun: Vec3::new(1.0, 0.82, 0.40),
    cloud: Vec3::new(0.95, 0.78, 0.60),
    cloud_foot: Vec3::new(0.68, 0.54, 0.56),
    ..DAY
};

const SUNSET: Colors = Colors {
    sunlit: Vec3::new(1.0, 0.66, 0.38),
    shade: Vec3::new(0.32, 0.29, 0.46),
    above: Vec3::new(0.13, 0.09, 0.10),
    haze: Vec3::new(0.55, 0.38, 0.38),
    horizon: Vec3::new(0.60, 0.42, 0.44),
    zenith: Vec3::new(0.19, 0.25, 0.43),
    glow: Vec3::new(0.95, 0.38, 0.15),
    glow_part: 0.95,
    sun: Vec3::new(1.0, 0.68, 0.26),
    cloud: Vec3::new(0.66, 0.46, 0.46),
    cloud_foot: Vec3::new(0.42, 0.32, 0.42),
    ink: 0.8,
    stars: 0.0,
};

const DUSK: Colors = Colors {
    shade: Vec3::new(0.18, 0.19, 0.35),
    above: Vec3::new(0.09, 0.09, 0.13),
    haze: Vec3::new(0.24, 0.20, 0.32),
    horizon: Vec3::new(0.27, 0.24, 0.38),
    zenith: Vec3::new(0.075, 0.11, 0.26),
    glow: Vec3::new(0.80, 0.33, 0.22),
    glow_part: 0.8,
    cloud: Vec3::new(0.27, 0.23, 0.36),
    cloud_foot: Vec3::new(0.18, 0.16, 0.29),
    ink: 0.45,
    stars: 0.15,
    ..SUNSET
};

const LATE_DUSK: Colors = Colors {
    shade: Vec3::new(0.11, 0.135, 0.27),
    above: Vec3::new(0.075, 0.09, 0.14),
    haze: Vec3::new(0.10, 0.12, 0.23),
    horizon: Vec3::new(0.135, 0.165, 0.30),
    zenith: Vec3::new(0.035, 0.055, 0.15),
    glow: Vec3::new(0.34, 0.28, 0.36),
    glow_part: 0.65,
    cloud: Vec3::new(0.14, 0.155, 0.28),
    cloud_foot: Vec3::new(0.095, 0.11, 0.22),
    ink: 0.28,
    stars: 0.7,
    ..DUSK
};

const NIGHT: Colors = Colors {
    shade: Vec3::new(0.075, 0.10, 0.215),
    above: Vec3::new(0.065, 0.085, 0.135),
    haze: Vec3::new(0.050, 0.072, 0.155),
    horizon: Vec3::new(0.060, 0.085, 0.18),
    zenith: Vec3::new(0.016, 0.027, 0.085),
    glow: Vec3::new(0.12, 0.15, 0.27),
    glow_part: 0.0,
    cloud: Vec3::new(0.085, 0.105, 0.20),
    cloud_foot: Vec3::new(0.060, 0.078, 0.16),
    ink: 0.18,
    stars: 1.0,
    ..LATE_DUSK
};

impl Daylight {
    /// `sun` is the direction to it, with a length of 1.
    pub(crate) fn new(sun: Vec3) -> Self {
        /// The sun has its full strength from this height, in degrees.
        const FULL: f32 = 3.0;
        let height = sun.y.clamp(-1.0, 1.0).asin().to_degrees();
        let next = COLORS.partition_point(|(at, _)| *at <= height);
        let (low, colors) = COLORS[next.saturating_sub(1)];
        let (high, others) = COLORS[next.min(COLORS.len() - 1)];
        let part = if high > low {
            ((height - low) / (high - low)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let strength = (height / FULL).clamp(0.0, 1.0);
        Self {
            direction: sun,
            direct: strength * strength * (3.0 - 2.0 * strength),
            colors: colors.mix(&others, part),
        }
    }

    /// The light in the world at the time that a clock shows.
    pub fn at(clock: &Clock) -> Self {
        Self::new(DVec3::from(clock.sun()).as_vec3().normalize())
    }
}

/// A clear afternoon.
impl Default for Daylight {
    fn default() -> Self {
        Self::new(Vec3::new(-0.42, 0.68, 0.46).normalize())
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

    /// Follows the sun through a day. There are no steps while the sun gives no light.
    pub fn update(steps: &mut Option<Self>, daylight: &Daylight) {
        if daylight.direct > 0.0 {
            let sun = daylight.direction;
            steps.get_or_insert_with(|| Self::new(sun)).follow(sun);
        } else {
            *steps = None;
        }
    }

    fn follow(&mut self, sun: Vec3) {
        // The lower the sun, the faster its shadows move.
        let step = SHADOW_STEP * sun.y.powi(2).max(0.01);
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
/// of `center`, as seen from the sun, which must be above the horizon.
pub fn shadow_projection(center: Vec3, sun: Vec3, reach: f32) -> Mat4 {
    debug_assert!(sun.y > 0.0, "a sun below the horizon throws no shadows");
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

/// Where something can throw a shadow that is seen. `lit` is what is seen, and `projection`
/// that of the shadow map.
pub fn shadow_region(lit: &Region, projection: &Mat4) -> Region {
    let shown = Region::of_image(projection);
    let to_sun = -projection.row(2).truncate();
    shown.and(lit).grown(SHADOW_BLUR).stretched(to_sun)
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;
    use std::time::Duration;

    use glam::IVec3;

    use super::*;
    use crate::camera::Camera;
    use crate::mesh::hash;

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

    #[test]
    fn there_are_no_shadows_while_the_sun_is_down() {
        let settings = include_str!("../../../data/clock.toml");
        let settings = game_core::clock::Settings::parse(settings).unwrap();
        for date in ["06-21", "09-22", "12-21"] {
            // One step a second.
            let clock = settings.test_clock(date.parse().unwrap(), None, None);
            let mut steps = None;
            let mut without = 0;
            for second in 0..7200 {
                let daylight = Daylight::at(&clock.after(Duration::from_secs(second)));
                ShadowSteps::update(&mut steps, &daylight);
                assert_eq!(steps.is_some(), daylight.direction.y > 0.0);
                match &steps {
                    Some(steps) => assert!(steps.new.y > 0.0 && steps.old.y > 0.0),
                    None => without += 1,
                }
            }
            assert!(without > 1000, "{date}");
        }
    }

    #[test]
    fn light_changes_smoothly_and_fades_from_day_to_night() {
        let numbers = |height: f32| {
            let light = Daylight::new(sun(height, 0.0));
            let colors: [f32; size_of::<Colors>() / 4] = bytemuck::cast(light.colors);
            (light.direct, colors)
        };
        let mut last = numbers(-90.0);
        for step in 1..=1800 {
            let next = numbers(-90.0 + 0.1 * step as f32);
            assert!((next.0 - last.0).abs() < 0.05);
            for (a, b) in last.1.into_iter().zip(next.1) {
                assert!((a - b).abs() < 0.02, "{step}: {a} {b}");
            }
            last = next;
        }

        let light = |height| Daylight::new(sun(height, 0.0));
        assert_eq!((light(-0.1).direct, light(20.0).direct), (0.0, 1.0));
        let shade = |height| light(height).colors.shade.element_sum();
        assert!(shade(-59.0) > 0.1);
        for (dark, light) in [(-59.0, -12.0), (-12.0, -6.0), (-6.0, 0.0), (0.0, 47.0)] {
            assert!(shade(dark) < shade(light));
        }
    }

    #[test]
    fn what_throws_a_shadow_into_the_view_is_never_left_out() {
        let mut state = 0;
        let mut random = |low: f32, high: f32| {
            state += 1;
            low + (high - low) * hash(IVec3::splat(state), 0)
        };
        let (mut from_outside, mut left_out) = (0, 0);
        for _ in 0..20_000 {
            let position = Vec3::new(1000.0, random(20.0, 90.0), -3000.0);
            let camera = Camera::new(position, random(0.0, TAU), random(-1.5, 1.5));
            let image = camera.view_projection(16.0 / 9.0);
            let sun = sun(random(1.0, 90.0), random(0.0, 360.0));
            let map = shadow_projection(position, sun, SHADOW_REACH[random(0.0, 2.0) as usize]);
            let mut place = |reach: f32| {
                let level = Vec3::new(random(-reach, reach), 0.0, random(-reach, reach));
                (position + level).with_y(random(0.0, 80.0))
            };
            let (a, b, low) = (place(128.0), place(128.0), place(90.0));
            let land = [a.min(b), a.max(b)];
            let size = Vec3::from_array([0; 3].map(|_| random(1.0, 17.0)));
            let view = Region::of_image(&image);
            let lit = Region::around([land].into_iter()).unwrap().and(&view);
            let is_kept = shadow_region(&lit, &map).touches([low, low + size]);

            // Follow the light in small steps from many places in the box.
            let is_shown = |projection: &Mat4, at: Vec3| {
                let at = *projection * at.extend(1.0);
                at.x.abs() <= at.w && at.y.abs() <= at.w && at.z >= 0.0
            };
            let is_seen = (0..30).any(|_| {
                let from = low + size * Vec3::from_array([0; 3].map(|_| random(0.0, 1.0)));
                let beside = Vec3::from_array([0; 3].map(|_| random(-0.57, 0.57))) * SHADOW_BLUR;
                (0..300).any(|step| {
                    let at = from + beside - sun * step as f32;
                    at.clamp(land[0], land[1]) == at && is_shown(&image, at) && is_shown(&map, at)
                })
            });
            assert!(
                is_kept || !is_seen,
                "{camera:?} {sun} {land:?} {low} {size}"
            );
            from_outside += u32::from(is_seen && !view.touches([low, low + size]));
            left_out += u32::from(!is_kept);
        }
        assert!(
            from_outside > 100 && left_out > 10_000,
            "{from_outside} {left_out}"
        );
    }
}
