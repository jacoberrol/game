//! Blocks that are cut off, so that stairs of them become one smooth slope.

use game_core::slope::{Role, Slope};
use glam::{IVec3, Vec3};

use crate::mesh::{Builder, CUBE, Cell, Kind, Paint, Shape, Side, hash};

/// The numbers of the upper and the lower side in [`CUBE`].
const TOP: usize = 1;
const BOTTOM: usize = 4;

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

/// The lowest and the highest place of an upright side at its start, middle and end. The lowest
/// can be below the block, where the slope hangs into the place there.
type Ends = [[f32; 2]; 3];

fn upright(slope: Slope, normal: IVec3) -> Ends {
    outline(slope, normal).map(|top| match slope.thickness() {
        Some(thickness) => [top - thickness as f32, top],
        None => [0.0, top],
    })
}

/// The corners of all flat parts of a block, each with its side in [`CUBE`]. The block is from 0
/// to 1, and what hangs from it below that. Counter-clockwise seen from outside. Triangles from
/// the first corner to all others fill each part.
pub fn faces(slope: Slope) -> Vec<(usize, Vec<Vec3>)> {
    let sides = upright_sides().map(|(side, normal)| (side, corners(side, upright(slope, normal))));
    (caps(slope).into_iter())
        .chain(sides.filter(|(_, points)| points.len() > 2))
        .collect()
}

/// The top and the underside.
fn caps(slope: Slope) -> Vec<(usize, Vec<Vec3>)> {
    let tops = facets(slope);
    let mut caps: Vec<_> = tops.iter().map(|points| (TOP, points.clone())).collect();
    let Some(thickness) = slope.thickness() else {
        let points = [Vec3::ZERO, Vec3::X, Vec3::new(1.0, 0.0, 1.0), Vec3::Z];
        caps.push((BOTTOM, points.to_vec()));
        return caps;
    };
    caps.extend(tops.into_iter().map(|mut points| {
        points[1..].reverse();
        let down = Vec3::Y * thickness as f32;
        (
            BOTTOM,
            points.into_iter().map(|point| point - down).collect(),
        )
    }));
    caps
}

fn upright_sides() -> impl Iterator<Item = (usize, IVec3)> {
    let sides = CUBE.into_iter().map(|(u, v)| u.cross(v)).enumerate();
    sides.filter(|(_, normal)| normal.y == 0)
}

/// The corners of an upright side, none or less than three if nothing is left of it.
fn corners(side: usize, [first, middle, last]: Ends) -> Vec<Vec3> {
    let (u, v) = CUBE[side];
    let normal = u.cross(v);
    let along = if u.y == 0 { u } else { v };
    let corner = |part: f32, up: f32| {
        let along = along.as_vec3() * (part - 0.5);
        (normal.as_vec3() * 0.5 + 0.5 + along).with_y(up)
    };
    // Without points that change nothing, so that they are the same as those of the top and of
    // the next block.
    let has_middle = |end: usize| middle[end] != (first[end] + last[end]) / 2.0;
    let folds = [0, 1].map(|end| has_middle(end).then(|| corner(0.5, middle[end])));
    let mut points = Vec::new();
    points.extend(folds[0]);
    points.push(corner(1.0, last[0]));
    if last[1] > last[0] {
        points.push(corner(1.0, last[1]));
    }
    points.extend(folds[1]);
    if first[1] > first[0] {
        points.push(corner(0.0, first[1]));
    }
    points.push(corner(0.0, first[0]));
    if along == v {
        points.reverse();
    }
    // The shape can have an inner corner in the middle. Only from there, triangles to all others
    // stay inside.
    if let Some(fold) = folds[0].or(folds[1])
        && let Some(start) = points.iter().position(|point| *point == fold)
    {
        points.rotate_left(start);
    }
    points
}

