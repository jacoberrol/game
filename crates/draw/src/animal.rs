//! The animals of herds, which are sheep, and the wool that flies when they are shorn. Made from the same tubes and balls as
//! people, and moved by the same bones. All sizes are in blocks, for one that stands at 0 and looks
//! along negative z.

use std::f32::consts::TAU;

use game_core::catalog::Color;
use glam::{Affine3A, Quat, Vec3};

use crate::body::{
    Builder, Corner, Paint, Pattern, Ring, Weights, between, mirror, only, step, tube,
};
use crate::pose::{BONES, Bone, Bones, joint};

const WOOL: Color = Color([0xf3, 0xe9, 0xd3]);
const FACE: Color = Color([0x4a, 0x3d, 0x40]);
const HOOF: Color = Color([0x2b, 0x25, 0x29]);

/// How tall one is, with its ears.
pub const HEIGHT: f32 = 1.15;
/// The middle of the head.
pub const HEAD: Vec3 = Vec3::new(0.0, 0.87, -0.68);
/// How far it reaches from the middle at most, also with its head down.
pub const REACH: f32 = 1.1;

/// Where the neck and the head turn.
const NECK: Vec3 = Vec3::new(0.0, 0.72, -0.36);
const NAPE: Vec3 = Vec3::new(0.0, 0.92, -0.57);
/// Where the legs on the right turn: the front one and the hind one.
const LEGS: [[f32; 2]; 2] = [[0.125, -0.25], [0.125, 0.27]];
const SHOULDER: f32 = 0.60;
const KNEE: f32 = 0.27;

/// How one animal of a herd holds itself.
#[derive(Clone, Copy, Debug)]
pub struct Bearing {
    /// Compared to the others.
    pub size: f32,
    /// Where the head is turned to, from -1 for left to 1 for right.
    pub turn: f32,
    /// How far the head is down in the grass, from 0 to 1.
    pub grazing: f32,
    /// How far through two steps, from 0 to 1.
    pub phase: f32,
    /// How large the steps are, from 0 while standing to 1.
    pub pace: f32,
}

impl Bearing {
    /// Before turning to where the animal looks.
    pub(crate) fn bones(&self) -> Bones {
        let bob = Vec3::Y * 0.012 * self.pace * (self.phase * 2.0 * TAU).cos();
        // The shoulders go down a little with the head.
        let body = Quat::from_rotation_x(-0.05 * self.grazing);
        let body = joint(Vec3::Y * SHOULDER, Vec3::Y * SHOULDER + bob, body);
        let neck =
            Quat::from_rotation_y(-0.35 * self.turn) * Quat::from_rotation_x(-1.70 * self.grazing);
        let lower = Vec3::NEG_Y * 0.05 * self.grazing;
        let neck = joint(NECK, body.transform_point3(NECK) + lower, neck);
        let head =
            Quat::from_rotation_y(-0.75 * self.turn) * Quat::from_rotation_x(-0.75 * self.grazing);
        let head = joint(NAPE, neck.transform_point3(NAPE), head);

        let mut bones = [Affine3A::IDENTITY; BONES];
        let mut set = |bone: Bone, to: Affine3A| bones[bone as usize] = to;
        set(Bone::Hips, body);
        set(Bone::Chest, neck);
        set(Bone::Head, head);
        for (end, [x, z]) in LEGS.into_iter().enumerate() {
            for side in [-1.0, 1.0] {
                let [upper, lower] = leg(end, side);
                // One after the other: hind and front on the left, then on the right.
                let later = 0.25 * (1 - end) as f32 + if side < 0.0 { 0.0 } else { 0.5 };
                let turn = (self.phase + later) * TAU;
                let swing = Quat::from_rotation_x(0.42 * self.pace * turn.sin());
                let bent = -0.75 * self.pace * turn.cos().max(0.0);
                let [hip, knee] = [SHOULDER, KNEE].map(|y| Vec3::new(x * side, y, z));
                let thigh = joint(hip, body.transform_point3(hip), swing);
                set(upper, thigh);
                let shin = swing * Quat::from_rotation_x(bent);
                set(lower, joint(knee, thigh.transform_point3(knee), shin));
            }
        }
        bones
    }
}

