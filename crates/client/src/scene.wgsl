// Draws blocks. Each has a pattern that is worked out here from its place in the world, so
// there are no textures.

struct View {
    view_projection: mat4x4f,
    camera: vec4f,
    // The color, and the distance at which everything has faded to it.
    sky: vec4f,
}

// The same as `Material` in `world.rs`.
struct Material {
    // The three main colors, the color of lumps, three of flowers and three of autumn.
    colors: array<vec4f, 10>,
    pattern: vec4u,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<storage, read> materials: array<Material>;

// The numbers of `Pattern` in the catalog. Other numbers are plain.
const GRASS = 1u;
const DIRT = 2u;
const ROCK = 3u;
const LOG = 4u;
const LEAVES = 5u;
const PLANT = 6u;
const PLANKS = 7u;
const BRICK = 8u;
const GLASS = 9u;

// The numbers of `Side` in `mesh.rs`. Those before are the sides of a cube.
const UP = 1u;
const DOWN = 4u;
const BALL = 6u;
const SPROUT = 7u;

// The numbers of `Paint` in `mesh.rs`.
const HEADS = 2u;
const LUMPS = 3u;
const PETALS = 4u;
const AUTUMN = 7u;
const FLOWER_CENTER = 10u;

const INK = vec3f(0.055, 0.030, 0.040);
const FLOWER_CENTER_COLOR = vec3f(0.93, 0.62, 0.16);

// Brightness of surfaces that face along each axis, the same as for players.
const LIGHT_POSITIVE = vec3f(0.7, 1.0, 0.85);
const LIGHT_NEGATIVE = vec3f(0.6, 0.4, 0.5);
// Brightness of the darkest corners.
const CORNER_LIGHT = 0.45;
// How much to grow sides, in blocks for each block of distance.
const GAP_COVER = 0.0003;

// The two directions along each side of a cube, the same as `CUBE` in `mesh.rs`.
const SIDE_U = array(vec3f(0, 1, 0), vec3f(0, 0, 1), vec3f(1, 0, 0), vec3f(0, 0, 1), vec3f(1, 0, 0), vec3f(0, 1, 0));
const SIDE_V = array(vec3f(0, 0, 1), vec3f(1, 0, 0), vec3f(0, 1, 0), vec3f(0, 1, 0), vec3f(0, 0, 1), vec3f(1, 0, 0));

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) place: vec4f,
    @location(3) light: f32,
    @location(4) @interpolate(flat) packed: u32,
    @location(5) @interpolate(flat) block: vec3f,
    @location(6) @interpolate(flat) look: u32,
}

@vertex
fn vertex(
    @location(0) chunk: vec3f,
    // Unpacks `Vertex` in `mesh.rs`.
    @location(1) position: vec4i,
    @location(2) normal: vec4f,
    @location(3) packed: u32,
    @location(4) place: vec4f,
) -> VertexOutput {
    var world = chunk + vec3f(position.xyz) / 512.0;
    let side = side_of(packed);
    if side < BALL {
        // The corner of one side can be in the middle of the edge of another, and rounding
        // would leave tiny gaps there. Growing sides by a small part of a pixel closes them.
        // Rounded edges always have matching corners.
        let at = select(vec4f(), vec4f(1.0), place.xxyy == vec4f(0.0, 1.0, 0.0, 1.0));
        let grow = at * (1.0 - rounded_edges(packed)) * distance(world, view.camera.xyz) * GAP_COVER;
        world += SIDE_U[side] * (grow.y - grow.x) + SIDE_V[side] * (grow.w - grow.z);
    }
    return VertexOutput(
        view.view_projection * vec4f(world, 1.0),
        world,
        normal.xyz,
        place,
        normal.w,
        packed,
        chunk + vec3f((vec3u(packed) >> vec3u(0, 5, 10)) & vec3u(31)),
        u32(position.w) & 0xffff,
    );
}

fn side_of(packed: u32) -> u32 {
    return (packed >> 15) & 7;
}

