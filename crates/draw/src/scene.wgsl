// Draws blocks. Each has a pattern that is worked out from its place in the world, so there are no
// textures. The patterns are in `patterns/`, and `shaders.rs` makes `paint_pattern` and the names of
// their numbers, such as `LEAVES`. Other blocks are painted in layers, one kind in each file of
// `layers/`, which `paint_layer` chooses.

// The same as `Material` in `looks.rs`.
struct Material {
    // The three main colors, the color of lumps, three of flowers and three of autumn.
    colors: array<vec4f, 10>,
    pattern: vec4u,
    layers: array<Layer, MAX_LAYERS>,
}

@group(0) @binding(1) var<storage, read> materials: array<Material>;

// The numbers of `Side` in `mesh.rs`. Those before are the sides of a cube.
const UP = 1u;
const DOWN = 4u;
const SOUTH = 2u;
const BALL = 6u;
const SPROUT = 7u;

// The numbers of `Paint` in `mesh.rs`.
const HEADS = 2u;
const LUMPS = 3u;
const PETALS = 4u;
const AUTUMN = 7u;
const FLOWER_CENTER = 10u;
const NOTCH = 11u;

const FLOWER_CENTER_COLOR = vec3f(0.93, 0.62, 0.16);

// How much to grow sides, in blocks for each block of distance.
const GAP_COVER = 0.0003;

// The two directions along each side of a cube, the same as `CUBE` in `mesh.rs`.
const SIDE_U = array(vec3f(0, 1, 0), vec3f(0, 0, 1), vec3f(1, 0, 0), vec3f(0, 0, 1), vec3f(1, 0, 0), vec3f(0, 1, 0));
const SIDE_V = array(vec3f(0, 0, 1), vec3f(1, 0, 0), vec3f(0, 1, 0), vec3f(0, 1, 0), vec3f(0, 0, 1), vec3f(1, 0, 0));

// Unpacks `Vertex` in `mesh.rs`.
struct Input {
    @location(0) chunk: vec3f,
    @location(1) position: vec4i,
    @location(2) normal: vec4f,
    @location(3) packed: u32,
    @location(4) place: vec4f,
}

struct VertexOutput {
    // Glass is drawn twice and must be at exactly the same place.
    @builtin(position) @invariant position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) place: vec4f,
    @location(3) light: f32,
    @location(4) @interpolate(flat) packed: u32,
    @location(5) @interpolate(flat) block: vec3f,
    @location(6) @interpolate(flat) look: u32,
}

@vertex
fn vertex(input: Input) -> VertexOutput {
    let world = grown_position(input);
    return VertexOutput(
        on_screen(world),
        world,
        input.normal.xyz,
        input.place,
        input.normal.w,
        input.packed,
        block_of(input),
        look_of(input),
    );
}

@vertex
fn shadow_vertex(input: Input) -> @builtin(position) vec4f {
    // Not grown, or shadows would change with the place of the camera.
    return shadow_projection * vec4f(input.chunk + vec3f(input.position.xyz) / 512.0, 1.0);
}

struct OutlineOutput {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) @interpolate(flat) look: u32,
}

@vertex
fn outline_vertex(input: Input) -> OutlineOutput {
    let on_surface = grown_position(input);
    let side = side_of(input.packed);
    var outwards = input.normal.xyz;
    if paint_of(input.packed) == NOTCH {
        // Along with the edge next to it, and not out of the block.
        let towards = sign(input.place.xy - 0.5);
        outwards = SIDE_U[side] * towards.x + SIDE_V[side] * towards.y;
    } else if side < BALL && max(max(abs(outwards.x), abs(outwards.y)), abs(outwards.z)) > 0.99 {
        // At the outer edges of a sharp block, the sides must move apart together.
        let at = at_edges(input.place) * outer_edges(input.packed);
        outwards += SIDE_U[side] * (at.y - at.x) + SIDE_V[side] * (at.w - at.z);
    }
    let part = select(1.0, 0.42, side == SPROUT);
    let world = on_surface + normalize(outwards) * outline_width(on_surface) * part;
    // From inside leaves, their outline would cover everything.
    let from_block = view.camera.xyz - block_of(input) - 0.5;
    let is_leaf = side == BALL && materials[look_of(input)].pattern.x == LEAVES;
    let is_inside = is_leaf && all(abs(from_block) < vec3f(1.0));
    var position = outline_position(world, !is_inside);
    if is_leaf && !is_inside {
        // Behind the rest of the tree top, so that it shows only around the whole, with a few
        // loose strokes inside.
        let push = 1.0 + 1.6 * noise3(world * 0.8 + 40.0);
        let behind = on_screen(world + normalize(world - view.camera.xyz) * push);
        position.z = behind.z / behind.w * position.w;
    }
    return OutlineOutput(position, world, look_of(input));
}

