//! The shape of people: a tall, slim body in clothes, built from smooth tubes and balls. All
//! sizes are in blocks, for someone who stands at 0 and looks along negative z.

use std::f32::consts::{FRAC_PI_2, TAU};

use bytemuck::{Pod, Zeroable};
use game_core::catalog::Color;
use glam::Vec3;

use crate::hair;
use crate::looks::to_linear;
use crate::people::{ExtraKind, Garment, HairStyle, Look, TopKind};
use crate::pose::Bone;

/// How tall people are, with hair and hats.
pub const HEIGHT: f32 = 1.8;
/// The middle of the head.
pub const HEAD: Vec3 = Vec3::new(0.0, 1.640, -0.004);

/// A corner of the triangles of a person.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Corner {
    pub position: Vec3,
    pub normal: Vec3,
    /// Where the shader draws the pattern. Mostly the way around from the middle of the front,
    /// the height, and the depth.
    place: Vec3,
    /// Linear. The last number is how much light gets there.
    color: [u16; 4],
    accent: [u16; 4],
    /// The bones that it follows, and how much.
    pub bones: [u8; 4],
    pub weights: [u8; 4],
    pattern: u32,
}

/// What the shader draws on a part. The same numbers as in `player.wgsl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Pattern {
    Plain,
    Knit,
    Ribs,
    Stripes,
    Shirt,
    RainJacket,
    Coat,
    Trousers,
    Boot,
    Hand,
    Scarf,
    Strands,
    Coils,
    Sleeve,
    Tweed,
    Collar,
    Locs,
    Wool,
    Shorn,
}

#[derive(Clone, Copy)]
pub struct Paint {
    pub color: Color,
    pub accent: Color,
    pub pattern: Pattern,
    /// How much light gets there, from 0 to 1.
    pub open: f32,
}

impl Paint {
    pub fn new(color: Color, pattern: Pattern) -> Self {
        Self {
            color,
            accent: color,
            pattern,
            open: 1.0,
        }
    }

    fn of<Kind>(garment: &Garment<Kind>, pattern: Pattern) -> Self {
        Self {
            accent: garment.accent,
            ..Self::new(garment.color, pattern)
        }
    }

    fn open(self, open: f32) -> Self {
        Self { open, ..self }
    }
}

/// The bones that a place follows. The parts add up to 1.
pub type Weights = [(Bone, f32); 3];

pub fn only(bone: Bone) -> Weights {
    between(bone, bone, 0.0)
}

pub fn between(from: Bone, to: Bone, part: f32) -> Weights {
    [(from, 1.0 - part), (to, part), (to, 0.0)]
}

pub fn head(_: Vec3) -> Weights {
    only(Bone::Head)
}

/// From the head to the back, for long hair.
pub fn hanging(at: Vec3) -> Weights {
    between(Bone::Chest, Bone::Head, step(1.32, 1.58, at.y))
}

