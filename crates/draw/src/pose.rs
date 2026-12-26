//! How a player holds the body: standing, walking or in the air.

use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use game_core::movement::Space;
use game_core::position::BlockPos;
use glam::{Affine3A, Mat3, Quat, Vec2, Vec3};

/// The parts of the body that move as one. Clothes and skin near a joint follow both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Bone {
    Hips,
    Chest,
    Head,
    LeftArm,
    RightArm,
    LeftForearm,
    RightForearm,
    LeftThigh,
    RightThigh,
    LeftShin,
    RightShin,
    LeftFoot,
    RightFoot,
    /// The lower part of a coat in front and behind. Each follows the leg that pushes it.
    HemFront,
    HemBack,
}

pub const BONES: usize = 15;

/// For each bone, how to move what belongs to it from where [`body`](crate::body) puts it.
/// Relative to the feet and before turning to where the player looks.
pub type Bones = [Affine3A; BONES];

// Where the joints of the right side are on the standing body. The left side has -x.
pub const HIP: Vec3 = Vec3::new(0.082, 0.90, 0.0);
pub const KNEE: Vec3 = Vec3::new(0.087, 0.49, -0.006);
pub const ANKLE: Vec3 = Vec3::new(0.090, 0.085, 0.012);
/// Where the foot rolls over the ground.
pub const BALL: Vec3 = Vec3::new(0.090, 0.0, -0.095);
pub const SHOULDER: Vec3 = Vec3::new(0.160, 1.395, 0.004);
pub const ELBOW: Vec3 = Vec3::new(0.197, 1.115, 0.008);
const WAIST: Vec3 = Vec3::new(0.0, 1.02, 0.0);
const NECK: Vec3 = Vec3::new(0.0, 1.49, 0.005);

/// How fast players walk in `data/movement.toml`, in blocks per second. The swing is largest
/// from there on.
const FULL_SPEED: f32 = 4.5;
/// Nobody walks faster than this. Such a position is a jump in the data.
const MAX_SPEED: f32 = 7.0;
/// How long it takes to get most of the way to a new speed or into the air, in seconds.
const EASE: f32 = 0.055;
/// The largest part of a step that goes to the side of the hips. Walking straight sideways needs
/// a little less.
const MAX_SIDEWAYS: f32 = 0.43;
/// Longest time between two frames that counts, so that nothing jumps after a pause.
const MAX_STEP: Duration = Duration::from_millis(100);

/// How someone stands. Everyone does it a little differently.
#[derive(Clone, Copy, Debug)]
pub struct Stance {
    /// Which leg carries more of the body, from -1 for the left one to 1 for the right one.
    weight: f32,
    /// How much the left and the right arm are bent, from 0 to 1.
    arms: [f32; 2],
    /// Where the head is turned to, from -1 for left to 1 for right.
    turn: f32,
}

impl Stance {
    pub fn new(bearing: [u8; 4]) -> Self {
        let [weight, left, right, turn] = bearing.map(|number| f32::from(number) / 255.0);
        let weight = weight * 2.0 - 1.0;
        Self {
            // Nobody stands evenly on both legs, which would look stiff.
            weight: (0.5 + 0.5 * weight.abs()).copysign(weight),
            arms: [left, right],
            turn: turn * 2.0 - 1.0,
        }
    }
}

/// A player's movement over time.
#[derive(Clone, Copy, Debug, Default)]
pub struct Walk {
    last: Option<(Instant, Vec3)>,
    /// How far through two steps, from 0 to 1.
    phase: f32,
    /// Blocks per second to the right and forward, as seen by the player.
    velocity: Vec2,
    /// How much the player takes real steps, from 0 while standing to 1.
    stepping: f32,
    /// How far the hips are turned towards where the player walks, in radians to the right.
    twist: f32,
    /// How much the pose is that of someone in the air, from 0 to 1.
    air: f32,
}

impl Walk {
    /// In the middle of walking at full speed, for pictures.
    pub fn striding(phase: f32) -> Self {
        Self {
            phase,
            velocity: Vec2::Y * FULL_SPEED,
            stepping: 1.0,
            ..Self::default()
        }
    }

