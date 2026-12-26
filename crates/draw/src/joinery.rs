//! Doors and ladders: blocks that are put together from boards with soft edges.

use std::f32::consts::FRAC_PI_2;

use game_core::block::Facing;
use glam::{BVec3, IVec3, Mat3, Vec3};

use crate::mesh::{Builder, CUBE, Cell, Kind, Paint, Shape, Side, Style, hash};

/// How thick a door is, and how wide it is between the posts.
const DOOR: f32 = 0.08;
const DOOR_WIDTH: f32 = 0.84;
/// How far a door is above the ground.
const GAP: f32 = 0.02;
/// Where the frame of a door starts and ends, from the middle of the block to its front.
const FRAME: [f32; 2] = [0.36, 0.53];

/// The paint of a part. The numbers are known to `patterns/shared.wgsl`.
#[derive(Clone, Copy)]
enum Wood {
    /// The first color.
    First = 0,
    Second = 1,
    /// The third color, smooth.
    Metal = 2,
    /// The first color, but darker.
    Dark = 3,
    /// Anything between the first two colors.
    Mixed = 4,
}

/// Where the parts of something are: turned by quarters, and moved in the block. Then the whole
/// block can be mirrored, before it is turned to where it faces.
#[derive(Clone, Copy)]
struct Frame {
    turn: Mat3,
    at: Vec3,
    is_mirrored: bool,
    facing: Mat3,
    /// The middle of the foot of the block.
    foot: Vec3,
}

impl Frame {
    fn new(pos: IVec3, facing: Facing) -> Self {
        Self {
            turn: Mat3::IDENTITY,
            at: Vec3::ZERO,
            is_mirrored: false,
            facing: quarter_turns(facing as u8),
            foot: pos.as_vec3() + Vec3::new(0.5, 0.0, 0.5),
        }
    }

    fn place(&self, point: Vec3) -> Vec3 {
        self.foot + self.direction(self.turn * point + self.at)
    }

    /// Where a direction in the block points in the end.
    fn direction(&self, mut there: Vec3) -> Vec3 {
        if self.is_mirrored {
            there.x = -there.x;
        }
        self.facing * there
    }
}

/// A board from `low` to `high`.
#[derive(Clone, Copy)]
struct Board {
    low: Vec3,
    high: Vec3,
    wood: Wood,
    /// How far it is turned around its middle, seen from the front.
    tilt: f32,
    /// Whether it goes on in the block below and above.
    goes_on: [bool; 2],
}

fn board(low: [f32; 3], high: [f32; 3], wood: Wood) -> Board {
    Board {
        low: low.into(),
        high: high.into(),
        wood,
        tilt: 0.0,
        goes_on: [false; 2],
    }
}

/// The lowest and the highest corner of a ladder in its block.
pub fn ladder_bounds(facing: Facing) -> (Vec3, Vec3) {
    let turn = quarter_turns(facing as u8);
    let [a, b] = [Vec3::new(-0.42, 0.0, -0.5), Vec3::new(0.42, 1.0, -0.32)]
        .map(|corner| turn * corner + Vec3::new(0.5, 0.0, 0.5));
    (a.min(b), a.max(b))
}

