//! Blocks that are cut off, so that stairs of them become one smooth slope.

use game_core::slope::{Role, Slope};
use glam::{IVec3, Vec3};

use crate::mesh::{Builder, CUBE, Cell, Kind, Paint, Shape, Side, hash};

/// The number of the upper side in [`CUBE`].
const TOP: usize = 1;

/// Places around the edge of a block from above, along x and z. All folds of a cut block go from
/// its middle to one of them.
const RIM: [[f32; 2]; 8] = [
    [0.5, 1.0],
    [1.0, 1.0],
    [1.0, 0.5],
    [1.0, 0.0],
    [0.5, 0.0],
    [0.0, 0.0],
    [0.0, 0.5],
    [0.0, 1.0],
];

fn surface(slope: Slope, [x, z]: [f32; 2]) -> Vec3 {
    Vec3::new(x, slope.height(x.into(), z.into()) as f32, z)
}

/// The flat parts of the top of a cut block.
fn facets(slope: Slope) -> Vec<Vec<Vec3>> {
    let middle = surface(slope, [0.5; 2]);
    let rim = |index: usize| surface(slope, RIM[index % 8]);
    let facing = |index| {
        (rim(index) - middle)
            .cross(rim(index + 1) - middle)
            .normalize()
    };
    let is_fold = |index: usize| facing(index).dot(facing(index + 7)) < 0.999;
    let folds: Vec<_> = (0..8).filter(|&index| is_fold(index)).collect();
    if folds.is_empty() {
        return vec![[1, 3, 5, 7].map(rim).to_vec()];
    }
    let ends = folds.iter().skip(1).copied().chain([folds[0] + 8]);
    (folds.iter().zip(ends))
        .map(|(&start, end)| {
            // A straight fold through the middle needs no point there.
            let is_half = folds.len() == 2 && end - start == 4;
            let inner = (start + 1..end).filter(|index| index % 2 == 1);
            let points = [start].into_iter().chain(inner).chain([end]).map(rim);
            (!is_half)
                .then_some(middle)
                .into_iter()
                .chain(points)
                .collect()
        })
        .collect()
}

/// How high a block is at the start, the middle and the end of an upright side.
fn outline(slope: Slope, normal: IVec3) -> [f32; 3] {
    [0.0, 0.5, 1.0].map(|along| {
        let at = |normal: i32| match normal {
            0 => along,
            _ => normal.max(0) as f32,
        };
        surface(slope, [at(normal.x), at(normal.z)]).y
    })
}

/// The corners of all flat parts of a block, from 0 to 1, each with its side in [`CUBE`].
/// Counter-clockwise seen from outside.
pub fn faces(slope: Slope) -> Vec<(usize, Vec<Vec3>)> {
    let mut faces: Vec<_> = (facets(slope).into_iter())
        .map(|points| (TOP, points))
        .collect();
    for (side, (u, v)) in CUBE.into_iter().enumerate() {
        let normal = u.cross(v);
        let corner = |along: IVec3, up: f32| ((normal + along).as_vec3() * 0.5 + 0.5).with_y(up);
        if normal.y < 0 {
            let points = [-u - v, u - v, u + v, v - u].map(|along| corner(along, 0.0));
            faces.push((side, points.to_vec()));
        }
        if normal.y != 0 {
            continue;
        }
        let along = if u.y == 0 { u } else { v };
        let [first, middle, last] = outline(slope, normal);
        let mut points = vec![corner(-along, 0.0), corner(along, 0.0)];
        // Without points that change nothing, so that they are the same as those of the top and of
        // the next block.
        if last > 0.0 {
            points.push(corner(along, last));
        }
        if middle != (first + last) / 2.0 {
            points.push(corner(IVec3::ZERO, middle));
        }
        if first > 0.0 {
            points.push(corner(-along, first));
        }
        if points.len() < 3 {
            continue;
        }
        if along == v {
            points.reverse();
        }
        faces.push((side, points));
    }
    faces
}

impl Builder<'_> {
    pub fn role(&self, pos: IVec3) -> Role {
        match self.cell(pos) {
            Cell::Outside => Role::Solid,
            Cell::Air => Role::Open,
            Cell::Block(look, ..) => self.looks.0[usize::from(look)].role,
        }
    }

    pub fn slope(&self, pos: IVec3) -> Slope {
        if self.role(pos) != Role::Slope {
            return Slope::WHOLE;
        }
        Slope::new(|there| self.role(pos + IVec3::from(there)))
    }

    /// Whether the block in front of a side hides all of it.
    pub fn is_covered(&self, pos: IVec3, normal: IVec3) -> bool {
        let front = pos + normal;
        if self.is_opaque(front) {
            return true;
        }
        if !self.has_shape(front, Shape::Cube) || normal.y < 0 {
            return false;
        }
        // The bottom of a block is always whole.
        let own = outline(self.slope(pos), normal);
        let other = outline(self.slope(front), -normal);
        normal.y > 0 || own.iter().zip(other).all(|(own, other)| *own <= other)
    }

    pub fn add_slope(&mut self, pos: IVec3, look: u16, slope: Slope) {
        for (side, points) in faces(slope) {
            let (u, v) = CUBE[side];
            let front = pos + u.cross(v);
            // Behind rounded edges, a part of the side shows.
            let is_hidden = self.is_covered(pos, u.cross(v)) && !self.is_round(front, u, v);
            if side == TOP || !is_hidden && self.cell(front) != Cell::Outside {
                self.add_face(pos, look, side, &points);
            }
        }
    }

    /// Whether any edge around a side of a cube is rounded.
    fn is_round(&self, pos: IVec3, u: IVec3, v: IVec3) -> bool {
        self.is_opaque(pos)
            && self.rounding(pos) > 0.0
            && [(u, v), (u, -v), (-u, v), (-u, -v)]
                .into_iter()
                .any(|(a, b)| self.is_rounded(pos, a, b))
    }

    /// Adds a flat part of a block, whose corners are from 0 to 1.
    fn add_face(&mut self, pos: IVec3, look: u16, side: usize, points: &[Vec3]) {
        let (u, v) = CUBE[side];
        let normal = (points[1] - points[0])
            .cross(points[2] - points[0])
            .normalize();
        let shades = self.corner_shades(pos + u.cross(v), u, v);
        let edges = [-u, u, -v, v].map(|edge| !self.has_shape(pos + edge, Shape::Cube));
        let kind = Kind::new(pos, look, Side::Cube(side), edges, Paint::Own);
        let random = hash(self.origin + pos, 0);
        let first = self.mesh.vertices.len() as u16;
        for &point in points {
            let [s, t] = [u, v].map(|along| point.dot(along.as_vec3()));
            let [a, b, c, d] = shades;
            let (low, high) = (a + (b - a) * s, c + (d - c) * s);
            let brightness = low + (high - low) * t;
            // The sides with a level top have four corners.
            let is_below_slope = side != TOP && points.len() != 4 && point.y > 0.0;
            let place = [s, t, random, f32::from(u8::from(is_below_slope))];
            self.add_vertex(kind, pos.as_vec3() + point, normal, brightness, place);
        }
        for corner in 1..points.len() as u16 - 1 {
            self.add_triangles(kind, [first, first + corner, first + corner + 1]);
        }
    }
}