    /// Takes in where the player is now.
    pub fn advance(&mut self, now: Instant, feet: Vec3, yaw: f32, in_air: bool) {
        let Some((before, from)) = self.last.replace((now, feet)) else {
            self.air = f32::from(in_air);
            return;
        };
        let elapsed = now.saturating_duration_since(before);
        if elapsed.is_zero() {
            self.last = Some((before, from));
            return;
        }
        let moved = (feet - from) / elapsed.as_secs_f32();
        let (sin, cos) = yaw.sin_cos();
        let velocity = Vec2::new(moved.x * cos + moved.z * sin, moved.x * sin - moved.z * cos)
            .clamp_length_max(MAX_SPEED);

        let seconds = elapsed.min(MAX_STEP).as_secs_f32();
        let part = 1.0 - (-seconds / EASE).exp();
        self.velocity = self.velocity.lerp(velocity, part);
        // Eased too, so that the first step does not start with a jerk.
        let stepping = (velocity.length() / 0.4).min(1.0);
        self.stepping += (stepping - self.stepping) * (1.0 - (-seconds / 0.06).exp());
        self.air += (f32::from(in_air) - self.air) * part;
        self.twist += (wanted_twist(velocity) - self.twist) * (1.0 - (-seconds / 0.09).exp());
        let gait = Gait::at(self.velocity.length());
        let steps = self.velocity.length() * seconds / gait.length;
        self.phase = (self.phase + steps * (1.0 - 0.8 * self.air)).fract();
    }