/// The bones of a leg, which are the arms of people in front. `end` is 0 there and 1 behind.
fn leg(end: usize, side: f32) -> [Bone; 2] {
    match (end, side < 0.0) {
        (0, true) => [Bone::LeftArm, Bone::LeftForearm],
        (0, false) => [Bone::RightArm, Bone::RightForearm],
        (_, true) => [Bone::LeftThigh, Bone::LeftShin],
        (_, false) => [Bone::RightThigh, Bone::RightShin],
    }
}

/// The triangles of an animal. `detail` is 1 up close and less far away.
pub fn mesh(detail: f32) -> (Vec<Corner>, Vec<u16>) {
    let mut builder = Builder::new(detail);
    add_head(&mut builder);
    add_legs(&mut builder);
    add_wool(&mut builder);
    builder.finish()
}

/// The triangles of a flake of wool, about one block large.
pub fn flake(detail: f32) -> (Vec<Corner>, Vec<u16>) {
    let mut builder = Builder::new(detail);
    let flake = [
        [0.0, 0.0, -0.25, 0.30, 0.22, 0.22],
        [0.0, 0.0, 0.0, 0.38, 0.26, 0.26],
        [0.0, 0.0, 0.25, 0.28, 0.20, 0.20],
    ];
    add_fleece(
        &mut builder,
        Pattern::Plain,
        [14, 16],
        (&flake, [0.15, 0.15]),
        (7, 0.24),
        |_| only(Bone::Hips),
    );
    builder.finish()
}

fn head(_: Vec3) -> Weights {
    only(Bone::Head)
}

/// From the body over the neck to the head.
fn neck(at: Vec3) -> Weights {
    if at.z > -0.47 {
        between(Bone::Hips, Bone::Chest, step(-0.33, -0.47, at.z))
    } else {
        between(Bone::Chest, Bone::Head, step(-0.50, -0.62, at.z))
    }
}

fn add_head(builder: &mut Builder) {
    let face = Paint::new(FACE, Pattern::Plain);
    // From the muzzle to the back.
    let skull = [
        [0.0, 0.795, -0.820, 0.062, 0.050, 0.052],
        [0.0, 0.830, -0.770, 0.070, 0.062, 0.062],
        [0.0, 0.880, -0.690, 0.095, 0.088, 0.086],
        [0.0, 0.920, -0.600, 0.098, 0.090, 0.092],
    ];
    builder.tube([20, 22], &face, head, (&skull, [0.034, 0.060], 0.90));
    for side in [-1.0, 1.0] {
        let ear = [
            [0.090, 0.930, -0.640, 0.018, 0.028, 0.028],
            [0.210, 0.935, -0.640, 0.024, 0.054, 0.050],
            [0.310, 0.875, -0.630, 0.016, 0.034, 0.032],
        ];
        builder.tube(
            [12, 12],
            &face,
            head,
            (&mirror(&ear, side), [0.01, 0.025], 1.0),
        );
    }
}

fn add_legs(builder: &mut Builder) {
    let [face, hoof] = [FACE, HOOF].map(|color| Paint::new(color, Pattern::Plain));
    for (end, [x, z]) in LEGS.into_iter().enumerate() {
        for side in [-1.0, 1.0] {
            let [upper, lower] = leg(end, side);
            let bends = |at: Vec3| between(lower, upper, step(KNEE - 0.05, KNEE + 0.05, at.y));
            let x = x * side;
            let shank = [
                [x, 0.050, z, 0.031, 0.032, 0.032],
                [x, 0.160, z, 0.030, 0.031, 0.031],
                [x, KNEE, z, 0.036, 0.038, 0.038],
                [x, 0.410, z, 0.034, 0.036, 0.036],
            ];
            builder.tube([18, 14], &face, bends, (&shank, [0.01, 0.02], 1.0));
            let foot = [
                [x, 0.012, z - 0.010, 0.040, 0.046, 0.038],
                [x, 0.070, z - 0.002, 0.034, 0.037, 0.034],
            ];
            builder.tube(
                [8, 14],
                &hoof,
                |_| only(lower),
                (&foot, [0.010, 0.008], 0.8),
            );
        }
    }
}