@fragment
fn outline_fragment(input: OutlineOutput) -> @location(0) vec4f {
    let color = mix(INK, materials[input.look].colors[2].rgb * 0.18, 0.5);
    return outline_in_air(color, input.world);
}

fn block_of(input: Input) -> vec3f {
    return input.chunk + vec3f((vec3u(input.packed) >> vec3u(0, 5, 10)) & vec3u(31));
}

fn look_of(input: Input) -> u32 {
    return u32(input.position.w) & 0xffff;
}

fn grown_position(input: Input) -> vec3f {
    let world = input.chunk + vec3f(input.position.xyz) / 512.0;
    let side = side_of(input.packed);
    if side >= BALL {
        // Single leaves sink into the tree top before a lower level of detail leaves them out.
        let flags = outer_edges(input.packed);
        if side == BALL && flags.x > 0.0 {
            let away = distance(world, view.camera.xyz);
            let sunk = max(flags.y * smoothstep(12.0, 16.0, away), flags.z * smoothstep(50.0, 72.0, away));
            return world - input.normal.xyz * 0.45 * sunk;
        }
        return world;
    }
    // The corner of one side can be in the middle of the edge of another, and rounding
    // would leave tiny gaps there. Growing sides by a small part of a pixel closes them.
    // Rounded edges always have matching corners. A slope can go on past an open side.
    let sloped = is_sloped(side, input.normal.xyz);
    let at = at_edges(input.place) * select(1.0 - outer_edges(input.packed), vec4f(1.0), sloped);
    let grow = at * distance(world, view.camera.xyz) * GAP_COVER;
    let along = SIDE_U[side] * (grow.y - grow.x) + SIDE_V[side] * (grow.w - grow.z);
    // Within its plane, up or down along the slope. The sides next to it reach
    // a little further, because at a flat angle one could see in between.
    let further = select(select(0.0, -2.0, input.place.w > 0.0), 2.0, input.place.w > 0.9);
    let away = further * distance(world, view.camera.xyz) * GAP_COVER;
    let up = select(away, -dot(along, input.normal.xyz) / input.normal.y, sloped);
    return world + along + vec3f(0.0, up, 0.0);
}

// 1 for each edge that a corner is at, in the order of `outer_edges`.
fn at_edges(place: vec4f) -> vec4f {
    return select(vec4f(), vec4f(1.0), place.xxyy == vec4f(0.0, 1.0, 0.0, 1.0));
}

fn side_of(packed: u32) -> u32 {
    return (packed >> 15) & 7;
}

fn paint_of(packed: u32) -> u32 {
    return (packed >> 22) & 15;
}

// 1 for each edge where nothing goes on, which is rounded unless the block is sharp: at the
// start and end of the two directions. For a single leaf, the first is 1, and the next two say
// which level of detail is the last that has it.
fn outer_edges(packed: u32) -> vec4f {
    return vec4f((vec4u(packed) >> vec4u(18, 19, 20, 21)) & vec4u(1));
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    return seen_color(input);
}

// Only what cannot be seen through.
@fragment
fn frame_fragment(input: VertexOutput) -> @location(0) vec4f {
    let color = seen_color(input);
    if color.a < 0.99 {
        discard;
    }
    return color;
}