    pub(crate) fn bones(&self, stance: &Stance) -> Bones {
        let weight = stance.weight;
        let speed = self.velocity.length();
        let gait = Gait::at(speed);
        // Shorter than 1 when almost standing, so that turning back does not jump.
        let direction = self.velocity / speed.max(0.8);
        let ground = 1.0 - self.air;
        // 0 while standing, and 1 at full speed.
        let pace = (speed / FULL_SPEED).min(1.0);
        let walking = self.stepping;
        let still = (1.0 - walking) * ground;
        let around = |turns: f32| (turns * TAU).cos();

        // Lowest while a foot carries the body.
        let bob = -0.022 * pace * around(2.0 * (self.phase - gait.ground / 2.0));
        let shift = Vec3::new(
            0.032 * weight * still
                - 0.012 * walking * ground * around(self.phase - gait.ground / 2.0),
            (bob - 0.018 * pace - 0.004) * ground - 0.003 * still - 0.02 * self.air,
            0.0,
        );
        let swing = around(self.phase) * pace * ground;
        let hips = Quat::from_rotation_y(-self.twist - 0.10 * swing)
            * Quat::from_rotation_z(0.050 * weight * still);
        let hips = joint(Vec3::Y * HIP.y, Vec3::Y * HIP.y + shift, hips);
        // Leans to where it goes.
        let lean = Vec3::new(-direction.y, 0.0, -direction.x) * (0.09 * pace * ground)
            - Vec3::X * 0.05 * self.air;
        let chest = Quat::from_scaled_axis(lean)
            * Quat::from_rotation_y(-0.30 * self.twist + 0.13 * swing)
            * Quat::from_rotation_z(-0.030 * weight * still);
        let chest = joint(WAIST, hips.transform_point3(WAIST), chest);
        let head = Quat::from_rotation_x(-0.02 - 0.03 * pace)
            * Quat::from_rotation_y(-0.24 * stance.turn * still)
            * Quat::from_rotation_z(0.03 * weight * still);
        let head = joint(NECK, chest.transform_point3(NECK), head);

        let mut bones = [Affine3A::IDENTITY; BONES];
        let mut set = |bone: Bone, to: Affine3A| bones[bone as usize] = to;
        set(Bone::Hips, hips);
        set(Bone::Chest, chest);
        set(Bone::Head, head);
        let mut hems = [0.0_f32; 2];
        let turned = Quat::from_rotation_y(-self.twist);
        // Where the feet go, as the hips see it. While the hips swing round to a new direction,
        // that can be straight sideways, where the legs would come out of a coat.
        let mut way_of_hips = turned.inverse() * Vec3::new(direction.x, 0.0, -direction.y);
        way_of_hips.x = way_of_hips.x.clamp(-MAX_SIDEWAYS, MAX_SIDEWAYS);
        let way = turned * way_of_hips;
        for side in [-1.0, 1.0_f32] {
            let phase = (self.phase + if side < 0.0 { 0.0 } else { 0.5 }).fract();
            let on_side = |place: Vec3| place * Vec3::new(side, 1.0, 1.0);

            // The place where the foot rolls moves back as fast as the body moves on, so that
            // it stays at one place on the ground.
            let step = gait.step(phase);
            let stand = turned * (on_side(BALL) * Vec3::new(1.0 - 0.45 * pace, 1.0, 1.0));
            let along = way * step.along * walking * ground;
            let hang = turned * Vec3::new(0.0, 0.10 + 0.05 * side, 0.07 * side) * self.air;
            // The foot with less weight is a little ahead while standing.
            let ahead = Vec3::Z * 0.045 * weight * side * still;
            let ball = stand + along + hang + ahead + Vec3::Y * step.up * walking * ground;
            // The foot rolls the other way when walking back.
            let pitch = step.pitch * -way_of_hips.z * walking * ground - 0.45 * self.air;
            let out = 0.15 - 0.10 * weight * side;
            let toe_out = -side * out * (1.0 - 0.8 * walking);
            let foot = turned * Quat::from_rotation_y(toe_out) * Quat::from_rotation_x(pitch);
            let ankle = ball + foot * (on_side(ANKLE) - on_side(BALL));
            let hip = hips.transform_point3(on_side(HIP));
            let facing = turned * Quat::from_rotation_y(toe_out * 0.6) * Vec3::NEG_Z;
            let [(thigh, knee), (shin, ankle)] =
                reach(hip, ankle, facing, [HIP, KNEE, ANKLE].map(on_side));
            let [thigh_bone, shin_bone, foot_bone, arm_bone, forearm_bone] = if side < 0.0 {
                [
                    Bone::LeftThigh,
                    Bone::LeftShin,
                    Bone::LeftFoot,
                    Bone::LeftArm,
                    Bone::LeftForearm,
                ]
            } else {
                [
                    Bone::RightThigh,
                    Bone::RightShin,
                    Bone::RightFoot,
                    Bone::RightArm,
                    Bone::RightForearm,
                ]
            };
            let to_knee = turned.inverse() * (knee - hip);
            let raised = (-to_knee.z).atan2(-to_knee.y);
            hems = [hems[0].max(raised), hems[1].min(raised)];
            set(thigh_bone, joint(on_side(HIP), hip, thigh));
            set(shin_bone, joint(on_side(KNEE), knee, shin));
            set(foot_bone, joint(on_side(ANKLE), ankle, foot));

            let bent = stance.arms[usize::from(side > 0.0)];
            // Each arm swings with the leg of the other side. Less when walking sideways.
            let with = direction.y * (0.4 + 0.6 * pace) * walking * ground;
            let forward = around(phase + 0.5 - 0.03) * with;
            let swing = 0.47 * forward - 0.14 * pace * ground - (0.06 + 0.05 * bent) * still;
            let away = 0.02 + 0.03 * still + 0.05 * pace + 0.30 * self.air;
            let arm = chest_rotation(&chest)
                * Quat::from_rotation_z(side * away)
                * Quat::from_rotation_x(swing + 0.15 * self.air);
            let bend = 0.20
                + (0.13 + 0.30 * bent) * still
                + ground * pace * 0.62
                + 0.16 * forward.max(-0.6)
                + 0.45 * self.air;
            let inward = Quat::from_rotation_y(side * (0.12 + 0.15 * still + 0.25 * pace));
            let shoulder = chest.transform_point3(on_side(SHOULDER));
            let upper = joint(on_side(SHOULDER), shoulder, arm);
            let elbow = upper.transform_point3(on_side(ELBOW));
            set(arm_bone, upper);
            set(
                forearm_bone,
                joint(
                    on_side(ELBOW),
                    elbow,
                    arm * inward * Quat::from_rotation_x(bend),
                ),
            );
        }
        let waist = Vec3::Y * HIP.y;
        for (bone, raised) in [Bone::HemFront, Bone::HemBack].into_iter().zip(hems) {
            let turn = Quat::from_rotation_y(-self.twist) * Quat::from_rotation_x(0.88 * raised);
            set(bone, joint(waist, hips.transform_point3(waist), turn));
        }
        bones
    }
}

/// How far one step goes at this speed, in blocks.
pub fn step_length(speed: f32) -> f32 {
    Gait::at(speed).length / 2.0
}

/// Half of the width of a player, or a little less.
const SIDE: f32 = 0.29;

