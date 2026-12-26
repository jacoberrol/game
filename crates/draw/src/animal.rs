//! The animals of herds: sheep, with their wool or shorn. Made from the same tubes and balls as
//! people, and moved by the same bones. All sizes are in blocks, for one that stands at 0 and looks
//! along negative z.

use std::f32::consts::TAU;

use game_core::catalog::Color;
use glam::{Affine3A, IVec3, Quat, Vec3};

use crate::body::{
    Builder, Corner, Paint, Pattern, Ring, Weights, between, mirror, only, step, tube,
};
use crate::mesh::hash;
use crate::pose::{BONES, Bone, Bones, joint};

const WOOL: Color = Color([0xf3, 0xe9, 0xd3]);
/// The body without wool.
const SKIN: Color = Color([0xec, 0xc3, 0xa6]);
const FACE: Color = Color([0x4a, 0x3d, 0x40]);
const HOOF: Color = Color([0x2b, 0x25, 0x29]);

/// How tall one is, with its ears.
pub const HEIGHT: f32 = 1.1;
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

/// Which shape an animal has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Animal {
    pub shorn: bool,
}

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
pub fn mesh(animal: Animal, detail: f32) -> (Vec<Corner>, Vec<u16>) {
    let mut builder = Builder::new(detail);
    add_head(&mut builder);
    add_cap(&mut builder);
    add_legs(&mut builder, animal);
    if animal.shorn {
        add_skin(&mut builder);
    } else {
        add_wool(&mut builder);
    }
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
            [0.075, 0.945, -0.625, 0.018, 0.026, 0.026],
            [0.155, 0.955, -0.610, 0.022, 0.050, 0.046],
            [0.245, 0.905, -0.595, 0.015, 0.032, 0.030],
        ];
        builder.tube(
            [12, 12],
            &face,
            head,
            (&mirror(&ear, side), [0.01, 0.025], 1.0),
        );
    }
}

/// The wool between the ears, which stays when the animal is shorn.
fn add_cap(builder: &mut Builder) {
    let cap = [
        [0.0, 0.965, -0.700, 0.040, 0.030, 0.040],
        [0.0, 0.980, -0.630, 0.066, 0.050, 0.060],
        [0.0, 0.965, -0.560, 0.058, 0.045, 0.060],
    ];
    add_fleece(builder, [24, 32], &cap, [0.03, 0.03], head);
}

fn add_legs(builder: &mut Builder, animal: Animal) {
    let [face, hoof, skin] = [FACE, HOOF, SKIN].map(|color| Paint::new(color, Pattern::Plain));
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
            if animal.shorn {
                let [behind, wide] = [0.02 * end as f32, 0.012 * end as f32];
                let thigh = [
                    [x, 0.360, z, 0.045, 0.050, 0.050],
                    [x, 0.470, z + behind, 0.052, 0.066 + wide, 0.066 + wide],
                    [
                        x * 0.75,
                        0.620,
                        z + behind,
                        0.056,
                        0.095 + wide,
                        0.095 + wide,
                    ],
                ];
                let bends = |at: Vec3| between(upper, Bone::Hips, step(0.48, 0.66, at.y));
                builder.tube([14, 16], &skin, bends, (&thigh, [0.012, 0.05], 1.0));
            }
        }
    }
}