// 1 for each edge that is rounded: at the start and end of the two directions.
fn rounded_edges(packed: u32) -> vec4f {
    return vec4f((vec4u(packed) >> vec4u(18, 19, 20, 21)) & vec4u(1));
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    // The size of a pixel in blocks. Lines are at least about this wide.
    let pixel = length(fwidth(input.world)) * 0.7;
    let normal = normalize(input.normal);
    let side = side_of(input.packed);
    let paint = (input.packed >> 22) & 15;

    var color: vec4f;
    if side < BALL {
        color = cube_color(input, side, pixel);
        if color.a < 0.5 {
            discard;
        }
    } else if materials[input.look].pattern.x == LEAVES && (paint == 0 || paint >= AUTUMN) {
        color = vec4f(leaf_color(input, paint, normal, pixel), 1.0);
    } else {
        color = vec4f(small_color(input, paint, normal), 1.0);
    }

    let squared = normal * normal;
    let sun = dot(squared, select(LIGHT_NEGATIVE, LIGHT_POSITIVE, normal > vec3f()));
    let light = sun * mix(CORNER_LIGHT, 1.0, input.light);
    let distance = distance(input.world.xz, view.camera.xz);
    let fade = smoothstep(0.7 * view.sky.w, view.sky.w, distance);
    return vec4f(mix(color.rgb * light, view.sky.rgb, fade), 1.0);
}

fn color_of(input: VertexOutput, number: u32) -> vec3f {
    return materials[input.look].colors[number].rgb;
}

