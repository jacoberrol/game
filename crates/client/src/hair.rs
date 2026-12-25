//! Hair and hats, which make the front and the back of a head clear without a face.

use std::f32::consts::PI;

use glam::Vec3;

use crate::body::{Builder, HEAD, Paint, Pattern, Ring, hanging, head, head_at, step};
use crate::people::{ExtraKind, Garment, HairStyle, Look};

/// The lower edge of hair from the front to the back: how far around, and the height, both as
/// parts of the head.
type Edge = [(f32, f32)];

const HAIRLINE: &Edge = &[
    (0.0, 0.56),
    (0.16, 0.54),
    (0.27, 0.40),
    (0.36, 0.10),
    (0.43, -0.10),
    (0.49, 0.10),
    (0.55, -0.10),
    (0.62, -0.42),
    (0.80, -0.60),
    (1.0, -0.64),
];
/// Hair that falls over the ears and behind the cheeks.
const CURTAIN: &Edge = &[
    (0.0, 0.52),
    (0.14, 0.48),
    (0.25, 0.34),
    (0.34, 0.00),
    (0.40, -0.50),
    (0.45, -1.40),
    (1.0, -1.40),
];
const HAT_EDGE: &Edge = &[
    (0.0, 0.34),
    (0.25, 0.26),
    (0.5, 0.02),
    (0.75, -0.18),
    (1.0, -0.24),
];

fn height_of(edge: &Edge, around: f32) -> f32 {
    let next = edge.partition_point(|(at, _)| *at < around);
    let [(from, low), (to, high)] = [edge[next.max(1) - 1], edge[next.clamp(1, edge.len() - 1)]];
    low + (high - low) * step(from, to, around)
}

/// How far around the head a direction is, from 0 at the front to 1 at the back.
fn around(direction: Vec3) -> f32 {
    direction.x.abs().atan2(-direction.z) / PI
}

/// A shell that covers the head above an edge and is hidden inside it elsewhere.
fn shell(
    builder: &mut Builder,
    size: [u16; 2],
    paint: &Paint,
    covers: impl Fn(Vec3) -> f32,
    outside: impl Fn(Vec3) -> Vec3,
) {
    builder.ball(size, paint, head, |direction| {
        let inside = HEAD + (head_at(direction) - HEAD) * 0.88;
        let part = covers(direction).clamp(0.0, 1.0).sqrt();
        let place = inside.lerp(outside(direction), part);
        // Strands start at the crown, a little towards the back.
        let turn = direction.x.atan2(direction.z + 0.35 * direction.y.max(0.0));
        let at = match paint.pattern {
            Pattern::Coils => Vec3::new(turn * 0.13, direction.y.asin() * 0.13, part),
            Pattern::Tweed => place,
            _ => Vec3::new(turn * 0.09, place.y, part),
        };
        (place, at)
    });
}

/// Keeps hair within the height of a person.
fn below_top(mut place: Vec3) -> Vec3 {
    const SOFT: f32 = 1.770;
    const TOP: f32 = 1.797;
    if place.y > SOFT {
        let room = TOP - SOFT;
        place.y = SOFT + room * (1.0 - (-(place.y - SOFT) / room).exp());
    }
    place
}

pub fn add(builder: &mut Builder, look: &Look) {
    let hat = look.extra.filter(|extra| extra.kind != ExtraKind::Scarf);
    add_hair(builder, look, hat.is_some());
    if let Some(hat) = hat {
        add_hat(builder, &hat);
    }
}