/// Where to draw someone with their feet here. On a slope, players stand with the highest edge of
/// their feet, so that the middle would hang in the air.
pub fn on_slope(feet: Vec3, space: impl Fn(BlockPos) -> Space) -> Vec3 {
    /// Half of the width of a foot.
    const FOOT: f32 = 0.08;
    /// Higher above the ground than this, nothing changes.
    const CLOSE: f32 = 0.3;
    let ground = |side: f32| {
        let [low, high] =
            [-1.0, 0.01].map(|up| (feet + Vec3::new(-side, up, -side)).floor().as_ivec3());
        let last = (feet + side).floor().as_ivec3();
        let mut top = f32::MIN;
        for y in low.y..=high.y {
            for z in low.z..=last.z {
                for x in low.x..=last.x {
                    let inside = |at: f32, block: i32| {
                        [-side, side].map(|by| f64::from(at + by - block as f32))
                    };
                    let height = match BlockPos::new(x, y, z).map(&space) {
                        Some(Space::Solid) => 1.0,
                        Some(Space::Slope(slope)) => {
                            let reach = slope.reach(inside(feet.x, x), inside(feet.z, z));
                            reach.map_or(0.0, |[_, top]| top)
                        }
                        _ => continue,
                    };
                    top = top.max(y as f32 + height as f32);
                }
            }
        }
        top
    };
    let edge = ground(SIDE);
    let down = edge - ground(FOOT);
    // Steps between whole blocks are higher.
    if down > SIDE {
        return feet;
    }
    let near = 1.0 - ((feet.y - edge) / CLOSE).clamp(0.0, 1.0);
    feet - Vec3::Y * down * near
}

/// Whether nothing solid is close under any part of a player's feet.
pub fn is_in_air(feet: Vec3, is_solid: impl Fn(BlockPos) -> bool) -> bool {
    /// Less than this is a step down, not a fall.
    const CLOSE: f32 = 0.3;
    let is_ground = |x: f32, z: f32| {
        let below = (feet + Vec3::new(x, -CLOSE, z)).floor().as_ivec3();
        BlockPos::new(below.x, below.y, below.z).is_none_or(&is_solid)
    };
    let corners = [(-SIDE, -SIDE), (-SIDE, SIDE), (SIDE, -SIDE), (SIDE, SIDE)];
    !corners.iter().any(|&(x, z)| is_ground(x, z))
}

/// How far the hips turn for a direction of walking. People walk back only when they mostly
/// go back. The borders are not at straight sideways, where the hips would turn to and fro.
fn wanted_twist(velocity: Vec2) -> f32 {
    if velocity.length() < 0.3 {
        return 0.0;
    }
    let angle = velocity.x.atan2(velocity.y);
    let back = angle.abs() > 110.0_f32.to_radians();
    let from_front = if back {
        angle - PI.copysign(angle)
    } else {
        angle
    };
    from_front * 0.72
}

/// How people walk at one speed.
struct Gait {
    /// How far two steps go, in blocks.
    length: f32,
    /// The part of the time that each foot is on the ground.
    ground: f32,
    /// How high a foot is lifted, in blocks.
    lift: f32,
    pace: f32,
}

/// Where a foot is, compared to standing.
struct Step {
    along: f32,
    up: f32,
    /// Toes up, in radians.
    pitch: f32,
}

impl Gait {
    fn at(speed: f32) -> Self {
        let pace = (speed / FULL_SPEED).min(1.5);
        Self {
            length: 0.95 + 1.45 * pace,
            ground: 0.62 - 0.34 * pace.min(1.0),
            lift: 0.05 + 0.17 * pace.min(1.0),
            pace: pace.min(1.0),
        }
    }

