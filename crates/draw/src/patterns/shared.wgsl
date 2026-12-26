// What patterns share. Each pattern has a file with a function of its name, which gets a `Place`
// and returns its `Paint`. Leaves and plants are no cubes, so theirs are a little different.
//
// The outline of each block has a tint of its third color, `c`, whatever the pattern does with it.
// `outline_fragment` in `scene.wgsl` draws it. Glass has no outline.

// The numbers of `Wood` in `joinery.rs`.
const SECOND_WOOD = 1u;
const METAL = 2u;
const DARK_WOOD = 3u;
const MIXED_WOOD = 4u;

// A place on a side of a block.
struct Place {
    // The three colors of the item.
    a: vec3f,
    b: vec3f,
    c: vec3f,
    // Which side of the cube, such as `UP`. On upright sides, up in `face`, `p` and `q` is up in
    // the world.
    side: u32,
    // Whether this is the top or the underside of a slope.
    is_slope: bool,
    // The place on this side of the block from 0 to 1.
    face: vec2f,
    // The place along the side for the whole world, so that patterns go on from block to block.
    p: vec2f,
    // The same, but not quite straight, for lines.
    q: vec2f,
    world: vec3f,
    block: vec3f,
    // The distance to the start and end of the two directions along the side.
    to_edges: vec4f,
    // 1 for each of these edges where nothing goes on.
    open: vec4f,
    // Whether the first of these directions is the second one of `face`.
    swapped: bool,
    // The size of this side of a board, for doors and ladders, in the same directions.
    size: vec2f,
    // The size of a pixel in blocks. Nothing may be finer, or it would flicker.
    pixel: f32,
    // From 1 to 0, where details are left out.
    near: f32,
    // `packed` in `Vertex` in `mesh.rs`.
    packed: u32,
}

// How a place is painted.
struct Paint {
    color: vec3f,
    // Less than 1 lets one see through.
    alpha: f32,
    // From 0 to 1, where 1 is as bright as the paint, however dark it is around.
    shine: f32,
    // How strong the ink lines of the pattern are here.
    ink: f32,
    // How strong the line is where the next block goes on.
    seam_ink: f32,
    // Only for layers: how fine the uneven paint is that goes over all of them, and as `z`, where it
    // starts, so that pieces next to each other differ. Patterns have it in their color.
    wash: vec3f,
}

// The same as `Layer` in `looks.rs`. Each kind has a file in `layers/` with a function of its name
// and `_layer`, which gets the layer, the place and the `Paint` below, and returns the new one.
struct Layer {
    color: vec3f,
    kind: u32,
    strength: f32,
    amount: f32,
    // How many layers are before it.
    number: f32,
}

// Only a color, to start with.
fn painted(color: vec3f) -> Paint {
    return Paint(color, 1.0, 0.0, 0.0, 0.4, vec3f(0.8, 0.8, 0.0));
}

// 1 where noise is more than a limit. `pixel` is the size of a pixel in units of `p`.
fn patches(limit: f32, p: vec2f, pixel: f32) -> f32 {
    return soft_step(limit, noise(p), 0.03 + pixel);
}

// A line where `d` is 0, thicker in some places.
fn pen_line(d: f32, p: vec2f, width: f32, pixel: f32) -> f32 {
    let w = width * (0.6 + 0.8 * noise(p * 3.1));
    return smoothstep(w + pixel, w - pixel * 0.3, abs(d));
}

// The same with gaps.
fn pen(d: f32, p: vec2f, width: f32, pixel: f32) -> f32 {
    return pen_line(d, p, width, pixel) * smoothstep(0.22, 0.32, noise(p * 1.7 + 50.0));
}

// Bricks or boards of a size, with every other row moved by half of one. Returns the distance
// to the nearest gap, and a random number for the piece.
fn piece(p: vec2f, size: vec2f, pixel: f32) -> vec2f {
    let row = floor(p.y / size.y);
    let x = p.x / size.x + row * 0.5;
    let at = vec2f(fract(x), fract(p.y / size.y)) * size;
    let d = min(at, size - at);
    let radius = 0.09;
    let nearest = min(d.x, d.y);
    let rounded = radius - length(max(radius - d, vec2f()));
    let random = mix(hash2(vec2f(floor(x), row) + 3.1), 0.5, smoothstep(0.1, 0.4, pixel));
    return vec2f(select(nearest, rounded, nearest < radius), random);
}

// A random number from 0 to 1 for each board of a door or ladder.
fn board_random(place: Place) -> f32 {
    return f32(place.packed >> 26) / 63.0;
}

// How large this side of the board is, in the directions of `face`.
fn board_size(place: Place) -> vec2f {
    return select(place.size, place.size.yx, place.swapped);
}

// A board or a metal part of a door or ladder, with its grain at `start`.
fn fitted_board(place: Place, start: vec2f) -> Paint {
    let a = place.a;
    let b = place.b;
    let pixel = place.pixel;

    var paint = painted(a);
    paint.seam_ink = 0.0;
    let part = paint_of(place.packed);
    let random = board_random(place);
    let ends = place.to_edges * place.size.xxyy + 9.0 * (1.0 - place.open);
    let edge = min(min(ends.x, ends.y), min(ends.z, ends.w));
    // Along the board and across it.
    let upright = board_size(place);
    var at = start;
    if upright.y > upright.x {
        at = at.yx;
    }
    switch part {
        case SECOND_WOOD: { paint.color = b; }
        case METAL: { paint.color = place.c; }
        case DARK_WOOD: { paint.color = a * vec3f(0.62, 0.62, 0.68); }
        case MIXED_WOOD: { paint.color = mix(a, b, random); }
        default: { paint.color = a; }
    }
    paint.color *= (1.0 + 0.10 * (random - 0.5)) * (1.0 + 1.3 * wash(at * vec2f(0.8, 2.6), pixel * 2.6));
    if part != METAL {
        let grain = noise(vec2f(at.x * 1.4, at.y * 16.0)) - 0.62;
        paint.ink = pen(grain * 0.09, at * vec2f(1.0, 9.0), 0.005, pixel * 0.5) * 0.4;
    }
    paint.ink = max(paint.ink, pen_line(edge, at, 0.008, pixel) * 0.8);
    return paint;
}