fn add_hair(builder: &mut Builder, look: &Look, hat: bool) {
    let strands = Paint::new(look.hair_color, Pattern::Strands);
    let coils = Paint::new(look.hair_color, Pattern::Coils);
    // How much of the volume is left. A hat presses hair to the head.
    let free = |direction: Vec3| {
        if hat {
            0.6 * step(
                0.05,
                -0.45,
                direction.y - height_of(HAT_EDGE, around(direction)),
            )
        } else {
            1.0
        }
    };
    let over = |edge: &'static Edge| {
        move |direction: Vec3| (direction.y - height_of(edge, around(direction))) / 0.16
    };
    // Hair of an even thickness, plus some more.
    let thick = |base: f32, more: &dyn Fn(Vec3) -> f32, direction: Vec3| {
        let volume = 0.008 + (base - 0.008 + more(direction)).max(0.0) * free(direction);
        below_top(head_at(direction) + direction * volume)
    };
    let size = [30, 40];
    match look.hair {
        HairStyle::Crop => shell(builder, size, &strands, over(HAIRLINE), |d| {
            thick(0.010, &|d| 0.012 * step(0.3, 0.9, d.y), d)
        }),
        HairStyle::SidePart => {
            let covers = |d: Vec3| {
                // Swept across the forehead from the parting.
                let swept = 0.22 * step(0.40, -0.45, d.x) * step(0.1, -0.5, d.z);
                (d.y + swept - height_of(HAIRLINE, around(d))) / 0.16
            };
            shell(builder, size, &strands, covers, |d| {
                let more = |d: Vec3| {
                    let top = step(0.15, 0.75, d.y);
                    let parting = (-((d.x - 0.38) / 0.07).powi(2)).exp() * step(0.5, -0.1, d.z);
                    let front = step(0.1, -0.7, d.z) * step(0.5, -0.4, d.x);
                    top * (0.016 + 0.018 * front - 0.022 * parting)
                };
                thick(0.013, &more, d)
            });
        }
        HairStyle::Tousled => {
            let covers = |d: Vec3| {
                let uneven = 0.09 * (d.x * 17.0).sin() * step(0.0, -0.6, d.z);
                (d.y + uneven + 0.04 - height_of(HAIRLINE, around(d))) / 0.16
            };
            shell(builder, [36, 48], &strands, covers, |d| {
                let more = |d: Vec3| {
                    let turn = d.x.atan2(d.z + 0.35);
                    let locks = (turn * 9.0 + d.y * 5.0).sin().abs();
                    step(-0.1, 0.6, d.y) * (0.016 + 0.014 * locks)
                };
                thick(0.016, &more, d)
            });
        }
        HairStyle::Bob => {
            shell(builder, [36, 44], &strands, over(CURTAIN), |d| {
                bell(d, 0.026, 1.505, 0.10, free(d))
            });
        }
        HairStyle::Long => {
            shell(builder, [36, 44], &strands, over(CURTAIN), |d| {
                bell(d, 0.020, 1.490, 0.0, free(d))
            });
            let mane = [
                [0.0, 1.200, 0.142, 0.050, 0.020, 0.016],
                [0.0, 1.270, 0.140, 0.078, 0.026, 0.024],
                [0.0, 1.380, 0.128, 0.098, 0.036, 0.030],
                [0.0, 1.500, 0.094, 0.102, 0.050, 0.036],
                [0.0, 1.620, 0.060, 0.086, 0.050, 0.050],
            ];
            builder.tube([24, 24], &strands, hanging, (&mane, [0.03, 0.03], 0.9));
        }
        HairStyle::Ponytail => {
            tied_back(builder, &strands, over(HAIRLINE), free);
            let y = if hat { -0.080 } else { 0.0 };
            add_tie(builder, look, Vec3::new(0.0, 1.672 + y, 0.122));
            let tail = [
                [0.0, 1.400, 0.176, 0.012, 0.012, 0.012],
                [0.0, 1.470, 0.184, 0.030, 0.026, 0.026],
                [0.0, 1.560, 0.186, 0.038, 0.032, 0.030],
                [0.0, 1.640, 0.172, 0.034, 0.030, 0.028],
                [0.0, 1.678, 0.140, 0.020, 0.020, 0.020],
                [0.0, 1.672, 0.110, 0.018, 0.018, 0.018],
            ]
            .map(|[x, height, z, a, b, c]| [x, height + y, z, a, b, c]);
            builder.tube([24, 16], &strands, hanging, (&tail, [0.02, 0.01], 1.0));
        }
        HairStyle::Bun => {
            tied_back(builder, &strands, over(HAIRLINE), free);
            let (y, z) = if hat { (1.565, 0.128) } else { (1.700, 0.126) };
            builder.ball([14, 18], &strands, head, |d| {
                let place = Vec3::new(0.0, y, z) + d * Vec3::new(0.050, 0.046, 0.044);
                // Wound around its middle.
                (place, Vec3::new(d.y * 0.05 + d.x * 0.02, d.x, 1.0))
            });
        }
        HairStyle::Braid => {
            tied_back(builder, &strands, over(HAIRLINE), free);
            for index in 0..8_u8 {
                let part = f32::from(index) / 7.0;
                let side = if index % 2 == 0 { 1.0 } else { -1.0 };
                let middle = Vec3::new(
                    side * 0.011,
                    1.585 - 0.320 * part,
                    0.112 + 0.034 * step(0.0, 0.7, part),
                );
                let size = Vec3::new(0.030, 0.033, 0.026) * (1.0 - 0.35 * part);
                builder.ball([8, 12], &strands, hanging, |d| {
                    // Each strand crosses to the other side.
                    let slant = Vec3::Y * d.x * -side * 0.020;
                    let place = middle + d * size + slant;
                    (place, Vec3::new(d.x * 0.03 + d.y * 0.02 * side, d.y, 1.0))
                });
            }
            add_tie(builder, look, Vec3::new(0.0, 1.245, 0.146));
        }
        HairStyle::Curls => {
            shell(builder, size, &coils, over(HAIRLINE), |d| {
                thick(0.016, &|_| 0.0, d)
            });
            const COUNT: u16 = 46;
            for index in 0..COUNT {
                // Evenly spread over the head.
                let up = 1.0 - 2.0 * (f32::from(index) + 0.5) / f32::from(COUNT);
                let turn = f32::from(index) * 2.399_963;
                let out = (1.0 - up * up).sqrt();
                let d = Vec3::new(turn.sin() * out, up, turn.cos() * out);
                let edge = height_of(HAIRLINE, around(d));
                let is_seen = d.y > edge + 0.10 && (!hat || free(d) > 0.3);
                if !is_seen {
                    continue;
                }
                let radius = 0.034 + 0.008 * (f32::from(index) * 1.7).sin();
                let middle = head_at(d) + d * 0.018;
                builder.ball([8, 10], &coils, head, |o| {
                    let place = below_top(middle + o * radius);
                    (place, Vec3::new(o.x * 0.04, o.y * 0.04, 1.0))
                });
            }
        }
        HairStyle::Round => {
            let covers = |d: Vec3| (d.y - 0.02 - height_of(HAIRLINE, around(d))) / 0.09;
            shell(builder, [40, 56], &coils, covers, |d| {
                let more = |d: Vec3| {
                    let turn = d.x.atan2(-d.z);
                    let row = (d.y * 7.0).floor();
                    let bumps = (turn * 7.0 + row * 1.6).sin().abs() * (d.y * 7.0 * PI).sin().abs();
                    0.010 * bumps - 0.012 * step(-0.2, -0.6, d.y) - 0.012 * step(0.2, -0.6, d.z)
                };
                thick(0.056, &more, d)
            });
        }
        HairStyle::Locs => {
            shell(builder, size, &strands, over(HAIRLINE), |d| {
                thick(0.012, &|_| 0.0, d)
            });
            const COUNT: u16 = 18;
            for index in 0..COUNT {
                let part = (f32::from(index) + 0.5) / f32::from(COUNT) * 2.0 - 1.0;
                // From one temple around the back to the other.
                let turn = PI - part * 0.60 * PI;
                let level = if index % 2 == 0 { 0.94 } else { 0.72 };
                let on_head = |up: f32, away: f32| {
                    let out = (1.0 - up * up).sqrt();
                    let d = Vec3::new(turn.sin() * out, up, -turn.cos() * out);
                    head_at(d) + d * away
                };
                // Shorter towards the front.
                let end = 1.460 + 0.055 * part * part + 0.025 * (f32::from(index) * 2.3).sin();
                let low = on_head(-0.10, 0.026);
                let thin = if hat { 0.010 } else { 0.017 };
                let ring = |at: Vec3, radius: f32| [at.x, at.y, at.z, radius, radius, radius];
                let path: [Ring; 5] = [
                    ring(low.with_y(end), 0.012),
                    ring(low.with_y((low.y + end) / 2.0), 0.017),
                    ring(low, 0.017),
                    ring(on_head(0.42, 0.012), thin),
                    ring(on_head(level, 0.006), thin),
                ];
                builder.tube([14, 8], &strands, head, (&path, [0.01, 0.01], 1.0));
            }
        }
    }
}