fn seen_color(input: VertexOutput) -> vec4f {
    // The size of a pixel in blocks. Lines are at least about this wide, and what is finer
    // fades away, or it would flicker.
    let pixel = length(fwidth(input.world)) * 0.7;
    let side = side_of(input.packed);
    let paint = paint_of(input.packed);
    var normal = normalize(input.normal);
    // The place along the side for the whole world. On upright sides, y is up.
    var p: vec2f;
    switch side {
        case 0, 3: { p = input.world.zy; }
        case 2, 5: { p = input.world.xy; }
        default: { p = input.world.xz; }
    }
    if is_sloped(side, normal) {
        // On slopes, it goes up along them. They are longer than they are high.
        let down = normalize(normal.xz);
        p = vec2f(dot(input.world.xz, vec2f(-down.y, down.x)), 1.41421 * input.world.y);
    }

    var color: vec4f;
    // How much it shines by itself.
    var shine = 0.0;
    // How much light comes through, and pen strokes in the shade.
    var soft = 0.0;
    var strokes = 0.0;
    if side < BALL {
        let cube = cube_color(input, side, p, is_sloped(side, normal), pixel);
        color = cube.color;
        shine = cube.shine;
        strokes = 1.0 - shine;
    } else if materials[input.look].pattern.x == LEAVES {
        return vec4f(leaves_color(input, paint, normal, pixel), 1.0);
    } else if materials[input.look].pattern.x == LOG && paint == 0u {
        let bark = branch(input, pixel);
        let ink = bark.ink * (1.0 - smoothstep(0.02, 0.07, pixel));
        color = vec4f(mix(bark.color, INK, ink * 0.85), 1.0);
        strokes = 1.0;
    } else {
        color = vec4f(small_color(input, paint, normal), 1.0);
        if side == SPROUT {
            soft = 0.4;
            // Thin parts get light from above, whichever way they face.
            normal = normalize(normal + vec3f(0.0, select(0.7, 9.0, paint >= PETALS), 0.0));
        } else if paint == LUMPS {
            // Without the sun, only the paint makes them round, or there would be too many tones.
            normal = mix(lump_side(input), normal, view.shade.w);
        }
    }
    let lit = lit_color(color.rgb, input.world, normal, soft, input.light, p, pixel, strokes);
    let shining = mix(lit, max(lit, color.rgb), shine);
    return vec4f(in_air(shining, input.world), color.a);
}

// Whether this is the top or the underside of a slope.
fn is_sloped(side: u32, normal: vec3f) -> bool {
    return (side == UP || side == DOWN) && abs(abs(normal.y) - 0.70711) < 0.01;
}

fn color_of(input: VertexOutput, number: u32) -> vec3f {
    return materials[input.look].colors[number].rgb;
}

struct Cube {
    color: vec4f,
    // From 0 to 1, where 1 is as bright as the paint, however dark it is around.
    shine: f32,
}

// The color on a side of a cube, where `p` is the place in the world.
fn cube_color(input: VertexOutput, side: u32, p: vec2f, is_slope: bool, pixel: f32) -> Cube {
    // The place on this block from 0 to 1.
    let on_block = clamp(input.place, vec4f(), vec4f(1.0));
    let to_edges = vec4f(on_block.x, 1.0 - on_block.x, on_block.y, 1.0 - on_block.y);
    let open = outer_edges(input.packed);

    var place: Place;
    place.a = color_of(input, 0);
    place.b = color_of(input, 1);
    place.c = color_of(input, 2);
    place.side = side;
    place.is_slope = is_slope;
    place.swapped = side == 0 || side == 1 || side == 5;
    place.face = select(on_block.xy, on_block.yx, place.swapped);
    place.p = p;
    // Lines are not quite straight.
    place.q = p + 0.025 * (vec2f(noise(p * 2.3), noise(p * 2.3 + 30.0)) - 0.5);
    place.world = input.world;
    place.block = input.block;
    place.to_edges = to_edges;
    place.open = open;
    place.size = 2.0 * input.place.zw;
    place.pixel = pixel;
    // Far away, lines would only make everything dark.
    place.near = 1.0 - smoothstep(0.02, 0.07, pixel);
    place.packed = input.packed;
    let pattern = materials[input.look].pattern;
    var paint: Paint;
    if pattern.x == LAYERED {
        paint = paint_layers(input.look, pattern.y, place);
    } else {
        paint = paint_pattern(pattern.x, place);
    }

    let to_seams = to_edges + 9.0 * open;
    // The distance to the nearest edge where the next block goes on.
    let seam = min(min(to_seams.x, to_seams.y), min(to_seams.z, to_seams.w));
    let ink = max(paint.ink, pen_line(seam, p + 3.0, 0.009, pixel) * paint.seam_ink) * place.near;
    return Cube(vec4f(mix(paint.color, INK, ink * 0.85), paint.alpha), paint.shine * (1.0 - ink));
}

