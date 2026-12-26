//! Blocks that are cut off, so that stairs of them become one smooth slope.

use game_core::slope::{Role, Slope};
use glam::{IVec3, Vec3};

use crate::mesh::{Builder, CUBE, Cell, Kind, Paint, Shape, Side, Vertex, hash};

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

/// Less than this is no distance, in blocks.
const TINY: f32 = 1e-3;

/// The part of a flat shape where `inside` is not below 0. It must change evenly.
fn part(shape: &[Vertex], inside: impl Fn(&Vertex) -> f32) -> Vec<Vertex> {
    let mut part = Vec::new();
    for (index, vertex) in shape.iter().enumerate() {
        let next = &shape[(index + 1) % shape.len()];
        let [here, there] = [vertex, next].map(&inside);
        if here > -TINY {
            part.push(*vertex);
        }
        if here.min(there) < -TINY && here.max(there) > TINY {
            part.push(vertex.mix(next, here / (here - there)));
        }
    }
    // Nothing, or only an edge of it.
    if part.len() < 3 || shape.iter().all(|vertex| inside(vertex) < TINY) {
        part.clear();
    }
    part
}

/// Directions across the lines through the middle of a cut block where its surface has a fold.
fn folds(slope: Slope) -> Vec<[f32; 2]> {
    let has_fold = |[x, z]: [f32; 2]| {
        // Beside the line, at both of its ends.
        [-0.4, 0.4].iter().any(|end| {
            let along = |side: f32| [0.5 - z * end + x * side, 0.5 + x * end + z * side];
            let [before, on, after] = [-0.05, 0.0, 0.05].map(|side| surface(slope, along(side)).y);
            (before + after - 2.0 * on).abs() > 1e-4
        })
    };
    [[1.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, -1.0]]
        .into_iter()
        .filter(|line| has_fold(*line))
        .collect()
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

fn upright(slope: Slope, thickness: Option<f64>, normal: IVec3) -> Ends {
    outline(slope, normal).map(|top| match thickness {
        Some(thickness) => [top - thickness as f32, top],
        None => [0.0, top],
    })
}

/// The corners of all flat parts of a block, each with its side in [`CUBE`]. The block is from 0
/// to 1, and what hangs from it below that. Counter-clockwise seen from outside. Triangles from
/// the first corner to all others fill each part.
pub fn faces(slope: Slope) -> Vec<(usize, Vec<Vec3>)> {
    let sides = upright_sides().map(|(side, normal)| {
        (
            side,
            corners(side, upright(slope, slope.thickness(), normal)),
        )
    });
    (caps(slope, slope.thickness()).into_iter())
        .chain(sides.filter(|(_, points)| points.len() > 2))
        .collect()
}

/// The top and the underside.
fn caps(slope: Slope, thickness: Option<f64>) -> Vec<(usize, Vec<Vec3>)> {
    let tops = facets(slope);
    let mut caps: Vec<_> = tops.iter().map(|points| (TOP, points.clone())).collect();
    let Some(thickness) = thickness else {
        caps.push((BOTTOM, floor()));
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

/// The lower side of a block.
fn floor() -> Vec<Vec3> {
    vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 0.0, 1.0), Vec3::Z]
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

    /// What is cut off the block at `pos`.
    pub fn slope(&self, pos: IVec3) -> Slope {
        if self.role(pos).is_slope() {
            self.slopes.get(&pos).copied().unwrap_or(Slope::WHOLE)
        } else {
            Slope::WHOLE
        }
    }

    /// The look of the wall that a slope at `pos` stands on. The wall is drawn up to the underside
    /// of the slope, which looks as thick as over an empty place. A whole block that could form
    /// slopes itself is a part of the wall if it stands on one.
    fn wall_below(&self, pos: IVec3) -> Option<u16> {
        let below = pos - IVec3::Y;
        let wall = if self.role(below).is_slope() {
            below - IVec3::Y
        } else {
            below
        };
        let look = match self.cell(wall) {
            Cell::Block(look, Shape::Cube, _) if !self.role(wall).is_slope() => look,
            _ => return None,
        };
        let is_wall = self.looks.0[usize::from(look)].is_wall;
        (is_wall && self.slope(pos) != Slope::WHOLE).then_some(look)
    }

    /// The look of a block that is a part of the wall below a slope.
    pub fn wall_up_to_slope(&self, pos: IVec3) -> Option<u16> {
        let above = pos + IVec3::Y;
        (self.role(above).is_slope() && self.is_whole(pos)).then(|| self.wall_below(above))?
    }

    /// How thick the slope at `pos` is, and how thick it looks, or `None` where it goes down to
    /// the bottom of its place.
    fn thicknesses(&self, pos: IVec3) -> [Option<f64>; 2] {
        let Role::Slope(thickness) = self.role(pos) else {
            return [None; 2];
        };
        let solid = self.slope(pos).thickness();
        let over_wall = || self.wall_below(pos).map(|_| thickness);
        [solid, solid.or_else(over_wall)]
    }

    /// How thick the slope at `pos` looks.
    fn thickness(&self, pos: IVec3) -> Option<f64> {
        let [_, seen] = self.thicknesses(pos);
        seen
    }

    /// An upright side of what looks like the slope.
    fn upright(&self, pos: IVec3, normal: IVec3) -> Ends {
        upright(self.slope(pos), self.thickness(pos), normal)
    }

    /// Whether a slope hangs into this place, where nothing else is.
    pub fn is_below_slope(&self, pos: IVec3) -> bool {
        self.is_empty(pos) && self.slope(pos + IVec3::Y).thickness().is_some()
    }

    /// Whether the blocks in front of a side hide all of it.
    pub fn is_covered(&self, pos: IVec3, normal: IVec3) -> bool {
        if self.is_opaque(pos + normal) {
            // Up and down, a slope over a wall is solid. To the sides, its band is not all.
            let [solid, seen] = self.thicknesses(pos);
            if solid.is_none() && (normal.y != 0 || seen.is_none()) {
                return true;
            }
        }
        self.is_part_covered(pos, normal, self.upright(pos, normal))
    }

    /// The same for a part of a side. `own` counts only for the upright ones.
    fn is_part_covered(&self, pos: IVec3, normal: IVec3, own: Ends) -> bool {
        let front = pos + normal;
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
                // All that is solid counts, whatever it looks like.
                let slope = self.slope(there);
                upright(slope, slope.thickness(), -normal).map(|ends| ends.map(|end| end + up))
            } else {
                [[up; 2]; 3]
            }
        });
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
        let hangs = |pos| self.thickness(pos).is_some();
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
                    .map(|(pos, normal)| self.upright(pos, normal));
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
        let own = self.upright(pos, normal);
        let hidden = self.upright(pos + normal, -normal);
        let is_level = (own.iter().zip(hidden)).all(|(own, hidden)| own[1] == hidden[1]);
        if self.thickness(pos + normal).is_none() || !is_level {
            return own;
        }
        [0, 1, 2].map(|at| [own[at][0], hidden[at][0].max(own[at][0])])
    }

    pub fn add_slope(&mut self, pos: IVec3, look: u16, slope: Slope) {
        let thickness = self.thickness(pos);
        for (side, points) in caps(slope, thickness) {
            let is_underside = side == BOTTOM && thickness.is_some();
            let inside = self.looks.0[usize::from(look)].inside;
            let look = if is_underside { inside } else { look };
            let start = self.mesh.lengths();
            self.add_face(pos, look, side, &points, None);
            if side == BOTTOM && self.is_covered(pos, IVec3::NEG_Y) {
                self.keep_at_rounded_edges(start, pos);
            }
        }
        for (side, normal) in upright_sides() {
            let ends = self.shown(pos, normal);
            let points = corners(side, ends);
            if points.len() > 2 && !self.is_hidden(pos, side, None) {
                let look = self.look_of_side(pos, look, normal);
                self.add_face(pos, look, side, &points, Some(ends));
            }
        }
        if let Some(wall) = self.wall_below(pos) {
            self.add_wall(pos, wall);
        }
    }

    /// The part of a wall that is in the place of the slope on top of it.
    fn add_wall(&mut self, pos: IVec3, look: u16) {
        let start = self.mesh.lengths();
        for (side, (u, v)) in CUBE.into_iter().enumerate() {
            let normal = u.cross(v);
            let own = (normal.y == 0).then(|| {
                let tops = self.upright(pos, normal).map(|[low, _]| low.max(0.0));
                tops.map(|top| [0.0, top])
            });
            let is_nothing = own.is_some_and(|own| own.iter().all(|[_, top]| *top == 0.0));
            if side == BOTTOM {
                for (a, b) in [(u, v), (u, -v), (-u, v), (-u, -v)] {
                    self.add_notch(pos, look, side, a, b);
                }
                continue;
            }
            if side == TOP || is_nothing || self.is_hidden(pos, side, own) {
                continue;
            }
            let start = (IVec3::ONE + normal - u - v).as_vec3() / 2.0;
            let (u, v) = (u.as_vec3(), v.as_vec3());
            let points = [start, start + u, start + u + v, start + v];
            self.add_face(pos, look, side, &points, None);
        }
        self.cut_at_slope(start, pos);
    }

    /// Leaves only what shows of the lower side of the slope at `pos`, which was added to the mesh
    /// since that was as long as `start`: the block below hides all but the notches at its rounded
    /// upright edges. The outline of anything more would show as a line across the wall.
    fn keep_at_rounded_edges(&mut self, start: [usize; 2], pos: IVec3) {
        let below = pos - IVec3::Y;
        let radius = self.rounding(below);
        let vertices = self.mesh.vertices.split_off(start[0]);
        let indices = self.mesh.indices.split_off(start[1]);
        if radius == 0.0 {
            return;
        }
        for x in [IVec3::X, IVec3::NEG_X] {
            for z in [IVec3::Z, IVec3::NEG_Z] {
                if !self.is_rounded(below, x, z) {
                    continue;
                }
                let corner = pos.as_vec3() + 0.5 + (x + z).as_vec3() * 0.5;
                // The notch is on the outer side of a straight line between its ends.
                let notch = |vertex: &Vertex| {
                    let away = (vertex.position() - corner).abs();
                    radius - away.x - away.z
                };
                for triangle in indices.as_chunks::<3>().0 {
                    let triangle = triangle.map(|index| vertices[usize::from(index) - start[0]]);
                    self.add_piece(&part(&triangle, notch));
                }
            }
        }
    }

    /// Adds a flat shape. Triangles from its first corner to all others fill it.
    fn add_piece(&mut self, piece: &[Vertex]) {
        let first = self.mesh.vertices.len() as u16;
        for corner in 2..piece.len() as u16 {
            (self.mesh.indices).extend([first, first + corner - 1, first + corner]);
        }
        self.mesh.vertices.extend(piece);
    }

    /// How far a place is below the underside of the slope at `pos`, if that has one.
    pub fn room_below(&self, pos: IVec3) -> Option<impl Fn(Vec3) -> f32 + use<>> {
        let slope = self.slope(pos);
        let thickness = self.thickness(pos)?;
        Some(move |place: Vec3| {
            let at = place - pos.as_vec3();
            (slope.height(at.x.into(), at.z.into()) - thickness) as f32 - at.y
        })
    }

    /// Cuts what was added to the mesh since it was as long as `start` where the underside of the
    /// slope at `pos` is, and leaves only what is below that.
    pub fn cut_at_slope(&mut self, start: [usize; 2], pos: IVec3) {
        let Some(room_below) = self.room_below(pos) else {
            return;
        };
        let room = |vertex: &Vertex| room_below(vertex.position());
        let folds = folds(self.slope(pos));
        let vertices = self.mesh.vertices.split_off(start[0]);
        let indices = self.mesh.indices.split_off(start[1]);
        // The new numbers of corners that stay.
        let mut kept = vec![None; vertices.len()];
        for triangle in indices.as_chunks::<3>().0 {
            let numbers = triangle.map(|index| usize::from(index) - start[0]);
            let mut pieces = vec![numbers.map(|number| vertices[number]).to_vec()];
            for fold in &folds {
                let away = |vertex: &Vertex| {
                    let at = vertex.position() - pos.as_vec3() - 0.5;
                    at.x * fold[0] + at.z * fold[1]
                };
                pieces = (pieces.iter())
                    .flat_map(|piece| [part(piece, away), part(piece, |vertex| -away(vertex))])
                    .filter(|piece| piece.len() > 2)
                    .collect();
            }
            let mesh = &mut self.mesh;
            if (pieces.iter().flatten()).all(|vertex| room(vertex) > -TINY) {
                for number in numbers {
                    let new = *kept[number].get_or_insert_with(|| {
                        mesh.vertices.push(vertices[number]);
                        mesh.vertices.len() as u16 - 1
                    });
                    mesh.indices.push(new);
                }
                continue;
            }
            for piece in pieces {
                self.add_piece(&part(&piece, room));
            }
        }
    }

    /// Whether nothing of a side can be seen, or of the part `own` of it.
    fn is_hidden(&self, pos: IVec3, side: usize, own: Option<Ends>) -> bool {
        let (u, v) = CUBE[side];
        let normal = u.cross(v);
        let front = pos + normal;
        if self.cell(front) == Cell::Outside {
            return true;
        }
        let is_covered = own.map_or_else(
            || self.is_covered(pos, normal),
            |own| self.is_part_covered(pos, normal, own),
        );
        // Behind rounded edges, a part of the side shows. Those of the block below count only
        // for what goes down to it, or the outline of the side would show next to them.
        let goes_down = || {
            let own = own.unwrap_or_else(|| self.upright(pos, normal));
            own.iter().any(|[low, _]| *low < 0.0)
        };
        is_covered
            && !self.is_round(front, u, v)
            && !(self.is_round(front - IVec3::Y, u, v) && goes_down())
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