/// Hair that hangs around the head and ends at a height, and gets wider there by `wider`.
fn bell(direction: Vec3, volume: f32, end: f32, wider: f32, free: f32) -> Vec3 {
    let volume = 0.008 + (volume - 0.008) * free;
    if direction.y > 0.0 {
        return below_top(head_at(direction) + direction * volume);
    }
    let level = Vec3::new(direction.x, 0.0, direction.z);
    let side = head_at(level.normalize_or(Vec3::Z)) - HEAD;
    let down = -direction.y;
    let out = level.length().powf(0.35) * (1.0 + wider * down);
    let around = side + level.normalize_or(Vec3::Z) * volume;
    HEAD + around * out - Vec3::Y * (HEAD.y - end) * down.powf(1.2)
}

fn tied_back(
    builder: &mut Builder,
    paint: &Paint,
    covers: impl Fn(Vec3) -> f32,
    free: impl Fn(Vec3) -> f32,
) {
    shell(builder, [28, 36], paint, covers, |d| {
        let more = 0.006 * step(0.2, 0.9, d.y) * free(d);
        below_top(head_at(d) + d * (0.009 + more))
    });
}

/// The band that holds a tail or a braid, in the accent color of the top.
fn add_tie(builder: &mut Builder, look: &Look, at: Vec3) {
    let paint = Paint::new(look.top.accent, Pattern::Plain);
    builder.ball([6, 12], &paint, hanging, |d| {
        let place = at + d * Vec3::new(0.022, 0.022, 0.012);
        (place, place)
    });
}