impl Builder<'_> {
    /// Adds the part of a door in one block. The lower one of two draws both, so that they are one
    /// door with boards, hinges and a handle where they belong.
    pub fn add_door(&mut self, pos: IVec3, look: u16, facing: Facing, open: bool) {
        if self.style == Style::Plain {
            let turn = quarter_turns(if open { 3 } else { 0 });
            let place = Frame {
                turn,
                ..Frame::new(pos, facing)
            };
            let slab = board([-0.5, 0.0, 0.4], [0.5, 1.0, 0.48], Wood::First);
            return self.add_board(pos, look, place, slab);
        }
        let is_part = |up: i32| self.cell(pos + IVec3::Y * up) == self.cell(pos);
        let (below, above) = (is_part(-1), is_part(1));
        if below && !above && !is_part(-2) {
            return;
        }
        let is_pair = above && !below && !is_part(2);
        let (is_foot, is_top) = (!below, !above || is_pair);
        let height = if is_pair { 2.0 } else { 1.0 };
        let goes_on = [!is_foot, !is_top];

        let mut block = Frame::new(pos, facing);
        // The right one of two next to each other has its hinges on the right.
        let is_beside = |right: f32| {
            let there = pos + (block.facing * Vec3::X * right).as_ivec3();
            matches!(self.cell(there), Cell::Block(other, Shape::Door, turn)
                if other == look && turn.facing == facing)
        };
        block.is_mirrored = is_beside(-1.0) && !is_beside(1.0);

        let [back, front] = FRAME;
        let post = 0.5 - DOOR_WIDTH / 2.0 - 0.005;
        let post_top = height - if is_top { 0.1 } else { 0.0 };
        for x in [-0.5, 0.5 - post] {
            let post = Board {
                goes_on,
                ..board([x, 0.0, back], [x + post, post_top, front], Wood::Dark)
            };
            self.add_board(pos, look, block, post);
        }
        if is_top {
            let (low, high) = (
                [-0.5, height - 0.12, back - 0.01],
                [0.5, height, front + 0.015],
            );
            self.add_board(pos, look, block, board(low, high, Wood::Dark));
        }

        // From the hinges to the handle, with the front towards the front.
        let (turn, at) = if open {
            (quarter_turns(1), Vec3::new(-0.435, GAP, back - 0.005))
        } else {
            (Mat3::IDENTITY, Vec3::new(-DOOR_WIDTH / 2.0, GAP, 0.44))
        };
        let door = Frame { turn, at, ..block };
        let (low, high) = (
            if is_foot { 0.0 } else { -GAP },
            height - if is_top { 0.13 } else { GAP },
        );
        self.add_upright_boards(pos, look, door, [low, high], goes_on);

        let hinges: &[f32] = match (is_pair, is_foot && is_top) {
            (true, _) => &[0.29, 1.57],
            (_, true) => &[0.18, 0.66],
            _ => &[0.48],
        };
        self.add_hinges(pos, look, door, hinges);
        if is_pair {
            let half = DOOR / 2.0;
            let (low, high) = ([-0.225, 0.87, -half - 0.03], [1.065, 0.99, -half + 0.01]);
            let brace = Board {
                tilt: -1.03,
                ..board(low, high, Wood::Dark)
            };
            self.add_board(pos, look, door, brace);
        }
        if is_foot {
            self.add_handles(pos, look, door, if is_pair { 0.95 } else { 0.43 });
        }
    }

    fn add_upright_boards(
        &mut self,
        pos: IVec3,
        look: u16,
        door: Frame,
        [low, high]: [f32; 2],
        goes_on: [bool; 2],
    ) {
        let half = DOOR / 2.0;
        let mut left = 0.0;
        for width in [0.175, 0.16, 0.18, 0.155, 0.17] {
            let right = left + width;
            let upright = Board {
                goes_on,
                ..board([left, low, -half], [right, high, half], Wood::Mixed)
            };
            self.add_board(pos, look, door, upright);
            left = right;
        }
    }

    /// Adds iron hinges on the front, each with a board across the back.
    fn add_hinges(&mut self, pos: IVec3, look: u16, door: Frame, heights: &[f32]) {
        let half = DOOR / 2.0;
        for &height in heights {
            let (low, high) = (
                [0.05, height - 0.07, -half - 0.035],
                [DOOR_WIDTH - 0.05, height + 0.07, -half + 0.01],
            );
            self.add_board(pos, look, door, board(low, high, Wood::Dark));
            let (low, high) = (
                [-0.01, height - 0.035, half - 0.01],
                [0.56, height + 0.035, half + 0.018],
            );
            self.add_board(pos, look, door, board(low, high, Wood::Metal));
            let (at, size) = (Vec3::new(0.57, height, half), Vec3::new(0.055, 0.055, 0.02));
            self.add_knob(pos, look, door, at, size);
        }
    }

    /// Adds a plate with a handle to pull on both sides.
    fn add_handles(&mut self, pos: IVec3, look: u16, door: Frame, height: f32) {
        let half = DOOR / 2.0;
        for side in [-1.0, 1.0] {
            let slab = |[y, z]: [f32; 2], size: [f32; 3]| {
                let middle = Vec3::new(0.74, height + y, (half + z) * side);
                let size = Vec3::from(size) / 2.0;
                board((middle - size).into(), (middle + size).into(), Wood::Metal)
            };
            for part in [
                slab([0.0, 0.005], [0.075, 0.27, 0.025]),
                slab([0.08, 0.04], [0.04, 0.04, 0.07]),
                slab([-0.08, 0.04], [0.04, 0.04, 0.07]),
                slab([0.0, 0.075], [0.045, 0.22, 0.035]),
            ] {
                self.add_board(pos, look, door, part);
            }
        }
    }

    /// Adds two rails that run on through all ladders above each other, and four rungs.
    pub fn add_ladder(&mut self, pos: IVec3, look: u16, facing: Facing) {
        let place = Frame::new(pos, facing);
        if self.style == Style::Plain {
            let slab = board([-0.35, 0.0, -0.46], [0.35, 1.0, -0.36], Wood::Second);
            return self.add_board(pos, look, place, slab);
        }
        let goes_on = [-IVec3::Y, IVec3::Y].map(|next| self.cell(pos + next) == self.cell(pos));
        for x in [-0.29, 0.29] {
            let rail = Board {
                goes_on,
                ..board(
                    [x - 0.055, 0.0, -0.46],
                    [x + 0.055, 1.0, -0.36],
                    Wood::First,
                )
            };
            self.add_board(pos, look, place, rail);
        }
        for rung in 0..4_u32 {
            let random = |salt| hash(self.origin + pos, 60 + 4 * rung + salt) - 0.5;
            let y = 0.125 + 0.25 * rung as f32 + 0.02 * random(0);
            let (left, right) = (-0.395 + 0.03 * random(1), 0.395 + 0.03 * random(2));
            let rung = Board {
                tilt: 0.07 * random(3),
                ..board(
                    [left, y - 0.037, -0.41],
                    [right, y + 0.037, -0.325],
                    Wood::Second,
                )
            };
            self.add_board(pos, look, place, rung);
        }
    }

    fn add_knob(&mut self, pos: IVec3, look: u16, frame: Frame, at: Vec3, size: Vec3) {
        let kind = Kind::new(pos, look, Side::Ball, [false; 4], Paint::Heads);
        let level = usize::from(self.detail);
        let half = frame.direction(frame.turn * size).abs();
        let axes = Mat3::from_diagonal(half);
        let finish = |point: Vec3, facing| (facing, 0.9, 0.5 + 0.5 * point.y);
        self.add_ball(kind, frame.place(at), axes, level, 0.0, finish);
    }

    fn add_board(&mut self, pos: IVec3, look: u16, frame: Frame, board: Board) {
        let middle = frame.place((board.low + board.high) / 2.0);
        // Turns are by quarters, so the board stays along the axes until it is tilted.
        let half = (frame.direction(frame.turn * (board.high - board.low)) / 2.0).abs();
        let axis = frame.direction(frame.turn * Vec3::Z).normalize();
        let tilt = if frame.is_mirrored {
            -board.tilt
        } else {
            board.tilt
        };
        let tilt = Mat3::from_axis_angle(axis, tilt);
        let radius = if self.detail == 0 || self.style != Style::Full {
            0.0
        } else {
            0.02_f32.min(half.min_element() * 0.8)
        };
        let [below, above] = board.goes_on;
        // Hardly ever seen, and without it any number of boards fits.
        let below = below || self.style == Style::Plain;
        let random = hash((middle * 97.0).as_ivec3() + self.origin * 97, 7);

        for (side, (u, v)) in CUBE.into_iter().enumerate() {
            let normal = u.cross(v);
            if (normal == IVec3::Y && above) || (normal == -IVec3::Y && below) {
                continue;
            }
            let length = |along: IVec3| 2.0 * half.dot(along.as_vec3().abs());
            let steps = |along: IVec3| {
                let part = radius / length(along);
                if radius > 0.0 {
                    vec![0.0, part, 1.0 - part, 1.0]
                } else {
                    vec![0.0, 1.0]
                }
            };
            let ends = |along: IVec3| {
                if along == IVec3::Y {
                    [!below, !above]
                } else {
                    [true; 2]
                }
            };
            let ([a, b], [c, d]) = (ends(u), ends(v));
            let kind = Kind::new(
                pos,
                look,
                Side::Cube(side),
                [a, b, c, d],
                Paint::Part(board.wood as u8),
            )
            .with_extra((random * 64.0) as u32);
            let (along_u, along_v) = (steps(u), steps(v));
            let first = self.mesh.vertices.len() as u16;
            for &t in &along_v {
                for &s in &along_u {
                    let flat = half
                        * (normal + u + v).as_vec3().abs()
                        * (normal.as_vec3()
                            + u.as_vec3() * (2.0 * s - 1.0)
                            + v.as_vec3() * (2.0 * t - 1.0));
                    let inner = flat.clamp(radius - half, half - radius);
                    let sharp = BVec3::new(false, if flat.y > 0.0 { above } else { below }, false);
                    let inner = Vec3::select(sharp, flat, inner);
                    let facing = (flat - inner).normalize_or(normal.as_vec3());
                    let at = middle + tilt * (inner + facing * radius);
                    // In steps of 2 blocks, so that the shader knows how large it is.
                    let place = [s, t, length(u) / 2.0, length(v) / 2.0];
                    self.add_vertex(kind, at, tilt * facing, 0.9, place);
                }
            }
            let width = along_u.len() as u16;
            for row in 0..along_v.len() as u16 - 1 {
                for column in 0..width - 1 {
                    let a = first + row * width + column;
                    let corners = [a, a + 1, a + 1 + width, a, a + 1 + width, a + width];
                    self.mesh.indices.extend(corners);
                }
            }
        }
    }
}

/// From the south towards the east.
fn quarter_turns(count: u8) -> Mat3 {
    // Exact, so that boards stay along the axes.
    let turn = Mat3::from_rotation_y(f32::from(count) * FRAC_PI_2);
    Mat3::from_cols(
        turn.x_axis.round(),
        turn.y_axis.round(),
        turn.z_axis.round(),
    )
}