fn add_wool(builder: &mut Builder) {
    let body = [
        [0.0, 0.690, -0.330, 0.220, 0.205, 0.205],
        [0.0, 0.670, -0.190, 0.295, 0.265, 0.270],
        [0.0, 0.665, 0.030, 0.325, 0.290, 0.290],
        [0.0, 0.670, 0.250, 0.305, 0.280, 0.270],
        [0.0, 0.685, 0.390, 0.225, 0.210, 0.210],
    ];
    add_fleece(
        builder,
        Pattern::Wool,
        [96, 110],
        (&body, [0.12, 0.12]),
        (38, 0.160),
        neck,
    );
    // From the shoulders over the neck to the forehead, in one piece. The face looks out of it.
    let head = [
        [0.0, 0.770, -0.330, 0.150, 0.150, 0.150],
        [0.0, 0.845, -0.440, 0.105, 0.110, 0.110],
        [0.0, 0.925, -0.540, 0.100, 0.085, 0.090],
        [0.0, 0.985, -0.625, 0.098, 0.065, 0.085],
        [0.0, 0.995, -0.705, 0.055, 0.035, 0.050],
    ];
    add_fleece(
        builder,
        Pattern::Wool,
        [56, 60],
        (&head, [0.05, 0.045]),
        (15, 0.115),
        neck,
    );
    let tail = [
        [0.0, 0.580, 0.555, 0.045, 0.045, 0.045],
        [0.0, 0.660, 0.550, 0.068, 0.065, 0.065],
        [0.0, 0.750, 0.500, 0.060, 0.060, 0.060],
    ];
    add_fleece(
        builder,
        Pattern::Wool,
        [18, 20],
        (&tail, [0.04, 0.04]),
        (6, 0.07),
        |_| only(Bone::Hips),
    );
}

/// A tube covered with `count` balls of thick wool that are `ball` large.
fn add_fleece(
    builder: &mut Builder,
    pattern: Pattern,
    size: [u16; 2],
    (rings, ends): (&[Ring], [f32; 2]),
    (count, ball): (u16, f32),
    weights: impl Fn(Vec3) -> Weights,
) {
    let wool = Paint::new(WOOL, pattern);
    let middle = |along: f32| {
        let at = along * (rings.len() - 1) as f32;
        let index = (at as usize).min(rings.len() - 2);
        let [a, b] = [rings[index], rings[index + 1]].map(|[x, y, z, ..]| Vec3::new(x, y, z));
        a.lerp(b, at - index as f32)
    };
    // Curls are drawn along the tube, whichever way it goes.
    let way = (middle(1.0) - middle(0.0)).normalize();
    let tube = tube(rings, ends, 1.0);
    // In a spiral, which spreads them evenly.
    let balls = (0..count).map(|index| {
        let along = (f32::from(index) + 0.5) / f32::from(count);
        tube(along, (f32::from(index) * 0.618_034).fract() - 0.5).0
    });
    let balls: Vec<_> = balls.collect();
    builder.surface(size, &wool, weights, |along, turn| {
        let (place, around) = tube(along, turn);
        let out = (place - middle(along)).normalize_or(Vec3::Y);
        let away = balls.iter().map(|middle| place.distance_squared(*middle));
        let nearest = away.fold(f32::INFINITY, f32::min) / (ball * ball);
        let height = 0.8 * ball * (1.0 - nearest).max(0.0).sqrt();
        (place + out * height, Vec3::new(around, place.dot(way), 0.0))
    });
}