    /// Where a foot is at a time in two steps. It touches the ground at 0.
    fn step(&self, phase: f32) -> Step {
        let reach = self.length * self.ground;
        // Lands closer to the body than it leaves the ground.
        let (front, back) = (0.44 * reach, -0.56 * reach);
        if phase < self.ground {
            let part = phase / self.ground;
            Step {
                along: front + (back - front) * part,
                up: 0.0,
                pitch: 0.22 * self.pace * (1.0 - part * 5.0).max(0.0)
                    - (0.35 + 0.45 * self.pace) * smooth((part - 0.5) * 2.0),
            }
        } else {
            let part = (phase - self.ground) / (1.0 - self.ground);
            let raised = 0.35 + 0.45 * self.pace;
            Step {
                along: back + (front - back) * smooth(part),
                up: self.lift * (PI * part.powf(0.8)).sin(),
                pitch: -raised + (raised + 0.22 * self.pace) * smooth(part * 1.15)
                    - 0.35 * self.pace * (PI * part).sin() * (1.0 - part),
            }
        }
    }
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Moves a joint from its place on the standing body to `to`, and turns around it.
pub fn joint(from: Vec3, to: Vec3, turn: Quat) -> Affine3A {
    Affine3A::from_rotation_translation(turn, to - turn * from)
}

fn chest_rotation(chest: &Affine3A) -> Quat {
    Quat::from_mat3a(&chest.matrix3)
}

/// Bends a leg so that it goes from the hip to the ankle, with the knee towards `facing`.
/// Returns the turn of the thigh and the place of the knee, and the turn of the shin and the
/// place of the ankle, which is nearer than asked for if the leg is too short.
fn reach(hip: Vec3, ankle: Vec3, facing: Vec3, rest: [Vec3; 3]) -> [(Quat, Vec3); 2] {
    let [thigh, shin] = [rest[0].distance(rest[1]), rest[1].distance(rest[2])];
    let away = (ankle - hip).clamp_length_max((thigh + shin) * 0.998);
    let length = away.length();
    let along = away / length;
    let cos = (thigh * thigh + length * length - shin * shin) / (2.0 * thigh * length);
    let cos = cos.clamp(-1.0, 1.0);
    let to_front = (facing - along * facing.dot(along)).normalize_or(Vec3::NEG_Z);
    let knee = hip + thigh * (along * cos + to_front * (1.0 - cos * cos).sqrt());
    let ankle = hip + away;
    let turn = |from: Vec3, to: Vec3, rest_from: Vec3, rest_to: Vec3| {
        let rest = basis(rest_from - rest_to, Vec3::NEG_Z);
        Quat::from_mat3(&(basis(from - to, facing) * rest.transpose()))
    };
    [
        (turn(hip, knee, rest[0], rest[1]), knee),
        (turn(knee, ankle, rest[1], rest[2]), ankle),
    ]
}

/// Axes with y along `up` and negative z as close to `forward` as possible.
fn basis(up: Vec3, forward: Vec3) -> Mat3 {
    let y = up.normalize();
    let x = forward.cross(y).normalize_or(Vec3::X);
    Mat3::from_cols(x, y, x.cross(y))
}

#[cfg(test)]
mod tests {
    use game_core::slope::{Role, Slope};

    use super::*;
    use crate::people::PEOPLE;

    const STANCE: Stance = Stance {
        weight: 0.8,
        arms: [0.9, 0.2],
        turn: 1.0,
    };
    const FRAME: Duration = Duration::from_millis(10);

    /// Someone who moves over level ground and looks north.
    struct Walker {
        walk: Walk,
        now: Instant,
        feet: Vec3,
        in_air: bool,
    }

    impl Walker {
        fn new() -> Self {
            let mut walker = Self {
                walk: Walk::default(),
                now: Instant::now(),
                feet: Vec3::ZERO,
                in_air: false,
            };
            walker.go(Vec3::ZERO);
            walker
        }

        /// Moves for one frame, with a speed in blocks per second.
        fn go(&mut self, velocity: Vec3) -> Bones {
            self.now += FRAME;
            self.feet += velocity * FRAME.as_secs_f32();
            self.walk.advance(self.now, self.feet, 0.0, self.in_air);
            self.walk.bones(&STANCE)
        }

        /// Where the balls of both feet are in the world.
        fn balls(&self, bones: &Bones) -> [Vec3; 2] {
            [(Bone::LeftFoot, -1.0), (Bone::RightFoot, 1.0)].map(|(foot, side)| {
                let ball = BALL * Vec3::new(side, 1.0, 1.0);
                self.feet + bones[foot as usize].transform_point3(ball)
            })
        }
    }