// The color on a side of a cube, or alpha 0 where it can be seen through.
fn cube_color(input: VertexOutput, side: u32, pixel: f32) -> vec4f {
    let a = color_of(input, 0);
    let b = color_of(input, 1);
    let c = color_of(input, 2);
    // The place along the side for the whole world, and on this block from 0 to 1. On upright
    // sides, y is up.
    var p: vec2f;
    switch side {
        case 0, 3: { p = input.world.zy; }
        case 2, 5: { p = input.world.xy; }
        default: { p = input.world.xz; }
    }
    let swapped = side == 0 || side == 1 || side == 5;
    let face = select(input.place.xy, input.place.yx, swapped);
    // Lines are not quite straight.
    let q = p + 0.025 * (vec2f(noise(p * 2.3), noise(p * 2.3 + 30.0)) - 0.5);

    let to_edges = vec4f(input.place.x, 1.0 - input.place.x, input.place.y, 1.0 - input.place.y);
    let to_seams = to_edges + 9.0 * rounded_edges(input.packed);
    // The distance to the nearest edge where the next block goes on.
    let seam = min(min(to_seams.x, to_seams.y), min(to_seams.z, to_seams.w));
    // How strong the line there is.
    var seam_ink = 0.4;

    var color = a;
    var ink = 0.0;
    switch materials[input.look].pattern.x {
        case GRASS: {
            seam_ink = 0.13;
            let xz = input.world.xz;
            let broad = noise(xz * 0.22) * 0.65 + noise(xz * 0.6 + 4.0) * 0.35;
            var green = mix(a, b, soft_step(0.5, broad, 0.05));
            let dark = soft_step(0.66, noise(xz * 0.3 + 60.0), 0.04) * 0.6;
            green = mix(green, a * vec3f(0.80, 0.90, 0.82), dark) * (1.0 + 0.5 * wash(xz * 0.5));
            if side == UP {
                color = green;
                // Short strokes in groups of three.
                let cell = floor(xz * 1.4);
                let random = hash22(cell + 2.0);
                if random.x < 0.34 {
                    let at = fract(xz * 1.4) - vec2f(0.3 + 0.4 * random.y, 0.5);
                    for (var i = -1.0; i <= 1.0; i += 1.0) {
                        let across = abs(at.x - i * (0.10 - 0.25 * at.y));
                        let end = 0.115 - 0.03 * abs(i);
                        let stroke = smoothstep(0.016 + pixel * 1.4, 0.012, across)
                            * smoothstep(end + 0.015, end - 0.015, abs(at.y));
                        ink = max(ink, stroke * 0.55);
                    }
                }
            } else if side == DOWN {
                color = c;
            } else {
                // Blades that hang over the soil.
                let x = q.x * 5.0 + 0.8 * noise(vec2f(p.x * 1.3, input.block.y));
                let blade = abs(fract(x) * 2.0 - 1.0);
                let long = 0.12 + 0.22 * hash2(vec2f(floor(x), input.block.y));
                let hang = 0.20 + long * (1.0 - blade * blade);
                let down = 1.0 - face.y;
                let patches = soft_step(0.58, noise(p * vec2f(1.2, 3.0)), 0.03);
                let soil = mix(c, c * 0.82, patches) * (1.0 + wash(p));
                color = mix(green, soil, soft_step(hang, down, max(0.006, pixel * 0.7)));
                ink = pen(down - hang, p, 0.013, pixel) * 0.8;
            }
        }
        case DIRT: {
            seam_ink = 0.3;
            color = mix(a, b, soft_step(0.5, noise(p * 1.3), 0.03)) * (1.0 + wash(p));
            let stone = spot(p * 1.7, 0.35, vec2f(0.10, 0.18));
            color = mix(color, c, smoothstep(0.0, 0.02, stone) * 0.6);
            ink = pen(stone, p, 0.014, pixel * 1.7) * 0.7;
        }
        case ROCK: {
            color = mix(a, b, soft_step(0.5, noise(p * vec2f(0.8, 1.5)), 0.03));
            color = mix(color, c, soft_step(0.68, noise(p * vec2f(1.2, 2.2) + 40.0), 0.03) * 0.5);
            color *= 1.0 + wash(p * 0.8);
            // Cracks.
            let crack = noise(p * vec2f(1.1, 1.9) + 14.0) - 0.5;
            ink = pen(crack * 0.45, p + 9.0, 0.011, pixel)
                * smoothstep(0.52, 0.60, noise(p * 0.9 + 33.0));
        }
        case LOG: {
            seam_ink = 0.25;
            if side == UP || side == DOWN {
                let radius = length(face - 0.5) + 0.03 * (noise(p * 5.0) - 0.5);
                color = mix(c, a, soft_step(0.41, radius, 0.01));
                for (var i = 1.0; i < 4.0; i += 1.0) {
                    ink = max(ink, pen(radius - i * 0.11, p * 2.0, 0.009, pixel) * 0.7);
                }
            } else {
                let bark = vec2f(p.x * 4.0 + 0.9 * noise(p * vec2f(1.6, 0.8)), p.y * 0.5);
                color = mix(a, b, soft_step(0.52, noise(bark), 0.03));
                color *= 1.0 + wash(p * vec2f(2.0, 0.6));
                let line = floor(bark.x * 0.9);
                let across = (fract(bark.x * 0.9) - 0.5) * 0.28;
                ink = pen(across, vec2f(line * 7.3, p.y * 0.8), 0.010, pixel) * 0.75
                    * smoothstep(0.42, 0.52, noise(vec2f(line * 3.1, p.y * 1.1)));
            }
        }
        case PLANKS: {
            seam_ink = 0.75;
            let board = piece(q, vec2f(2.0, 1.0 / 3.0));
            let tint = 1.0 + 0.10 * (hash3(input.block) - 0.5);
            color = mix(a, b, board.y) * tint * (1.0 + wash(p * vec2f(0.7, 2.0)));
            let gap = min(fract(q.y * 3.0), 1.0 - fract(q.y * 3.0)) / 3.0;
            ink = max(pen(gap, p, 0.011, pixel), smoothstep(0.014 + pixel, 0.008, board.x) * 0.8);
            let grain = noise(vec2f(p.x * 1.2 + board.y * 30.0, p.y * 14.0)) - 0.62;
            ink = max(ink, pen(grain * 0.09, p * vec2f(1.0, 9.0), 0.005, pixel * 0.5) * 0.35);
        }
        case BRICK: {
            seam_ink = 0.75;
            let brick = piece(q, vec2f(1.0, 0.5));
            let tint = 1.0 + 0.12 * (hash3(input.block) - 0.5);
            color = mix(a, b, brick.y) * tint * (1.0 + 1.2 * wash(p * 1.2 + brick.y * 9.0));
            color = mix(color, c * 1.15, step(0.86, brick.y) * 0.45);
            ink = smoothstep(0.028 + pixel, 0.018, brick.x)
                * mix(0.35, 0.9, smoothstep(0.25, 0.4, noise(p * 1.9)));
        }
        case GLASS: {
            let edge = min(min(to_edges.x, to_edges.y), min(to_edges.z, to_edges.w));
            let streak = fract((q.x + q.y) * 0.8);
            let is_glare = (streak > 0.30 && streak < 0.40) || (streak > 0.46 && streak < 0.49);
            if edge > 0.1 {
                return vec4f(mix(a, b, 0.5), select(0.0, 1.0, is_glare));
            }
            color = b;
            ink = smoothstep(0.013 + pixel, 0.008, abs(edge - 0.09)) * 0.9;
        }
        default: {
            color = mix(a, b, soft_step(0.5, noise(p * 1.1), 0.03)) * (1.0 + wash(p));
            // One dot in the middle of each block, so that it shows at any place.
            let dot = 0.11 - length(face - 0.5);
            color = mix(color, c, smoothstep(-pixel, pixel, dot));
        }
    }
    ink = max(ink, pen_line(seam, p + 3.0, 0.009, pixel) * seam_ink);
    // Far away, lines would only make everything dark.
    let near = 1.0 - smoothstep(0.02, 0.07, pixel);
    return vec4f(mix(color, INK, ink * near * 0.85), 1.0);
}