fn add_skin(builder: &mut Builder) {
    let skin = Paint::new(SKIN, Pattern::Shorn);
    let body = [
        [0.0, 0.700, -0.360, 0.105, 0.120, 0.130],
        [0.0, 0.680, -0.220, 0.160, 0.150, 0.190],
        [0.0, 0.670, 0.000, 0.185, 0.148, 0.195],
        [0.0, 0.680, 0.220, 0.172, 0.155, 0.170],
        [0.0, 0.700, 0.360, 0.110, 0.115, 0.120],
    ];
    let body = tube(&body, [0.06, 0.06], 0.95);
    builder.surface([30, 26], &skin, neck, |along, turn| {
        let (place, around) = body(along, turn);
        (place, Vec3::new(around, place.z, 0.0))
    });
    let plain = Paint::new(SKIN, Pattern::Plain);
    let throat = [
        [0.0, 0.700, -0.300, 0.085, 0.110, 0.100],
        [0.0, 0.800, -0.450, 0.070, 0.085, 0.080],
        [0.0, 0.905, -0.585, 0.066, 0.072, 0.068],
    ];
    builder.tube([18, 18], &plain, neck, (&throat, [0.02, 0.03], 1.0));
    let tail = [
        [0.0, 0.560, 0.455, 0.018, 0.018, 0.018],
        [0.0, 0.650, 0.450, 0.024, 0.024, 0.024],
        [0.0, 0.750, 0.390, 0.028, 0.028, 0.028],
    ];
    builder.tube(
        [10, 10],
        &plain,
        |_| only(Bone::Hips),
        (&tail, [0.015; 2], 1.0),
    );
}

fn add_wool(builder: &mut Builder) {
    let body = [
        [0.0, 0.670, -0.340, 0.215, 0.215, 0.215],
        [0.0, 0.645, -0.200, 0.290, 0.265, 0.270],
        [0.0, 0.630, 0.030, 0.320, 0.285, 0.285],
        [0.0, 0.640, 0.260, 0.300, 0.280, 0.270],
        [0.0, 0.655, 0.400, 0.220, 0.220, 0.215],
    ];
    add_fleece(builder, [64, 72], &body, [0.09, 0.09], neck);
    let throat = [
        [0.0, 0.720, -0.340, 0.170, 0.170, 0.170],
        [0.0, 0.800, -0.450, 0.145, 0.145, 0.145],
        [0.0, 0.880, -0.550, 0.120, 0.115, 0.120],
    ];
    add_fleece(builder, [32, 44], &throat, [0.03, 0.06], neck);
    let tail = [
        [0.0, 0.560, 0.530, 0.035, 0.035, 0.035],
        [0.0, 0.640, 0.525, 0.052, 0.050, 0.050],
        [0.0, 0.730, 0.480, 0.050, 0.050, 0.050],
    ];
    add_fleece(builder, [18, 20], &tail, [0.03, 0.03], |_| only(Bone::Hips));
}

/// A tube with the bumps of thick wool.
fn add_fleece(
    builder: &mut Builder,
    size: [u16; 2],
    rings: &[Ring],
    ends: [f32; 2],
    weights: impl Fn(Vec3) -> Weights,
) {
    let wool = Paint::new(WOOL, Pattern::Wool);
    let middle = |along: f32| {
        let at = along * (rings.len() - 1) as f32;
        let index = (at as usize).min(rings.len() - 2);
        let [a, b] = [rings[index], rings[index + 1]].map(|[x, y, z, ..]| Vec3::new(x, y, z));
        a.lerp(b, at - index as f32)
    };
    // Curls are drawn along the tube, whichever way it goes.
    let way = (middle(1.0) - middle(0.0)).normalize();
    let tube = tube(rings, ends, 1.0);
    builder.surface(size, &wool, weights, |along, turn| {
        let (place, around) = tube(along, turn);
        let out = (place - middle(along)).normalize_or(Vec3::Y);
        (
            place + out * tuft(place) * 0.060,
            Vec3::new(around, place.dot(way), 0.0),
        )
    });
}

/// How far the wool stands out at a place, from 0 to 1.
fn tuft(place: Vec3) -> f32 {
    const SIZE: f32 = 0.19;
    let at = place / SIZE;
    let cell = at.floor().as_ivec3();
    let away = (0..27).map(|index| {
        let cell = cell + IVec3::new(index % 3, index / 3 % 3, index / 9) - 1;
        let within = Vec3::new(hash(cell, 1), hash(cell, 2), hash(cell, 3)) * 0.7 + 0.15;
        at.distance_squared(cell.as_vec3() + within)
    });
    1.0 - away.fold(1.0, f32::min)
}