/// 0 up to `from`, 1 after `to`, and smooth in between.
pub fn step(from: f32, to: f32, x: f32) -> f32 {
    let x = ((x - from) / (to - from)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// A place along a tube: its middle, and how far it goes to the sides, front and back.
pub type Ring = [f32; 6];

/// A smooth tube through rings, with round ends of the given lengths. `square` is 1 for
/// an ellipse and less for something between that and a box.
///
/// Returns a place for how far along it is and how far around, from -0.5 to 0.5 with the
/// front at 0. The front of a tube that goes up is negative z, and of one that goes back,
/// up. The second result is how far around it is, in blocks.
pub fn tube(rings: &[Ring], ends: [f32; 2], square: f32) -> impl Fn(f32, f32) -> (Vec3, f32) {
    /// The part of the way that each round end takes.
    const END: f32 = 0.15;
    move |along, turn| {
        let last = (rings.len() - 1) as f32;
        let middle = ((along - END) / (1.0 - 2.0 * END)).clamp(0.0, 1.0) * last;
        let ring = smooth_ring(rings, middle);
        let ahead = smooth_ring(rings, (middle + 0.01).min(last));
        let behind = smooth_ring(rings, (middle - 0.01).max(0.0));
        let direction = (center(&ahead) - center(&behind)).normalize();
        let (outward, end) = if along < END {
            (-direction * ends[0], along / END)
        } else {
            (direction * ends[1], (1.0 - along) / END)
        };
        let (size, away) = if end < 1.0 {
            (end * FRAC_PI_2).sin_cos()
        } else {
            (1.0, 0.0)
        };
        let side = (Vec3::X - direction * direction.x).normalize();
        let front = direction.cross(side);
        let (sin, cos) = (turn * TAU).sin_cos();
        let power = |x: f32| x.signum() * x.abs().powf(square);
        let [.., wide, to_front, to_back] = ring;
        let depth = if cos > 0.0 { to_front } else { to_back };
        let place = center(&ring)
            + outward * away
            + size * (side * power(sin) * wide + front * power(cos) * depth);
        (place, turn * TAU * (wide + depth) / 2.0)
    }
}

fn center(ring: &Ring) -> Vec3 {
    Vec3::new(ring[0], ring[1], ring[2])
}

/// The Catmull-Rom curve through all rings.
fn smooth_ring(rings: &[Ring], at: f32) -> Ring {
    let index = (at as usize).min(rings.len() - 2);
    let part = at - index as f32;
    let ring = |offset: usize| rings[(index + offset).saturating_sub(1).min(rings.len() - 1)];
    let [a, b, c, d] = [0, 1, 2, 3].map(ring);
    std::array::from_fn(|i| {
        let (a, b, c, d) = (a[i], b[i], c[i], d[i]);
        b + 0.5
            * part
            * (c - a + part * (2.0 * a - 5.0 * b + 4.0 * c - d + part * (3.0 * (b - c) + d - a)))
    })
}

/// Collects the triangles of a person or an animal, counter-clockwise seen from outside.
pub struct Builder {
    corners: Vec<Corner>,
    indices: Vec<u16>,
    /// How many rows and columns to use, compared to what is asked for.
    detail: f32,
}

impl Builder {
    pub fn new(detail: f32) -> Self {
        Self {
            corners: Vec::new(),
            indices: Vec::new(),
            detail,
        }
    }

    pub fn finish(self) -> (Vec<Corner>, Vec<u16>) {
        (self.corners, self.indices)
    }

    /// Adds a closed surface. `at` gives a place and where its pattern is, for how far along
    /// it is and how far around. It must be one point at each end.
    pub fn surface(
        &mut self,
        [rows, around]: [u16; 2],
        paint: &Paint,
        weights: impl Fn(Vec3) -> Weights,
        at: impl Fn(f32, f32) -> (Vec3, Vec3),
    ) {
        let fewer =
            |count: u16, least: u16| ((f32::from(count) * self.detail).round() as u16).max(least);
        let (rows, around) = (fewer(rows, 4), fewer(around, 5));
        let width = usize::from(around) + 1;
        let mut places = Vec::with_capacity(width * (usize::from(rows) + 1));
        for row in 0..=rows {
            for column in 0..=around {
                places.push(at(
                    f32::from(row) / f32::from(rows),
                    f32::from(column) / f32::from(around) - 0.5,
                ));
            }
        }
        let place = |row: usize, column: usize| places[row * width + column].0;

        let mut triangles = Vec::new();
        for row in 0..usize::from(rows) {
            for column in 0..width - 1 {
                let a = row * width + column;
                let [b, c, d] = [a + 1, a + width + 1, a + width];
                // At the ends, one side of each square has no length.
                if row > 0 {
                    triangles.push([a, b, c]);
                }
                if row + 1 < usize::from(rows) {
                    triangles.push([a, c, d]);
                }
            }
        }
        // Mirrored parts have it the other way round.
        let middle = place(0, 0);
        let volume: f32 = (triangles.iter())
            .map(|triangle| {
                let [a, b, c] = triangle.map(|corner| places[corner].0 - middle);
                a.dot(b.cross(c))
            })
            .sum();
        let outside = volume.signum();

        let first = self.corners.len();
        let last_row = usize::from(rows);
        for row in 0..=last_row {
            for column in 0..width {
                let (position, pattern_place) = places[row * width + column];
                let normal = if row == 0 || row == last_row {
                    let next = if row == 0 { 1 } else { last_row - 1 };
                    let opposite = (column + (width - 1) / 2) % (width - 1);
                    position - (place(next, column) + place(next, opposite)) / 2.0
                } else {
                    let up = place(row + 1, column) - place(row - 1, column);
                    let left = if column == 0 { width - 2 } else { column - 1 };
                    let right = if column == width - 1 { 1 } else { column + 1 };
                    (place(row, right) - place(row, left)).cross(up) * outside
                };
                self.corners.push(corner(
                    position,
                    normal.normalize_or(Vec3::Y),
                    pattern_place,
                    paint,
                    &weights(position),
                ));
            }
        }
        for [a, b, c] in triangles {
            let triangle = if outside > 0.0 { [a, b, c] } else { [a, c, b] };
            self.indices.extend(triangle.map(|index| {
                u16::try_from(first + index).expect("a person has less than 65536 corners")
            }));
        }
    }

    /// Adds a tube, with its pattern in place on the standing body.
    pub fn tube(
        &mut self,
        size: [u16; 2],
        paint: &Paint,
        weights: impl Fn(Vec3) -> Weights,
        (rings, ends, square): (&[Ring], [f32; 2], f32),
    ) {
        let tube = tube(rings, ends, square);
        self.surface(size, paint, weights, |along, turn| {
            let (place, around) = tube(along, turn);
            (place, Vec3::new(around, place.y, place.z))
        });
    }

    /// Adds a surface around a point, given by a function of the direction from there.
    pub fn ball(
        &mut self,
        size: [u16; 2],
        paint: &Paint,
        weights: impl Fn(Vec3) -> Weights,
        at: impl Fn(Vec3) -> (Vec3, Vec3),
    ) {
        self.surface(size, paint, weights, |along, turn| {
            let (out, up) = ((along - 0.5) * 2.0 * FRAC_PI_2).sin_cos();
            let (sin, cos) = (turn * TAU).sin_cos();
            at(Vec3::new(sin * up, out, -cos * up))
        });
    }
}

fn corner(position: Vec3, normal: Vec3, place: Vec3, paint: &Paint, weights: &Weights) -> Corner {
    let color = |color: Color, last: f32| {
        let [r, g, b, _] = to_linear(color);
        [r, g, b, last].map(|part| (part * 65535.0).round() as u16)
    };
    let mut parts = weights.map(|(_, part)| (part * 255.0).round() as u8);
    parts[0] = 255 - parts[1] - parts[2];
    Corner {
        position,
        normal,
        place,
        color: color(paint.color, paint.open),
        accent: color(paint.accent, 1.0),
        bones: [0, 1, 2, 2].map(|index| weights[index].0 as u8),
        weights: [parts[0], parts[1], parts[2], 0],
        pattern: paint.pattern as u32,
    }
}

/// The triangles of a person. `detail` is 1 up close and less far away.
pub fn mesh(look: &Look, detail: f32) -> (Vec<Corner>, Vec<u16>) {
    let mut builder = Builder::new(detail);
    add_head(&mut builder, look);
    hair::add(&mut builder, look);
    add_legs(&mut builder, look);
    add_top(&mut builder, look);
    match look.extra {
        Some(extra) if extra.kind == ExtraKind::Scarf => add_scarf(&mut builder, &extra),
        // Hats are part of the hair, because they press it down.
        _ => {}
    }
    builder.finish()
}

/// The surface of the head for a direction from its middle.
pub fn head_at(direction: Vec3) -> Vec3 {
    let low = step(0.05, -1.0, direction.y);
    let side = 0.084 * (1.0 - 0.30 * low);
    let depth = if direction.z < 0.0 {
        0.095 * (1.0 - 0.06 * low)
    } else {
        0.104 * (1.0 - 0.34 * low)
    };
    // The chin is a little forward.
    HEAD + direction * Vec3::new(side, 0.120, depth) - Vec3::Z * 0.014 * low
}

fn add_head(builder: &mut Builder, look: &Look) {
    let skin = Paint::new(look.skin, Pattern::Plain);
    builder.ball([22, 28], &skin, head, |direction| {
        let place = head_at(direction);
        (place, place)
    });
    // One even light on the face, as in a drawing.
    for corner in &mut builder.corners {
        let part = 0.30 * step(0.02, -0.07, corner.normal.z * 0.1);
        let to_front = Vec3::new(corner.normal.x * 0.4, 0.15, -1.0);
        corner.normal = corner.normal.lerp(to_front, part).normalize();
    }
    let neck = [
        [0.0, 1.400, 0.012, 0.050, 0.046, 0.046],
        [0.0, 1.480, 0.008, 0.045, 0.043, 0.044],
        [0.0, 1.590, 0.004, 0.046, 0.044, 0.048],
    ];
    let bends = |at: Vec3| between(Bone::Chest, Bone::Head, step(1.45, 1.55, at.y));
    builder.tube([8, 16], &skin.open(0.30), bends, (&neck, [0.01; 2], 1.0));
    if matches!(
        look.hair,
        HairStyle::Bob | HairStyle::Long | HairStyle::Locs
    ) {
        // It covers the ears.
        return;
    }
    for side in [-1.0, 1.0] {
        builder.ball([8, 10], &skin, head, |direction| {
            let ear = direction * Vec3::new(0.013, 0.030, 0.019);
            // Leans back, and stands out a little at the back.
            let place = Vec3::new(
                side * (0.083 + ear.x + 0.25 * ear.z),
                1.636 + ear.y,
                0.012 + ear.z + 0.2 * ear.y,
            );
            (place, place)
        });
    }
}

pub fn mirror(rings: &[Ring], side: f32) -> Vec<Ring> {
    let mirror = |&[x, y, z, wide, front, back]: &Ring| [x * side, y, z, wide, front, back];
    rings.iter().map(mirror).collect()
}

fn add_legs(builder: &mut Builder, look: &Look) {
    let trousers = Paint::new(look.trousers, Pattern::Trousers);
    // Ends where the tops start to turn with the chest, or it would show through them.
    let seat = [
        [0.0, 0.835, 0.006, 0.050, 0.050, 0.070],
        [0.0, 0.900, 0.004, 0.132, 0.080, 0.098],
        [0.0, 0.945, 0.004, 0.134, 0.081, 0.094],
    ];
    builder.tube(
        [10, 24],
        &trousers,
        |_| only(Bone::Hips),
        (&seat, [0.03, 0.01], 0.95),
    );
    for side in [-1.0, 1.0] {
        let [thigh, shin, foot] = if side < 0.0 {
            [Bone::LeftThigh, Bone::LeftShin, Bone::LeftFoot]
        } else {
            [Bone::RightThigh, Bone::RightShin, Bone::RightFoot]
        };
        let bends = |at: Vec3| {
            if at.y > 0.70 {
                between(thigh, Bone::Hips, step(0.78, 0.94, at.y))
            } else {
                between(shin, thigh, step(0.43, 0.55, at.y))
            }
        };
        let leg = [
            [0.076, 0.920, 0.004, 0.062, 0.072, 0.088],
            [0.077, 0.820, 0.004, 0.069, 0.073, 0.084],
            [0.081, 0.670, 0.000, 0.061, 0.064, 0.067],
            [0.085, 0.510, -0.004, 0.050, 0.053, 0.051],
            [0.088, 0.360, 0.004, 0.047, 0.046, 0.056],
            [0.090, 0.180, 0.010, 0.047, 0.050, 0.051],
        ];
        let leg = (&mirror(&leg, side)[..], [0.05, 0.012], 1.0);
        builder.tube([26, 18], &trousers, bends, leg);
        let cuff = [
            [0.090, 0.150, 0.011, 0.052, 0.054, 0.055],
            [0.090, 0.192, 0.010, 0.052, 0.054, 0.055],
        ];
        let cuff = (&mirror(&cuff, side)[..], [0.008; 2], 1.0);
        let cuff_paint = Paint::new(look.trousers, Pattern::Plain);
        builder.tube([8, 18], &cuff_paint, |_| only(shin), cuff);

        let boot = Paint::new(look.boots, Pattern::Boot);
        let bends = |at: Vec3| between(foot, shin, step(0.07, 0.15, at.y));
        let shaft = [
            [0.090, 0.050, 0.016, 0.038, 0.044, 0.044],
            [0.090, 0.110, 0.014, 0.040, 0.047, 0.043],
            [0.090, 0.200, 0.010, 0.042, 0.045, 0.046],
        ];
        let shaft = (&mirror(&shaft, side)[..], [0.02, 0.01], 1.0);
        builder.tube([10, 16], &boot, bends, shaft);
        // From the toes to the heel, so its front is up and its back is down.
        let sole = [
            [0.093, 0.040, -0.132, 0.034, 0.022, 0.040],
            [0.093, 0.042, -0.095, 0.043, 0.032, 0.042],
            [0.091, 0.044, -0.040, 0.040, 0.052, 0.044],
            [0.090, 0.044, 0.020, 0.040, 0.060, 0.044],
            [0.090, 0.042, 0.050, 0.039, 0.050, 0.042],
        ];
        let sole = (&mirror(&sole, side)[..], [0.026, 0.022], 0.62);
        builder.tube([16, 18], &boot, |_| only(foot), sole);
    }
}

/// How a top is cut.
struct Cut {
    /// The height of its lower edge.
    hem: f32,
    /// How far it is from the body.
    ease: f32,
    /// How much wider it gets towards the hem.
    flare: f32,
    pattern: Pattern,
    sleeve: Pattern,
}

impl Cut {
    fn of(kind: TopKind) -> Self {
        let (hem, ease, flare, pattern, sleeve) = match kind {
            TopKind::Sweater | TopKind::RollNeck => {
                (0.865, 0.009, 0.007, Pattern::Knit, Pattern::Knit)
            }
            TopKind::StripedSweater => (0.865, 0.008, 0.007, Pattern::Stripes, Pattern::Stripes),
            TopKind::Shirt => (0.825, 0.007, 0.010, Pattern::Shirt, Pattern::Sleeve),
            TopKind::RainJacket => (0.780, 0.016, 0.018, Pattern::RainJacket, Pattern::Sleeve),
            TopKind::Coat => (0.610, 0.015, 0.036, Pattern::Coat, Pattern::Sleeve),
        };
        Self {
            hem,
            ease,
            flare,
            pattern,
            sleeve,
        }
    }
}

/// The body from the thighs to the neck, as rings from low to high.
const TRUNK: [Ring; 11] = [
    [0.0, 0.600, 0.004, 0.150, 0.102, 0.106],
    [0.0, 0.750, 0.004, 0.151, 0.101, 0.110],
    [0.0, 0.880, 0.004, 0.148, 0.095, 0.109],
    [0.0, 0.980, 0.004, 0.138, 0.088, 0.096],
    [0.0, 1.080, 0.002, 0.124, 0.083, 0.083],
    [0.0, 1.200, 0.000, 0.132, 0.091, 0.087],
    [0.0, 1.310, 0.002, 0.145, 0.095, 0.094],
    [0.0, 1.385, 0.006, 0.150, 0.084, 0.090],
    [0.0, 1.430, 0.010, 0.132, 0.068, 0.076],
    [0.0, 1.466, 0.012, 0.090, 0.056, 0.062],
    [0.0, 1.490, 0.010, 0.056, 0.048, 0.050],
];

fn trunk_at(height: f32) -> Ring {
    let above = TRUNK.iter().position(|ring| ring[1] >= height);
    let above = above.unwrap_or(TRUNK.len() - 1).max(1);
    let [low, high] = [TRUNK[above - 1], TRUNK[above]];
    let part = (height - low[1]) / (high[1] - low[1]);
    let mut ring = smooth_ring(&TRUNK, (above - 1) as f32 + part);
    ring[1] = height;
    ring
}

fn add_top(builder: &mut Builder, look: &Look) {
    let top = &look.top;
    let cut = Cut::of(top.kind);
    let paint = Paint::of(top, cut.pattern);
    let rings: Vec<Ring> = (0..=12)
        .map(|index| {
            let height = cut.hem + (1.478 - cut.hem) * index as f32 / 12.0;
            let [x, y, z, wide, front, back] = trunk_at(height);
            let ease = cut.ease * step(1.50, 1.40, y) + cut.flare * step(1.05, cut.hem, y);
            [x, y, z, wide + ease * 0.8, front + ease, back + ease]
        })
        .collect();
    // Below the hips, it follows the legs.
    let bends = |at: Vec3| {
        if at.y > 0.95 {
            return between(Bone::Hips, Bone::Chest, step(0.97, 1.16, at.y));
        }
        let leg = 0.92 * step(0.95, 0.77, at.y);
        let front = step(0.09, -0.09, at.z);
        [
            (Bone::Hips, 1.0 - leg),
            (Bone::HemFront, leg * front),
            (Bone::HemBack, leg * (1.0 - front)),
        ]
    };
    builder.tube([34, 32], &paint, bends, (&rings, [0.012, 0.01], 0.92));

    for side in [-1.0, 1.0] {
        let [arm, forearm] = if side < 0.0 {
            [Bone::LeftArm, Bone::LeftForearm]
        } else {
            [Bone::RightArm, Bone::RightForearm]
        };
        let bends = |at: Vec3| between(forearm, arm, step(1.06, 1.17, at.y));
        let e = cut.ease * 0.7;
        let sleeve = [
            [0.203, 0.890, 0.002, 0.028 + e, 0.031 + e, 0.031 + e],
            [0.200, 1.000, 0.006, 0.031 + e, 0.034 + e, 0.034 + e],
            [0.194, 1.115, 0.008, 0.033 + e, 0.037 + e, 0.038 + e],
            [0.184, 1.230, 0.006, 0.036 + e, 0.043 + e, 0.043 + e],
            [0.169, 1.330, 0.005, 0.041 + e, 0.049 + e, 0.050 + e],
            [0.146, 1.387, 0.006, 0.041 + e, 0.048 + e, 0.050 + e],
            [0.108, 1.408, 0.008, 0.036 + e, 0.040 + e, 0.044 + e],
        ];
        let sleeve = (&mirror(&sleeve, side)[..], [0.010, 0.020], 1.0);
        let sleeve_paint = Paint::of(top, cut.sleeve);
        builder.tube([28, 16], &sleeve_paint, bends, sleeve);
        add_hand(builder, look, side, forearm);
    }
    add_collar(builder, look, &cut);
}

fn add_hand(builder: &mut Builder, look: &Look, side: f32, forearm: Bone) {
    let skin = Paint::new(look.skin, Pattern::Hand);
    let palm = [
        [0.203, 0.905, 0.000, 0.021, 0.025, 0.025],
        [0.204, 0.870, -0.003, 0.017, 0.026, 0.025],
        [0.206, 0.825, -0.007, 0.016, 0.035, 0.031],
        [0.203, 0.785, -0.012, 0.014, 0.034, 0.030],
        [0.195, 0.748, -0.017, 0.012, 0.028, 0.024],
    ];
    let palm = (&mirror(&palm, side)[..], [0.01, 0.016], 0.9);
    builder.tube([14, 14], &skin, |_| only(forearm), palm);
    let thumb = [
        [0.203, 0.862, -0.018, 0.012, 0.013, 0.013],
        [0.198, 0.828, -0.042, 0.011, 0.012, 0.012],
        [0.192, 0.795, -0.050, 0.009, 0.010, 0.010],
    ];
    let thumb = (&mirror(&thumb, side)[..], [0.006, 0.010], 1.0);
    let plain = Paint::new(look.skin, Pattern::Plain);
    builder.tube([10, 8], &plain, |_| only(forearm), thumb);
}

fn add_collar(builder: &mut Builder, look: &Look, cut: &Cut) {
    let top = &look.top;
    let ribs = Paint::of(top, Pattern::Ribs);
    let plain = Paint::of(top, Pattern::Plain);
    let collar = Paint::of(top, Pattern::Collar);
    let under = Paint::new(top.accent, Pattern::Plain);
    let chest = |_| only(Bone::Chest);
    // Bands around the neck, lower at the front.
    let mut band = |paint: &Paint, low: f32, high: f32, wide: [f32; 2], slope: f32| {
        let rings = [
            [0.0, low, 0.010, wide[0], wide[0] * 0.94, wide[0] * 0.98],
            [0.0, high, 0.008, wide[1], wide[1] * 0.94, wide[1] * 0.98],
        ];
        let tube = tube(&rings, [0.008; 2], 1.0);
        builder.surface([8, 20], paint, chest, |along, turn| {
            let (mut place, around) = tube(along, turn);
            place.y += slope * (place.z - 0.01);
            (place, Vec3::new(around, place.y, place.z))
        });
    };
    match top.kind {
        TopKind::Sweater | TopKind::StripedSweater => {
            band(&ribs, 1.462, 1.490, [0.073, 0.063], 0.20);
        }
        TopKind::RollNeck => {
            band(&ribs, 1.460, 1.525, [0.063, 0.056], 0.10);
            band(&ribs, 1.482, 1.520, [0.064, 0.061], 0.10);
        }
        TopKind::Shirt => band(&collar, 1.452, 1.508, [0.080, 0.058], 0.34),
        TopKind::RainJacket => {
            band(&plain, 1.455, 1.512, [0.074, 0.066], 0.20);
            // The hood lies on the back.
            builder.ball([14, 20], &plain, chest, |direction| {
                let x = direction.x * (0.112 + cut.ease);
                let up = direction.y * 0.050 + 0.018 * direction.z.max(0.0);
                let place = Vec3::new(
                    x,
                    1.448 + up - 1.2 * x * x,
                    0.088 + direction.z * 0.046 - 5.5 * x * x,
                );
                (place, Vec3::new(place.x, place.y, place.z))
            });
        }
        TopKind::Coat => {
            band(&under, 1.455, 1.500, [0.064, 0.054], 0.10);
            band(&plain, 1.440, 1.494, [0.092, 0.068], 0.55);
        }
    }
}

fn add_scarf(builder: &mut Builder, scarf: &Garment<ExtraKind>) {
    let paint = Paint::of(scarf, Pattern::Scarf);
    let chest = |_| only(Bone::Chest);
    // Two turns around the neck that are not quite level.
    for (height, wide, tilt, slope) in [(1.470, 0.106, 0.10, 0.30), (1.508, 0.090, -0.10, 0.16)] {
        builder.ball([12, 24], &paint.open(0.8), chest, |direction| {
            let round = Vec3::new(direction.x, 0.0, direction.z).normalize_or(Vec3::X);
            let out = Vec3::new(direction.x, 0.0, direction.z).length().powf(0.55);
            let place = Vec3::new(
                round.x * out * wide,
                height + direction.y * 0.030,
                0.006 + round.z * out * wide * 0.92,
            );
            let place = place + Vec3::Y * (tilt * place.x + slope * (place.z - 0.01));
            // Its ribs run around the neck.
            (place, Vec3::new(direction.y * 0.05, 0.0, 0.0))
        });
    }
    for [x, low, z] in [[-0.046, 1.130, -0.126], [0.018, 1.215, -0.118]] {
        let end = [
            [x * 1.1, low, z + 0.004, 0.036, 0.009, 0.009],
            [x * 1.05, (low + 1.40) / 2.0, z, 0.035, 0.010, 0.010],
            [x, 1.390, z + 0.004, 0.032, 0.013, 0.013],
            [x * 0.8, 1.455, z + 0.034, 0.026, 0.016, 0.014],
        ];
        let tube = tube(&end, [0.004, 0.012], 0.8);
        builder.surface([16, 14], &paint, chest, |along, turn| {
            let (place, _) = tube(along, turn);
            (place, Vec3::new(place.x - x, place.y - low, 1.0))
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use game_core::movement::Settings;

    use super::*;
    use crate::people::PEOPLE;
    use crate::pose::{Bones, Stance, Walk};

    /// People who together have every part with every other one.
    fn everyone() -> impl Iterator<Item = Look> {
        (0..700).map(|number| PEOPLE.look_of(&format!("Name {number}")))
    }

    /// Where a corner is after the bones have moved it.
    fn moved(corner: &Corner, bones: &Bones) -> Vec3 {
        (corner.bones.iter().zip(corner.weights))
            .map(|(bone, weight)| {
                let moved = bones[usize::from(*bone)].transform_point3(corner.position);
                moved * f32::from(weight) / 255.0
            })
            .sum()
    }

    /// The lowest and the highest place of a mesh, moved by the bones.
    fn bounds(corners: &[Corner], bones: &Bones) -> (Vec3, Vec3) {
        (corners.iter().map(|corner| moved(corner, bones)))
            .fold((Vec3::MAX, Vec3::MIN), |(low, high), place| {
                (low.min(place), high.max(place))
            })
    }

    /// Whether a point is inside a closed surface: a line from there goes out once more than in.
    fn is_inside(point: Vec3, surface: &[[Vec3; 3]]) -> bool {
        // A line that meets an edge can be counted wrong, so there is a second one.
        let lines = [
            Vec3::new(0.837, 0.113, 0.535),
            Vec3::new(-0.291, 0.177, 0.940),
        ];
        lines
            .into_iter()
            .any(|ahead| crossings(point, ahead, surface) % 2 == 1)
    }

    fn crossings(point: Vec3, ahead: Vec3, surface: &[[Vec3; 3]]) -> usize {
        let crossed = surface.iter().filter(|[a, b, c]| {
            let (ab, ac, to) = (b - a, c - a, point - a);
            let across = ahead.cross(ac);
            let scale = 1.0 / ab.dot(across);
            let u = to.dot(across) * scale;
            let up = to.cross(ab);
            let v = ahead.dot(up) * scale;
            u >= 0.0 && v >= 0.0 && u + v <= 1.0 && ac.dot(up) * scale > 0.0
        });
        crossed.count()
    }

    /// Standing, and whole steps and jumps in all directions, at 60 frames a second.
    fn poses(stance: &Stance) -> Vec<(String, Bones)> {
        const FRAME: Duration = Duration::from_nanos(16_666_667);
        let mut poses = vec![("standing".to_owned(), Walk::default().bones(stance))];
        for direction in 0..8 {
            let (x, z) = (f32::from(direction as u8) * TAU / 8.0).sin_cos();
            let mut walk = Walk::default();
            let mut now = Instant::now();
            for frame in 0..120_u8 {
                let feet = Vec3::new(x, 0.0, -z) * 4.5 * f32::from(frame) / 60.0;
                walk.advance(now, feet, 0.0, frame >= 90);
                now += FRAME;
                // One whole step at full speed, taking off, and in the air.
                if (48..80).contains(&frame) && frame % 4 == 0 || [92, 96, 119].contains(&frame) {
                    let what = format!("{} degrees, frame {frame}", direction * 45);
                    poses.push((what, walk.bones(stance)));
                }
            }
        }
        poses
    }

    /// The first moments after someone walks another way or stops, for changes at several
    /// moments of a step.
    fn changes(stance: &Stance) -> Vec<(String, Bones)> {
        const FRAME: Duration = Duration::from_nanos(16_666_667);
        let [stop, right, forward] = [Vec3::ZERO, Vec3::X, Vec3::NEG_Z].map(|way| way * 4.5);
        let mut poses = Vec::new();
        for (from, to) in [
            (right, -right),
            (-right, right),
            (forward, -forward),
            (-forward, forward),
            (forward, right),
            (right, stop),
            (stop, right),
        ] {
            for change in (30..62).step_by(4) {
                let mut walk = Walk::default();
                let mut now = Instant::now();
                let mut feet = Vec3::ZERO;
                for frame in 0..=change + 13 {
                    walk.advance(now, feet, 0.0, false);
                    now += FRAME;
                    feet += if frame < change { from } else { to } / 60.0;
                    if frame > change && (frame - change) % 2 == 1 {
                        let what = format!("{from} to {to} at {change}, frame {frame}");
                        poses.push((what, walk.bones(stance)));
                    }
                }
            }
        }
        poses
    }

    #[test]
    fn the_body_stays_inside_the_clothes() {
        let mut kinds = Vec::new();
        for look in everyone() {
            if kinds.contains(&look.top.kind) {
                continue;
            }
            kinds.push(look.top.kind);
            let cut = Cut::of(look.top.kind);
            let stance = Stance::new(look.bearing);
            // The fine shape has far more triangles, so it is only checked in fewer poses.
            for (detail, poses) in [
                (0.5, changes(&stance)),
                (0.5, poses(&stance)),
                (1.0, poses(&stance)),
            ] {
                let (corners, indices) = mesh(&look, detail);
                let triangles = |is_part: &dyn Fn(&Corner) -> bool| -> Vec<[&Corner; 3]> {
                    (indices.as_chunks().0.iter())
                        .map(|triangle| triangle.map(|index: u16| &corners[usize::from(index)]))
                        .filter(|triangle| triangle.iter().all(|corner| is_part(corner)))
                        .collect()
                };
                // Without the sleeves, which can have the same pattern.
                let arms = [Bone::LeftArm, Bone::RightArm]
                    .into_iter()
                    .chain([Bone::LeftForearm, Bone::RightForearm])
                    .map(|bone| bone as u8);
                let arms: Vec<_> = arms.collect();
                let top = triangles(&|corner| {
                    corner.pattern == cut.pattern as u32 && !arms.contains(&corner.bones[0])
                });
                // Right at the hem, legs may show.
                let body = triangles(&|corner| {
                    corner.pattern == Pattern::Trousers as u32
                        && corner.position.y > cut.hem + 0.015
                });
                assert!(!top.is_empty() && !body.is_empty());
                for (what, bones) in &poses {
                    let place = |triangle: &[&Corner; 3]| triangle.map(|c| moved(c, bones));
                    let top: Vec<_> = top.iter().map(place).collect();
                    for triangle in &body {
                        let [a, b, c] = place(triangle);
                        let middle = (a + b + c) / 3.0;
                        assert!(
                            is_inside(middle, &top),
                            "{:?}, detail {detail}, {what}: {middle}",
                            look.top.kind
                        );
                    }
                }
            }
        }
        assert_eq!(kinds.len(), 6);
    }

    #[test]
    fn everyone_fits_the_size_that_players_have() {
        let movement = Settings::parse(include_str!("../../../data/movement.toml")).unwrap();
        assert_eq!(HEIGHT, movement.height() as f32);
        let side = movement.width() as f32 / 2.0;
        for look in everyone() {
            let (corners, _) = mesh(&look, 0.5);
            let (low, high) = bounds(&corners, &Walk::default().bones(&Stance::new(look.bearing)));
            assert!(
                low.y > -0.01 && high.y <= HEIGHT + 0.001,
                "{look:?} {low} {high}"
            );
            assert!(high.y > HEIGHT - 0.06, "{look:?} {high}");
            assert!(low.x >= -side && high.x <= side, "{look:?} {low} {high}");
            assert!(low.z >= -side && high.z <= side, "{look:?} {low} {high}");
        }
    }

    #[test]
    fn feet_show_where_people_look() {
        for look in everyone().take(30) {
            let (corners, _) = mesh(&look, 0.5);
            let feet: Vec<_> = (corners.into_iter())
                .filter(|corner| corner.position.y < 0.05)
                .collect();
            let (low, high) = bounds(&feet, &Walk::default().bones(&Stance::new(look.bearing)));
            // North, where someone with a yaw of 0 looks.
            assert!(-low.z > 1.5 * high.z, "{low} {high}");
        }
    }

    #[test]
    fn hands_and_feet_swing_only_a_little_out_of_the_size() {
        for look in everyone().take(30) {
            let (corners, _) = mesh(&look, 0.5);
            for step in 0..20 {
                let bones = Walk::striding(step as f32 / 20.0).bones(&Stance::new(look.bearing));
                let (low, high) = bounds(&corners, &bones);
                let out = low.abs().max(high.abs()).with_y(0.0).max_element();
                assert!(out <= 0.45, "{step} {low} {high}");
                assert!(low.y > -0.03 && high.y <= HEIGHT + 0.001, "{low} {high}");
            }
        }
    }

    #[test]
    fn triangles_face_the_way_that_the_light_is_worked_out_for() {
        for look in everyone().take(100) {
            for detail in [0.5, 1.0] {
                let (corners, indices) = mesh(&look, detail);
                let mut wrong = 0;
                for triangle in indices.as_chunks().0 {
                    let [a, b, c] = triangle.map(|i: u16| corners[usize::from(i)]);
                    let facing = (b.position - a.position).cross(c.position - a.position);
                    let normal = a.normal + b.normal + c.normal;
                    wrong += usize::from(facing.dot(normal) < -1e-7);
                }
                // A few where hair curls in under itself.
                assert!(wrong * 50 < indices.len() / 3, "{look:?} {wrong}");
            }
        }
    }
}
