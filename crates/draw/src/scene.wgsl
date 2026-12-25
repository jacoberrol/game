// Draws blocks. Each has a pattern that is worked out here from its place in the world, so
// there are no textures.

// The same as `Material` in `looks.rs`.
struct Material {
    // The three main colors, the color of lumps, three of flowers and three of autumn.
    colors: array<vec4f, 10>,
    pattern: vec4u,
}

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
const TILES = 10u;
const CLOTH = 11u;
const PLATES = 12u;
const LAMP = 13u;
const CHEST = 14u;
const DOOR = 15u;
const LADDER = 16u;

// The numbers of `Wood` in `joinery.rs`.
const SECOND_WOOD = 1u;
const METAL = 2u;
const DARK_WOOD = 3u;
const MIXED_WOOD = 4u;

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

// The side of a chest with the lock, by the number of `Facing` in the core.
const FRONT = array(SOUTH, 0u, 5u, 3u);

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
        let cube = cube_color(input, side, p, pixel);
        color = cube.color;
        shine = cube.shine;
        strokes = 1.0 - shine;
    } else if materials[input.look].pattern.x == LEAVES {
        return vec4f(foliage_color(input, paint, normal, pixel), 1.0);
    } else {
        color = vec4f(small_color(input, paint, normal), 1.0);
        if side == SPROUT {
            soft = 0.4;
            // Thin parts get light from above, whichever way they face.
            normal = normalize(normal + vec3f(0.0, select(0.7, 9.0, paint >= PETALS), 0.0));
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
fn cube_color(input: VertexOutput, side: u32, p: vec2f, pixel: f32) -> Cube {
    let a = color_of(input, 0);
    let b = color_of(input, 1);
    let c = color_of(input, 2);
    // The place on this block from 0 to 1.
    let place = clamp(input.place, vec4f(), vec4f(1.0));
    let swapped = side == 0 || side == 1 || side == 5;
    let face = select(place.xy, place.yx, swapped);
    // Lines are not quite straight.
    let q = p + 0.025 * (vec2f(noise(p * 2.3), noise(p * 2.3 + 30.0)) - 0.5);

    let to_edges = vec4f(place.x, 1.0 - place.x, place.y, 1.0 - place.y);
    let to_seams = to_edges + 9.0 * outer_edges(input.packed);
    // The distance to the nearest edge where the next block goes on.
    let seam = min(min(to_seams.x, to_seams.y), min(to_seams.z, to_seams.w));
    // How strong the line there is.
    var seam_ink = 0.4;

    var color = a;
    var alpha = 1.0;
    var shine = 0.0;
    var ink = 0.0;
    // Far away, lines would only make everything dark.
    let near = 1.0 - smoothstep(0.02, 0.07, pixel);
    switch materials[input.look].pattern.x {
        case GRASS: {
            // Only just enough to tell blocks apart up close.
            let away = distance(input.world, view.camera.xyz);
            seam_ink = 0.07 * (1.0 - smoothstep(5.0, 15.0, away));
            let xz = input.world.xz;
            let broad = noise(xz * 0.22) * 0.65 + noise(xz * 0.6 + 4.0) * 0.35;
            var green = mix(a, b, soft_step(0.5, broad, 0.05 + 0.3 * pixel));
            let dark = patches(0.66, xz * 0.3 + 60.0, pixel * 0.3) * 0.6;
            green = mix(green, a * vec3f(0.80, 0.90, 0.82), dark) * (1.0 + 0.5 * wash(xz * 0.5, pixel * 0.5));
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
                // Grass that hangs over the soil. Its edge comes from the place in the world, so
                // that it runs on around corners.
                let along = xz + 7.3 * input.block.y;
                let wave = noise_at(along * 0.8, pixel * 0.8) * 0.25
                    + noise_at(along * 2.3 + 20.0, pixel * 2.3) * 0.5
                    + noise_at(along * 4.3 + 40.0, pixel * 4.3) * 0.25;
                let hang = 0.33 + 0.18 * (wave - 0.5) + tufts(xz, input.block.y, pixel);
                let down = 1.0 - face.y;
                let dark = patches(0.58, p * vec2f(1.2, 3.0), pixel * 3.0);
                let soil = mix(c, c * 0.82, dark) * (1.0 + wash(p, pixel));
                let under = down - hang;
                let soft = clamp(0.7 * fwidth(under), 0.006, 0.2);
                let shade = 0.22 * smoothstep(0.09, 0.0, under) * near;
                color = mix(green, soil * (1.0 - shade), soft_step(0.0, under, soft));
                ink = pen_line(under, along, 0.010, max(pixel, soft)) * 0.4;
            }
        }
        case DIRT: {
            seam_ink = 0.3;
            color = mix(a, b, patches(0.5, p * 1.3, pixel * 1.3)) * (1.0 + wash(p, pixel));
            let stone = spot(p * 1.7, 0.35, vec2f(0.10, 0.18));
            color = mix(color, c, smoothstep(0.0, 0.02 + pixel, stone) * 0.6 * near);
            ink = pen(stone, p, 0.014, pixel * 1.7) * 0.7;
        }
        case ROCK: {
            color = mix(a, b, patches(0.5, p * vec2f(0.8, 1.5), pixel * 1.5));
            color = mix(color, c, patches(0.68, p * vec2f(1.2, 2.2) + 40.0, pixel * 2.2) * 0.5);
            color *= 1.0 + wash(p * 0.8, pixel * 0.8);
            // Cracks.
            let crack = noise(p * vec2f(1.1, 1.9) + 14.0) - 0.5;
            ink = pen(crack * 0.45, p + 9.0, 0.011, pixel)
                * smoothstep(0.52, 0.60, noise(p * 0.9 + 33.0));
        }
        case LOG: {
            seam_ink = 0.25;
            if side == UP || side == DOWN {
                let radius = length(face - 0.5) + 0.03 * (noise(p * 5.0) - 0.5);
                color = mix(c, a, soft_step(0.41, radius, 0.01 + 0.7 * pixel));
                for (var i = 1.0; i < 4.0; i += 1.0) {
                    ink = max(ink, pen(radius - i * 0.11, p * 2.0, 0.009, pixel) * 0.7);
                }
            } else {
                let bark = vec2f(p.x * 4.0 + 0.9 * noise(p * vec2f(1.6, 0.8)), p.y * 0.5);
                color = mix(a, b, patches(0.52, bark, pixel * 4.0));
                color *= 1.0 + wash(p * vec2f(2.0, 0.6), pixel * 2.0);
                let line = floor(bark.x * 0.9);
                let across = (fract(bark.x * 0.9) - 0.5) * 0.28;
                ink = pen(across, vec2f(line * 7.3, p.y * 0.8), 0.010, pixel) * 0.75
                    * smoothstep(0.42, 0.52, noise(vec2f(line * 3.1, p.y * 1.1)));
            }
        }
        case PLANKS: {
            seam_ink = 0.75;
            let board = piece(q, vec2f(2.0, 1.0 / 3.0), pixel);
            let tint = 1.0 + 0.10 * (hash3(input.block) - 0.5);
            color = mix(a, b, board.y) * tint * (1.0 + wash(p * vec2f(0.7, 2.0), pixel * 2.0));
            let gap = min(fract(q.y * 3.0), 1.0 - fract(q.y * 3.0)) / 3.0;
            ink = max(pen(gap, p, 0.011, pixel), smoothstep(0.014 + pixel, 0.008, board.x) * 0.8);
            let grain = noise(vec2f(p.x * 1.2 + board.y * 30.0, p.y * 14.0)) - 0.62;
            ink = max(ink, pen(grain * 0.09, p * vec2f(1.0, 9.0), 0.005, pixel * 0.5) * 0.35);
        }
        case BRICK: {
            seam_ink = 0.75;
            let brick = piece(q, vec2f(1.0, 0.5), pixel);
            let tint = 1.0 + 0.12 * (hash3(input.block) - 0.5);
            color = mix(a, b, brick.y) * tint * (1.0 + 1.2 * wash(p * 1.2 + brick.y * 9.0, pixel * 1.2));
            color = mix(color, c * 1.15, step(0.86, brick.y) * 0.45);
            ink = smoothstep(0.028 + pixel, 0.018, brick.x)
                * mix(0.35, 0.9, smoothstep(0.25, 0.4, noise(p * 1.9)));
        }
        case GLASS: {
            let edge = min(min(to_edges.x, to_edges.y), min(to_edges.z, to_edges.w));
            let frame = 1.0 - smoothstep(0.085, 0.09 + pixel, edge);
            let streak = fract((q.x + q.y) * 0.8);
            let soft = 0.01 + pixel;
            let glare = soft_step(0.30, streak, soft) - soft_step(0.42, streak, soft)
                + soft_step(0.48, streak, soft) - soft_step(0.51, streak, soft);
            color = mix(a, b, max(frame, glare));
            ink = smoothstep(0.013 + pixel, 0.008, abs(edge - 0.088)) * 0.9;
            alpha = max(max(0.30 + 0.35 * glare, frame), ink * near);
        }
        case TILES: {
            seam_ink = 0.3;
            var at = q;
            var tint = 1.0 + 0.10 * (hash3(input.block) - 0.5);
            let open = outer_edges(input.packed);
            if is_sloped(side, normalize(input.normal)) {
                // One plane, where the blocks hardly show.
                tint = 1.0;
                seam_ink = 0.1;
            } else if side == UP {
                // Tiles on top point to the edge where the roof goes down.
                if open.w > 0.0 {
                    at = vec2f(q.y, -q.x);
                } else if open.z > 0.0 {
                    at = vec2f(q.y, q.x);
                } else if open.x > 0.0 {
                    at = q;
                } else {
                    at = vec2f(q.x, -q.y);
                }
            }
            let tile = scale(at, vec2f(1.0 / 3.0, 1.0 / 3.0), pixel);
            color = mix(a, b, smoothstep(0.25, 0.75, tile.y)) * tint;
            color = mix(color, c, step(0.84, tile.y) * 0.55);
            color *= 1.0 + 1.2 * wash(p * 1.6 + tile.y * 9.0, pixel * 1.6);
            // Shade from the row above, and light at the round end.
            color *= 1.0 - 0.26 * smoothstep(0.17, 0.30, tile.z) * near;
            color = mix(color, b * 1.12, smoothstep(0.075, 0.03, tile.x) * 0.45 * near);
            ink = smoothstep(0.019 + pixel, 0.011, tile.x)
                * mix(0.6, 0.95, smoothstep(0.25, 0.4, noise(p * 1.9)));
        }
        case CLOTH: {
            seam_ink = 0.35;
            // Broad stripes that bend a little, as if the cloth had folds.
            let bend = 0.05 * (noise(p * vec2f(1.3, 2.1) + 21.0) - 0.5);
            let stripe = abs(fract(p.x * 2.0 + 2.0 * bend) - 0.5) * 0.5;
            let blue = soft_step(0.125, stripe, 0.004 + 1.1 * pixel);
            color = mix(b, a, blue) * (1.0 + 1.3 * wash(p * vec2f(1.7, 0.8), pixel * 1.7));
            // Folds that hang down.
            let fold = noise_at(vec2f(p.x * 5.0 + 0.8 * noise(p * 0.9), p.y * 0.45), pixel * 5.0);
            color *= 1.0 - 0.14 * soft_step(0.62, fold, 0.06 + pixel * 5.0);
            ink = pen((fold - 0.62) * 0.12, p + 5.0, 0.005, pixel) * 0.35;
            // Stitches next to the outer edges.
            let to_hem = to_edges + 9.0 * (1.0 - outer_edges(input.packed));
            let hem = min(min(to_hem.x, to_hem.y), min(to_hem.z, to_hem.w));
            let along = select(p.x, p.y, min(to_hem.x, to_hem.y) < min(to_hem.z, to_hem.w) != swapped);
            let stitch = smoothstep(0.30 + pixel * 6.0, 0.22, abs(fract(along * 8.0) - 0.5));
            let thread = smoothstep(0.013 + pixel, 0.008, abs(hem - 0.13)) * stitch;
            color = mix(color, c, thread * near);
        }
        case PLATES: {
            seam_ink = 0.9;
            // Each plate a little lighter or darker, with broad soft patches of sheen.
            let tint = 1.0 + 0.10 * (hash3(input.block) - 0.5);
            let sheen = noise_at(vec2f(q.x + q.y, (q.y - q.x) * 0.35) * 0.9 + 17.0, pixel);
            color = mix(a, b, 0.45 * soft_step(0.58, sheen, 0.03 + pixel));
            color = mix(color, c, 0.35 * soft_step(0.66, 1.0 - sheen, 0.03 + pixel));
            color *= tint * (1.0 + wash(p * 1.1, pixel * 1.1));
            // A rivet in each corner and halfway between them.
            let from_corner = 0.5 - abs(face - 0.5);
            let rivet = min(
                length(from_corner - 0.11),
                min(length(from_corner - vec2f(0.11, 0.5)), length(from_corner - vec2f(0.5, 0.11))),
            );
            color = mix(color, b, smoothstep(0.042 + pixel, 0.037, rivet) * near);
            ink = smoothstep(0.009 + pixel, 0.005, abs(rivet - 0.042)) * 0.8;
        }
        case LAMP: {
            seam_ink = 0.9;
            color = a * (1.0 + 1.2 * wash(p * 1.5, pixel * 1.5));
            if side == UP || side == DOWN {
                // A lid with a ring to carry it by.
                let radius = length(face - 0.5);
                color = mix(color, a * 1.5, 1.0 - soft_step(0.36, radius, 0.01 + 0.7 * pixel));
                ink = max(pen_line(radius - 0.36, p, 0.009, pixel), pen_line(radius - 0.17, p, 0.011, pixel)) * 0.8;
                ink = max(ink, pen_line(radius - 0.10, p, 0.009, pixel) * 0.8);
            } else {
                // Four panes with round corners, and a flame behind them.
                let half_size = vec2f(0.155, 0.165);
                let center = vec2f(0.5) + sign(face - 0.5) * vec2f(0.185, 0.195);
                let beyond = abs(face - center) - half_size + 0.05;
                let pane = 0.05 - length(max(beyond, vec2f())) - min(max(beyond.x, beyond.y), 0.0);
                // Far away, the bars between them are too fine. They fade into one dimmer pane.
                let far = smoothstep(0.03, 0.055, pixel);
                let from_edge = 0.34 - max(abs(face.x - 0.5), abs(face.y - 0.5));
                let soft_edge = 0.004 + 0.7 * pixel;
                let inside = mix(soft_step(0.0, pane, soft_edge), 0.82 * soft_step(0.0, from_edge, soft_edge), far);
                let from_flame = length((face - vec2f(0.5, 0.42)) * vec2f(1.0, 0.8))
                    + 0.05 * (noise(p * 5.0) - 0.5);
                let soft = 0.02 + pixel;
                var glow = mix(c, b, 1.0 - soft_step(0.34, from_flame, soft));
                glow = mix(glow, mix(b, vec3f(1.0), 0.55), 1.0 - soft_step(0.18, from_flame, soft));
                color = mix(color, glow * (1.0 + 0.6 * wash(p * 1.8, pixel * 1.8)), inside);
                shine = inside;
                ink = pen_line(pane, p, 0.009, pixel) * 0.85;
            }
        }
        case CHEST: {
            seam_ink = 0.9;
            let edge = min(min(to_edges.x, to_edges.y), min(to_edges.z, to_edges.w));
            // Boards, darker ones around them, and a lid.
            let board = floor(face.y * 4.0);
            let random = mix(hash2(vec2f(board, hash3(input.block) * 50.0) + 0.5), 0.5, smoothstep(0.1, 0.4, pixel));
            color = mix(a, b, random) * (1.0 + wash(p * vec2f(0.8, 2.2), pixel * 2.2));
            let gap = min(fract(face.y * 4.0), 1.0 - fract(face.y * 4.0)) / 4.0;
            ink = pen(gap, p, 0.009, pixel) * 0.8;
            let grain = noise(vec2f(p.x * 1.4 + random * 30.0, p.y * 15.0)) - 0.62;
            ink = max(ink, pen(grain * 0.09, p * vec2f(1.0, 9.0), 0.005, pixel * 0.5) * 0.3);
            let frame = 1.0 - soft_step(0.13, edge, 0.004 + 0.7 * pixel);
            color = mix(color, a * vec3f(0.66, 0.60, 0.58) * (1.0 + wash(p * 1.7 + 5.0, pixel * 1.7)), frame);
            ink = max(ink * (1.0 - frame), pen_line(edge - 0.13, p, 0.009, pixel) * 0.85);
            if side != UP && side != DOWN {
                let lid = face.y - 0.64;
                ink = max(ink, pen_line(lid, p, 0.015, pixel));
                color *= 1.0 - 0.25 * smoothstep(-0.07, 0.0, lid) * step(lid, 0.0) * near;
            }
            if side == FRONT[(input.packed >> 26) & 3] {
                let from_lock = abs(face - vec2f(0.5, 0.60)) - vec2f(0.075, 0.095);
                let lock = 0.03 - length(max(from_lock, vec2f())) - min(max(from_lock.x, from_lock.y), 0.0);
                let on_lock = soft_step(0.0, lock, 0.004 + 0.7 * pixel);
                color = mix(color, c * (1.0 + wash(p * 2.0, pixel * 2.0)), on_lock);
                ink = max(ink * (1.0 - on_lock), pen_line(lock, p, 0.010, pixel) * 0.9);
                let hole = min(length(face - vec2f(0.5, 0.62)) - 0.022,
                    max(abs(face.x - 0.5) - 0.010, abs(face.y - 0.585) - 0.03));
                ink = max(ink, smoothstep(pixel, -0.004, hole));
            }
        }
        case DOOR, LADDER: {
            seam_ink = 0.0;
            let part = paint_of(input.packed);
            let random = f32(input.packed >> 26) / 63.0;
            let size = 2.0 * input.place.zw;
            let ends = to_edges * size.xxyy + 9.0 * (1.0 - outer_edges(input.packed));
            let edge = min(min(ends.x, ends.y), min(ends.z, ends.w));
            // Along the board and across it.
            let upright = select(size, size.yx, swapped);
            var at = (face - 0.5) * upright + random * 17.0;
            if materials[input.look].pattern.x == LADDER {
                at = p;
            }
            if upright.y > upright.x {
                at = at.yx;
            }
            switch part {
                case SECOND_WOOD: { color = b; }
                case METAL: { color = c; }
                case DARK_WOOD: { color = a * vec3f(0.62, 0.62, 0.68); }
                case MIXED_WOOD: { color = mix(a, b, random); }
                default: { color = a; }
            }
            color *= (1.0 + 0.10 * (random - 0.5)) * (1.0 + 1.3 * wash(at * vec2f(0.8, 2.6), pixel * 2.6));
            if part != METAL {
                let grain = noise(vec2f(at.x * 1.4, at.y * 16.0)) - 0.62;
                ink = pen(grain * 0.09, at * vec2f(1.0, 9.0), 0.005, pixel * 0.5) * 0.4;
            }
            ink = max(ink, pen_line(edge, at, 0.008, pixel) * 0.8);
        }
        default: {
            color = mix(a, b, patches(0.5, p * 1.1, pixel * 1.1)) * (1.0 + wash(p, pixel));
            // One dot in the middle of each block, so that it shows at any place.
            let dot = 0.11 - length(face - 0.5);
            color = mix(color, c, smoothstep(-pixel, pixel, dot));
        }
    }
    ink = max(ink, pen_line(seam, p + 3.0, 0.009, pixel) * seam_ink);
    return Cube(vec4f(mix(color, INK, ink * near * 0.85), alpha), shine * (1.0 - ink * near));
}

// How far tufts of grass hang below the edge of the grass at a height, in blocks. Each is a few
// round blades next to each other, with only the plain edge between tufts.
fn tufts(xz: vec2f, height: f32, pixel: f32) -> f32 {
    // Goes on along walls in both directions, so that tufts run on around corners. The noise
    // makes some blades wider. Unequal parts, or zigzag walls would repeat.
    let along = xz.x + 0.87 * xz.y + 0.08 * noise(xz * 3.5 + 80.0) + 7.3 * height;
    // At most one tuft in each stretch of the wall.
    let stretch = 1.5;
    let number = floor(along / stretch);
    let random = hash22(vec2f(number, height));
    if random.x > 0.9 {
        return 0.0;
    }
    let more = hash22(vec2f(number, height + 0.5));
    let width = mix(0.19, 0.27, more.x);
    let count = 2.0 + floor(more.y * 2.99);
    let start = random.y * (stretch - count * width);
    let at = (along - number * stretch - start) / width;
    if at < 0.0 || at > count {
        return 0.0;
    }
    // Blades start from a low swell, so that the gaps between them stay shallow.
    let swell = smoothstep(0.0, 0.8, at) * smoothstep(0.0, 0.8, count - at);
    let long = mix(0.035, 0.068, hash2(vec2f(floor(at), number + 0.5)));
    let wave = 0.5 - 0.5 * cos(at * 6.2832);
    // Too fine to draw from far away.
    let near = 1.0 - smoothstep(0.03, 0.10, pixel);
    // Wider at the bottom than the gaps are at the top.
    return (0.012 * swell + long * wave * (1.4 - 0.4 * wave)) * near;
}

// Leaves with light on them. `facing` is away from the middle of the tree top.
fn foliage_color(input: VertexOutput, paint: u32, facing: vec3f, pixel: f32) -> vec3f {
    // Light and shade end along uneven borders.
    let q = input.world * 3.2;
    let fine = 1.0 - smoothstep(0.08, 0.2, pixel);
    let wave = (vec3f(noise3(q), noise3(q + 31.7), noise3(q + 67.1)) - 0.5) * fine;
    let normal = normalize(facing + 0.7 * wave);
    let up = input.place.w + 0.22 * wave.x;
    let blur = clamp(0.8 * fwidth(up), 0.004, 0.2);
    var color: vec3f;
    if paint >= AUTUMN {
        let light = color_of(input, paint);
        color = mix(light * vec3f(0.72, 0.54, 0.59), light, soft_step(0.45, up, blur));
        color = mix(color, light * vec3f(1.08, 1.12, 1.15), soft_step(0.78, up, blur));
    } else {
        color = mix(color_of(input, 2), color_of(input, 0), soft_step(0.32, up, blur));
        color = mix(color, color_of(input, 1), soft_step(0.62, up, blur));
    }
    var ink = leaf_strokes(input.world, facing, pixel);

    // From close by, blocks can be told apart: each has a tint that fades out towards its
    // edges, with a faint line there in some places.
    let close = 1.0 - smoothstep(4.5, 8.0, distance(input.world, view.camera.xyz));
    if close > 0.0 {
        var inside = 1.0;
        if outer_edges(input.packed).x == 0.0 {
            let at = input.place.xy + 0.30 * wave.yz;
            let to_edge = min(min(at.x, 1.0 - at.x), min(at.y, 1.0 - at.y));
            inside = smoothstep(-0.02, 0.10, to_edge);
            let some = smoothstep(0.50, 0.62, noise3(input.world * 1.9 + 13.0));
            ink = max(ink, pen_line(to_edge, input.world.xz + input.world.y, 0.008, pixel) * 0.16 * some * close);
        }
        color *= 1.0 + 0.20 * (hash3(input.block) - 0.5) * inside * close;
    }

    // The tree top throws no shadows on itself. How it faces decides instead.
    let open = max(input.light, 0.5);
    let lit = lit_color(color, input.world + facing * 0.6, normal, 0.2, open, input.world.xz, pixel, 0.0);
    let near = 1.0 - smoothstep(0.02, 0.07, pixel);
    return in_air(mix(lit, INK * view.haze.w, ink * near), input.world);
}

// The round ends of three leaves here and there, as an ink line on a surface.
fn leaf_strokes(world: vec3f, facing: vec3f, pixel: f32) -> f32 {
    let cell = floor(world * 1.15);
    if hash3(cell + 3.0) > 0.6 {
        return 0.0;
    }
    let offset = (fract(world * 1.15) - 0.5) / 1.15
        - 0.12 * (vec3f(hash3(cell + 11.0), hash3(cell + 23.0), hash3(cell + 37.0)) - 0.5);
    let right = normalize(cross(vec3f(0.05, 1.0, 0.03), facing));
    let at = vec2f(dot(offset, right), dot(offset, cross(facing, right)));
    var ink = 0.0;
    for (var i = -1.0; i <= 1.0; i += 1.0) {
        let there = at - vec2f(i * 0.155, 0.05 * abs(i));
        let arc = abs(length(there) - 0.085);
        ink = max(ink, smoothstep(0.011 + pixel, 0.008, arc) * smoothstep(0.03, 0.0, there.y));
    }
    return ink * 0.6 * smoothstep(0.36, 0.28, abs(dot(offset, facing)));
}

// Lumps, plants and flowers.
fn small_color(input: VertexOutput, paint: u32, normal: vec3f) -> vec3f {
    let a = color_of(input, 0);
    let b = color_of(input, 1);
    if paint == LUMPS {
        let color = color_of(input, LUMPS);
        // A glint towards the sun.
        var glint = 0.0;
        if view.shade.w > 0.0 && dot(normal, view.sun.xyz) > 0.8 {
            glint = view.shade.w * sunlight(input.world, normal, 0);
        }
        return mix(color, min(color * 1.6 + 0.06, vec3f(1.0)), glint);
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

// Tiles with round lower ends that lie over the row below. Returns the distance to the edge of
// the tile, a random number for it, and how far up from its lower end this is.
fn scale(p: vec2f, size: vec2f, pixel: f32) -> vec3f {
    var row = floor(p.y / size.y);
    var up = p.y - row * size.y;
    var x = p.x / size.x + row * 0.5;
    var across = (fract(x) - 0.5) * size.x;
    // How high the round end is here.
    let end = 0.42 * size.y * (1.0 - sqrt(max(1.0 - pow(2.0 * across / size.x, 2.0), 0.0)));
    var edge = abs(up - end);
    if up < end {
        // Between two round ends, the row below shows.
        row -= 1.0;
        x = p.x / size.x + row * 0.5;
        up += size.y;
    } else {
        edge = min(edge, 0.5 * size.x - abs(across));
    }
    let random = mix(hash2(vec2f(floor(x), row) + 5.7), 0.5, smoothstep(0.1, 0.4, pixel));
    return vec3f(edge, random, up);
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