impl Builder<'_> {
    pub fn role(&self, pos: IVec3) -> Role {
        match self.cell(pos) {
            Cell::Outside => Role::Solid,
            Cell::Air => Role::Empty,
            Cell::Block(look, ..) | Cell::Hanging(look) => self.looks.0[usize::from(look)].role,
        }
    }

    /// Whether only what hangs from the block above is left of the one here.
    pub fn is_hanging(&self, pos: IVec3) -> bool {
        Slope::is_hanging(|there| self.role(pos + IVec3::from(there)))
    }

    pub fn slope(&self, pos: IVec3) -> Slope {
        if self.is_empty(pos) || !self.role(pos).is_slope() {
            return Slope::WHOLE;
        }
        Slope::new(|there| self.role(pos + IVec3::from(there))).unwrap_or(Slope::WHOLE)
    }

    /// Whether a slope hangs into this place, where nothing else is.
    pub fn is_below_slope(&self, pos: IVec3) -> bool {
        self.is_empty(pos) && self.slope(pos + IVec3::Y).thickness().is_some()
    }

    /// Whether the blocks in front of a side hide all of it.
    pub fn is_covered(&self, pos: IVec3, normal: IVec3) -> bool {
        let front = pos + normal;
        if self.is_opaque(front) && self.slope(pos).thickness().is_none() {
            return true;
        }
        if normal.y != 0 {
            // A slope on top of a block goes down to it.
            return normal.y > 0 && self.has_shape(front, Shape::Cube);
        }
        // Slopes hang into the place below, and those above into this one.
        let layers = [-1, 0, 1].map(|up| {
            let there = front + IVec3::Y * up;
            let up = up as f32;
            if self.is_opaque(there) {
                [[up, up + 1.0]; 3]
            } else if self.has_shape(there, Shape::Cube) {
                upright(self.slope(there), -normal).map(|ends| ends.map(|end| end + up))
            } else {
                [[up; 2]; 3]
            }
        });
        let own = upright(self.slope(pos), normal);
        (0..3).all(|at| {
            let [mut low, high] = own[at];
            // Lower ones first, so that each goes on where the one before ends.
            for [from, to] in layers.map(|layer| layer[at]) {
                if from <= low + 1e-4 {
                    low = low.max(to);
                }
            }
            low >= high - 1e-4
        })
    }

    /// Whether what shows of a side of a block that can form slopes is seen from under the roof,
    /// where everything looks like its underside.
    fn is_under_roof(&self, pos: IVec3, normal: IVec3) -> bool {
        let front = pos + normal;
        let hangs = |pos| self.slope(pos).thickness().is_some();
        if normal.y != 0 {
            let around = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
            return normal.y < 0 && around.iter().any(|by| hangs(pos + by));
        }
        match self.cell(front) {
            Cell::Air | Cell::Hanging(_) => {
                // A block on a wall that is below others of the roof belongs to the roof.
                let is_in_roof = self.slope(pos + IVec3::Y) != Slope::WHOLE;
                self.is_below_slope(front)
                    || is_in_roof && self.is_below_slope(front + IVec3::Y)
                    || self.slope(pos) != Slope::WHOLE && self.is_opaque(front + IVec3::Y)
            }
            _ if self.is_opaque(front) => hangs(pos),
            _ => {
                let [own, other] = [(pos, normal), (front, -normal)]
                    .map(|(pos, normal)| upright(self.slope(pos), normal));
                hangs(front) && own.iter().zip(other).all(|(own, other)| own[1] <= other[1])
            }
        }
    }

    /// The look of a side of a block with a look.
    pub fn look_of_side(&self, pos: IVec3, look: u16, normal: IVec3) -> u16 {
        if self.role(pos).is_slope() && self.is_under_roof(pos, normal) {
            self.looks.0[usize::from(look)].inside
        } else {
            look
        }
    }

    /// An upright side without what the slope in front of it hides at the top. Otherwise its
    /// outline would show on the slope.
    fn shown(&self, pos: IVec3, normal: IVec3) -> Ends {
        let own = upright(self.slope(pos), normal);
        let next = self.slope(pos + normal);
        let hidden = upright(next, -normal);
        let is_level = (own.iter().zip(hidden)).all(|(own, hidden)| own[1] == hidden[1]);
        if next.thickness().is_none() || !is_level {
            return own;
        }
        [0, 1, 2].map(|at| [own[at][0], hidden[at][0].max(own[at][0])])
    }

    pub fn add_slope(&mut self, pos: IVec3, look: u16, slope: Slope) {
        for (side, points) in caps(slope) {
            let is_underside = side == BOTTOM && slope.thickness().is_some();
            if side == BOTTOM && !is_underside && self.is_hidden(pos, side) {
                continue;
            }
            let inside = self.looks.0[usize::from(look)].inside;
            let look = if is_underside { inside } else { look };
            self.add_face(pos, look, side, &points, None);
        }
        for (side, normal) in upright_sides() {
            let ends = self.shown(pos, normal);
            let points = corners(side, ends);
            if points.len() > 2 && !self.is_hidden(pos, side) {
                let look = self.look_of_side(pos, look, normal);
                self.add_face(pos, look, side, &points, Some(ends));
            }
        }
    }

    fn is_hidden(&self, pos: IVec3, side: usize) -> bool {
        let (u, v) = CUBE[side];
        let front = pos + u.cross(v);
        // Behind rounded edges, a part of the side shows.
        let mut fronts = [front, front - IVec3::Y].into_iter();
        self.cell(front) == Cell::Outside
            || self.is_covered(pos, u.cross(v)) && !fronts.any(|front| self.is_round(front, u, v))
    }

    /// Whether any edge around a side of a cube is rounded.
    fn is_round(&self, pos: IVec3, u: IVec3, v: IVec3) -> bool {
        self.is_opaque(pos)
            && self.rounding(pos) > 0.0
            && [(u, v), (u, -v), (-u, v), (-u, -v)]
                .into_iter()
                .any(|(a, b)| self.is_rounded(pos, a, b))
    }

    /// Adds a flat part of a block. `ends` is for upright sides.
    fn add_face(
        &mut self,
        pos: IVec3,
        look: u16,
        side: usize,
        points: &[Vec3],
        ends: Option<Ends>,
    ) {
        let (u, v) = CUBE[side];
        let normal = if ends.is_some() {
            u.cross(v).as_vec3()
        } else {
            (points[1] - points[0])
                .cross(points[2] - points[0])
                .normalize()
        };
        let shades = self.corner_shades(pos + u.cross(v), u, v);
        let edges = [-u, u, -v, v].map(|edge| !self.has_shape(pos + edge, Shape::Cube));
        let kind = Kind::new(pos, look, Side::Cube(side), edges, Paint::Own);
        let random = hash(self.origin + pos, 0);
        let first = self.mesh.vertices.len() as u16;
        // Upright sides reach a little further at an edge along the slope.
        let further = |point: Vec3| {
            let Some(ends) = ends else { return 0.0 };
            let along = if u.y == 0 { u } else { v };
            let at = (point.dot(along.as_vec3()) * 2.0) as usize;
            let end = usize::from(point.y == ends[at][1]);
            let is_level = ends[0][end] == ends[1][end] && ends[1][end] == ends[2][end];
            match end {
                _ if is_level => 0.0,
                1 => 1.0,
                _ => 0.5,
            }
        };
        for &point in points {
            let [s, t] = [u, v].map(|along| point.dot(along.as_vec3()).clamp(0.0, 1.0));
            let [a, b, c, d] = shades;
            let (low, high) = (a + (b - a) * s, c + (d - c) * s);
            let brightness = low + (high - low) * t;
            let place = [s, t, random, further(point)];
            self.add_vertex(kind, pos.as_vec3() + point, normal, brightness, place);
        }
        for corner in 1..points.len() as u16 - 1 {
            self.add_triangles(kind, [first, first + corner, first + corner + 1]);
        }
    }
}