    /// How far the end of any limb moves from one pose to the next.
    fn difference(a: &Bones, b: &Bones) -> f32 {
        let hand = Vec3::new(0.2, 0.75, 0.0);
        let left = |place: Vec3| place * Vec3::new(-1.0, 1.0, 1.0);
        let ends = [
            (Bone::Head, Vec3::new(0.0, 1.7, -0.1)),
            (Bone::LeftForearm, left(hand)),
            (Bone::RightForearm, hand),
            (Bone::LeftThigh, left(KNEE)),
            (Bone::RightThigh, KNEE),
            (Bone::LeftFoot, left(BALL)),
            (Bone::RightFoot, BALL),
        ];
        (ends.into_iter())
            .map(|(bone, end)| {
                let place = |bones: &Bones| bones[bone as usize].transform_point3(end);
                place(a).distance(place(b))
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn feet_on_the_ground_do_not_slide() {
        for (velocity, what) in [
            (Vec3::NEG_Z * 4.5, "forward"),
            (Vec3::NEG_Z * 1.5, "slowly"),
            (Vec3::Z * 4.5, "back"),
            (Vec3::X * 4.5, "to the right"),
            (Vec3::new(-3.2, 0.0, 3.2), "back to the left"),
        ] {
            let mut walker = Walker::new();
            for _ in 0..100 {
                walker.go(velocity);
            }
            let bones = walker.go(velocity);
            let mut before = walker.balls(&bones);
            let mut on_ground = 0;
            for _ in 0..200 {
                let bones = walker.go(velocity);
                let balls = walker.balls(&bones);
                for (from, to) in before.into_iter().zip(balls) {
                    if from.y.max(to.y) < 0.002 {
                        on_ground += 1;
                        let slid = from.distance(to) / FRAME.as_secs_f32();
                        assert!(slid < 0.25, "{what}: {slid} blocks per second");
                    }
                }
                before = balls;
            }
            assert!(on_ground > 50, "{what}: {on_ground}");
        }
    }

    #[test]
    fn everyone_stands_differently_with_both_feet_on_the_ground() {
        let mut poses: Vec<Bones> = Vec::new();
        for number in 0..100 {
            let name = format!("Name {number}");
            let stance = Stance::new(PEOPLE.look_of(&name).bearing);
            let walker = Walker::new();
            let bones = walker.walk.bones(&stance);
            for ball in walker.balls(&bones) {
                assert!(ball.y.abs() < 0.002, "{name}: {ball}");
            }
            let place = |bone: Bone, place: Vec3| bones[bone as usize].transform_point3(place);
            for (arm, side) in [(Bone::LeftForearm, -1.0), (Bone::RightForearm, 1.0)] {
                let [elbow, wrist] = [ELBOW, Vec3::new(ELBOW.x, 0.86, ELBOW.z)]
                    .map(|at| place(arm, at * Vec3::new(side, 1.0, 1.0)));
                // The elbow is bent, so the hand is a little in front of it.
                assert!(wrist.z < elbow.z - 0.01, "{name}");
            }
            poses.push(bones);
        }
        // Two people can happen to stand alike, but hardly ever do.
        let pairs = poses.iter().zip(poses.iter().skip(1));
        let alike = pairs.filter(|(a, b)| difference(a, b) < 0.02).count();
        assert!(alike <= 5, "{alike}");
    }

    #[test]
    fn people_settle_within_a_moment_of_stopping() {
        let mut walker = Walker::new();
        let standing = walker.walk.bones(&STANCE);
        for frames in 60..90 {
            for _ in 0..frames {
                walker.go(Vec3::NEG_Z * 4.5);
            }
            let mut bones = walker.walk.bones(&STANCE);
            assert!(difference(&bones, &standing) > 0.1);
            for _ in 0..25 {
                bones = walker.go(Vec3::ZERO);
            }
            let left = difference(&bones, &standing);
            assert!(left < 0.03, "{left}");
        }
    }

    #[test]
    fn nobody_snaps_between_poses() {
        let mut walker = Walker::new();
        let mut before = walker.go(Vec3::ZERO);
        let mut check = |walker: &mut Walker, velocity: Vec3, frames: u32| {
            for _ in 0..frames {
                let bones = walker.go(velocity);
                let moved = difference(&before, &bones);
                assert!(moved < 0.18, "{velocity}: {moved}");
                before = bones;
            }
        };
        for velocity in [
            Vec3::NEG_Z * 4.5,
            Vec3::X * 4.5,
            Vec3::Z * 4.5,
            Vec3::ZERO,
            Vec3::NEG_X * 4.5,
            Vec3::new(3.2, 0.0, 3.2),
        ] {
            check(&mut walker, velocity, 37);
        }
        // The server put the player somewhere else.
        check(&mut walker, Vec3::ZERO, 50);
        check(&mut walker, Vec3::new(50_000.0, 0.0, 0.0), 1);
        check(&mut walker, Vec3::ZERO, 50);
    }

    #[test]
    fn nobody_snaps_when_taking_off_or_landing() {
        for velocity in [Vec3::ZERO, Vec3::NEG_Z * 4.5, Vec3::X * 4.5] {
            let mut walker = Walker::new();
            let mut before = walker.go(velocity);
            // On the ground, in the air, and on the ground again.
            for frame in 0..180 {
                walker.in_air = (60..120).contains(&frame);
                let bones = walker.go(velocity);
                let moved = difference(&before, &bones);
                assert!(moved < 0.15, "{velocity}, frame {frame}: {moved}");
                before = bones;
            }
        }
    }

    #[test]
    fn arms_swing_against_the_legs() {
        let bones = Walk::striding(0.0).bones(&STANCE);
        let ahead = |bone: Bone, place: Vec3| -bones[bone as usize].transform_point3(place).z;
        let right = Vec3::new(0.2, 0.8, 0.0);
        let left = right * Vec3::new(-1.0, 1.0, 1.0);
        let left_leg = ahead(Bone::LeftFoot, ANKLE) > ahead(Bone::RightFoot, ANKLE);
        let left_arm = ahead(Bone::LeftForearm, left) > ahead(Bone::RightForearm, right);
        assert!(left_leg != left_arm);
    }

    #[test]
    fn someone_is_in_the_air_only_far_above_solid_ground() {
        // Solid up to 5, with a step at 6 from x = 10.
        let solid = |pos: BlockPos| pos.y() < 5 || (pos.x() >= 10 && pos.y() < 6);
        let in_air = |x: f32, y: f32| is_in_air(Vec3::new(x, y, 3.5), solid);
        assert!(!in_air(5.5, 5.0));
        assert!(!in_air(5.5, 5.2));
        assert!(in_air(5.5, 5.9));
        // One foot is over the step.
        assert!(!in_air(9.8, 6.0));
        assert!(in_air(9.6, 6.0));
        // Between two positions, someone can be a little inside a step.
        assert!(!in_air(10.5, 5.6));
    }

    #[test]
    fn people_on_a_slope_stand_on_it() {
        // Flat at 5, then steps up to the east from x = 10, and a cliff at x = 20.
        let slope = Slope::new(|[x, y, _]| match x == y {
            true => Role::Slope(0.7),
            false => Role::Empty,
        });
        let slope = slope.unwrap();
        let space = |pos: BlockPos| {
            let step = 5 + pos.x() as i32 - 10;
            match (pos.y() as i32, pos.x()) {
                (y, 10..20) if y == step => Space::Slope(slope),
                (y, x) if y < 5 || x >= 10 && y < step => Space::Solid,
                _ => Space::Free,
            }
        };
        assert_eq!([0.0, 1.0].map(|x| slope.height(x, 0.5)), [0.0, 1.0]);
        let drawn = |x: f32, y: f32| on_slope(Vec3::new(x, y, 3.5), space).y;

        assert_eq!(drawn(5.5, 5.0), 5.0);
        // The box stands with its higher edge, and the feet in the middle.
        for x in [12.5, 13.0, 14.9] {
            let feet = 5.0 + x - 10.0 + 0.3;
            let left = drawn(x, feet) - (feet - 0.3);
            assert!((0.0..0.1).contains(&left), "{x}: {left}");
            // Not in a jump.
            assert_eq!(drawn(x, feet + 1.0), feet + 1.0);
        }
        // Never a jolt on the way up from the flat ground.
        let mut last = 5.0;
        for step in 0..600 {
            let x = 8.0 + step as f32 * 0.01;
            let feet = 5.0 + (x + 0.3 - 10.0).max(0.0);
            let height = drawn(x, feet);
            assert!(
                (-0.001..0.03).contains(&(height - last)),
                "{x}: {last} {height}"
            );
            last = height;
        }
        // On the edge of a whole block, people stay as high as it is.
        let cliff = |pos: BlockPos| match pos.y() < 5 || pos.x() >= 10 && pos.y() < 6 {
            true => Space::Solid,
            false => Space::Free,
        };
        assert_eq!(on_slope(Vec3::new(9.8, 6.0, 3.5), cliff).y, 6.0);
    }
}