fn leaf_color(input: VertexOutput, paint: u32, normal: vec3f, pixel: f32) -> vec3f {
    let random = input.place.z;
    let up = input.place.w + 0.22 * normal.y + 0.1 * (random - 0.5);
    var color: vec3f;
    if paint >= AUTUMN {
        let light = color_of(input, paint);
        color = mix(light * vec3f(0.72, 0.54, 0.59), light, soft_step(0.6, up, 0.04));
    } else {
        color = mix(color_of(input, 2), color_of(input, 0), soft_step(0.30, up, 0.03));
        color = mix(color, color_of(input, 1), soft_step(0.80, up, 0.03));
    }
    color *= 1.0 + 0.9 * wash(normal.xz * 1.6 + random * 20.0);
    // The round ends of leaves.
    let p = normal.xz * 3.2 + random * 23.0;
    let row = floor(p.y);
    let at = vec2f(fract(p.x + 0.5 * row) - 0.5, fract(p.y));
    let arc = abs(length(at - vec2f(0.0, 0.05)) - 0.38);
    let some = step(0.68, hash2(vec2f(floor(p.x + 0.5 * row), row)));
    let ink = smoothstep(0.035 + pixel * 3.0, 0.03, arc) * step(0.12, at.y) * some
        * smoothstep(0.1, 0.4, normal.y);
    let near = 1.0 - smoothstep(0.02, 0.07, pixel);
    return mix(color, INK, ink * near * 0.42);
}

// Lumps, plants and flowers.
fn small_color(input: VertexOutput, paint: u32, normal: vec3f) -> vec3f {
    let a = color_of(input, 0);
    let b = color_of(input, 1);
    if paint == LUMPS {
        let color = color_of(input, LUMPS);
        // A glint on top.
        let is_glint = dot(normal, normalize(vec3f(-0.3, 0.8, 0.5))) > 0.8;
        return select(color, min(color * 1.6 + 0.06, vec3f(1.0)), is_glint);
    }
    if paint == FLOWER_CENTER {
        return FLOWER_CENTER_COLOR;
    }
    if paint >= HEADS {
        return color_of(input, min(paint, 9u));
    }
    if materials[input.look].pattern.x == PLANT {
        return mix(a, b, step(0.5, input.place.w));
    }
    return mix(a, b, 0.6) * 0.92;
}

// Uneven paint, as a part of the brightness: broad washes, and darker where a wash ends.
fn wash(p: vec2f) -> f32 {
    let v = noise(p) * 0.6 + noise(p * 2.7 + 9.0) * 0.4;
    let edge = smoothstep(0.05, 0.0, abs(v - 0.5));
    return (v - 0.5) * 0.30 - edge * 0.055;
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
fn piece(p: vec2f, size: vec2f) -> vec2f {
    let row = floor(p.y / size.y);
    let x = p.x / size.x + row * 0.5;
    let at = vec2f(fract(x), fract(p.y / size.y)) * size;
    let d = min(at, size - at);
    let radius = 0.09;
    let nearest = min(d.x, d.y);
    let rounded = radius - length(max(radius - d, vec2f()));
    return vec2f(select(nearest, rounded, nearest < radius), hash2(vec2f(floor(x), row) + 3.1));
}

// Round spots, at most one in each square with a width of 1. Returns the distance inside the
// edge, which is negative outside.
fn spot(p: vec2f, chance: f32, size: vec2f) -> f32 {
    let cell = floor(p);
    if hash2(cell + 9.3) > chance {
        return -1.0;
    }
    let random = hash22(cell);
    let radius = mix(size.x, size.y, random.x);
    let center = radius + (1.0 - 2.0 * radius) * random;
    return radius - length((fract(p) - center) * vec2f(1.0, 1.25));
}

fn soft_step(at: f32, x: f32, soft: f32) -> f32 {
    return smoothstep(at - soft, at + soft, x);
}

// Numbers that look random, from 0 to 1.
fn hash2(p: vec2f) -> f32 {
    var q = fract(vec3f(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn hash3(p: vec3f) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.zyx + 31.32);
    return fract((q.x + q.y) * q.z);
}

fn hash22(p: vec2f) -> vec2f {
    return vec2f(hash2(p), hash2(p + 71.7));
}

// Random numbers at whole positions, blended in between.
fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let low = mix(hash2(i), hash2(i + vec2f(1.0, 0.0)), u.x);
    let high = mix(hash2(i + vec2f(0.0, 1.0)), hash2(i + vec2f(1.0, 1.0)), u.x);
    return mix(low, high, u.y);
}