// The first color of the block with its layers on it.
fn paint_layers(look: u32, count: u32, place: Place) -> Paint {
    var paint = painted(place.a);
    for (var number = 0u; number < count; number++) {
        paint = paint_layer(materials[look].layers[number], place, paint);
    }
    let at = place.p * paint.wash.xy + paint.wash.z;
    paint.color *= 1.0 + wash(at, place.pixel * max(paint.wash.x, paint.wash.y));
    return paint;
}

// Leaves with light on them. `facing` is away from the middle of the tree top.
fn leaves_color(input: VertexOutput, paint: u32, facing: vec3f, pixel: f32) -> vec3f {
    let leaf = leaves(input, paint, facing, pixel);
    // The tree top throws no shadows on itself. How it faces decides instead.
    let open = max(input.light, 0.5);
    let outside = input.world + facing * 0.6;
    let lit = lit_color(leaf.color, outside, leaf.normal, 0.2, open, input.world.xz, pixel, 0.0);
    let near = 1.0 - smoothstep(0.02, 0.07, pixel);
    return in_air(mix(lit, INK * view.haze.w, leaf.ink * near), input.world);
}

// Lumps, plants and flowers.
fn small_color(input: VertexOutput, paint: u32, normal: vec3f) -> vec3f {
    let a = color_of(input, 0);
    let b = color_of(input, 1);
    if paint == LUMPS {
        return lump(input, normal);
    }
    if paint == FLOWER_CENTER {
        return FLOWER_CENTER_COLOR;
    }
    if paint >= HEADS {
        return color_of(input, min(paint, 9u));
    }
    if materials[input.look].pattern.x == PLANT {
        return plant(input);
    }
    return mix(a, b, 0.6) * 0.92;
}

// The light of the sun makes lumps look round. Where it does not arrive, their paint does.
fn lump(input: VertexOutput, normal: vec3f) -> vec3f {
    let color = color_of(input, LUMPS);
    let out = lump_side(input);
    let sun = view.sun.xyz;
    var in_sun = 0.0;
    var glint = 0.0;
    if view.shade.w > 0.0 {
        let towards = dot(normal, sun);
        let side_towards = dot(out, sun);
        // All of a lump counts as in the sun if this side of the block is. Closer to the sun than
        // the lumps, their own shade does not matter.
        if side_towards > 0.0 {
            in_sun = smoothstep(0.0, 0.1, side_towards) * is_in_sun(input.world + 0.8 * sun);
        }
        // Otherwise some lumps still reach into it.
        if side_towards < 0.1 && towards > 0.0 {
            in_sun = max(in_sun, smoothstep(0.0, 0.2, towards) * is_in_sun(input.world + 0.1 * normal));
        }
        in_sun *= view.shade.w;
        // A glint towards the sun.
        if towards > 0.8 {
            glint = view.shade.w * sunlight(input.world, normal, 0);
        }
    }
    // From above, but along the side, so that lumps on all sides have a dark and a light part.
    let along = normalize(ABOVE - dot(ABOVE, out) * out);
    let tone = mix(0.55, 1.35, light_steps(0.47 + 0.7 * dot(normal, along)).x);
    return mix(color * mix(tone, 1.0, in_sun), min(color * 1.6 + 0.06, vec3f(1.0)), glint);
}

// The direction that the side of the block with this lump on it faces.
fn lump_side(input: VertexOutput) -> vec3f {
    let side = input.packed >> 26;
    return cross(SIDE_U[side], SIDE_V[side]);
}

// Like `sunlight`, but with sharp edges and much faster.
fn is_in_sun(world: vec3f) -> f32 {
    let map = select(1u, 0u, from_middle(world, 0) < 0.95);
    if from_middle(world, map) > 0.95 {
        return 1.0;
    }
    let place = view.shadow[map] * vec4f(world, 1.0);
    let at = place.xy * vec2f(0.5, -0.5) + 0.5;
    return textureSampleCompareLevel(shadow_maps, shadow_sampler, at, map, place.z);
}