fn add_hat(builder: &mut Builder, hat: &Garment<ExtraKind>) {
    let paint = |pattern| Paint {
        accent: hat.accent,
        ..Paint::new(hat.color, pattern)
    };
    let above = |d: Vec3| d.y - height_of(HAT_EDGE, around(d));
    if hat.kind == ExtraKind::KnitHat {
        shell(
            builder,
            [28, 32],
            &paint(Pattern::Ribs),
            |d| above(d) / 0.1,
            |d| {
                // A little slack at the back.
                let slack = 0.014 * step(0.0, 0.8, d.z) * step(0.0, 0.5, d.y);
                below_top(head_at(d) + d * (0.026 + slack))
            },
        );
        let band = Paint {
            color: hat.accent,
            ..paint(Pattern::Ribs)
        };
        let covers = |d: Vec3| (above(d) / 0.08).min((0.42 - above(d)) / 0.08);
        shell(builder, [40, 36], &band, covers, |d| head_at(d) + d * 0.037);
    } else {
        let tweed = paint(Pattern::Tweed);
        shell(
            builder,
            [28, 36],
            &tweed,
            |d| (above(d) - 0.10) / 0.1,
            |d| {
                // Wide and flat, and pulled to the front.
                let mut place = head_at(d) + d * Vec3::new(0.030, 0.022, 0.034);
                place.y = place.y.min(1.765 + 0.10 * place.z) + 0.010 * d.y.max(0.0);
                below_top(place)
            },
        );
        builder.ball([10, 24], &tweed, head, |d| {
            let place = Vec3::new(
                d.x * 0.080,
                1.706 + d.y * 0.010 - 2.6 * (d.x * 0.080).powi(2),
                -0.085 + d.z * 0.062 + 3.0 * (d.x * 0.080).powi(2),
            );
            // The peak points down a little.
            let place = place + Vec3::Y * 0.30 * (place.z + 0.085).min(0.0);
            (place, place)
        });
    }
}
