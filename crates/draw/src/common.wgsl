// Light, sky and noise. Comes before each of the other shaders. `OUTLINE_END` and
// the numbers of `glow.rs` are from `render.rs`.

// The same as `View` in `render.rs`.
struct View {
    // From the world, relative to the camera, to the screen, and back.
    view_projection: mat4x4f,
    inverse: mat4x4f,
    // From the world to each shadow map: the sharp and the wide one for a direction close to
    // that of the sun, and both for the direction used before.
    shadow: array<mat4x4f, 4>,
    // Its place, and the size of a pixel in blocks for each block of distance.
    camera: vec4f,
    // The direction to the sun, and the distance at which everything has faded to the sky.
    sun: vec4f,
    // Colors of light and of the sky, the same as `Colors` in `light.rs`. The last numbers are:
    // how much of the light comes from the newer direction.
    sunlit: vec4f,
    // How strong the sun is. At 0 there are no shadow maps.
    shade: vec4f,
    above: vec4f,
    // How bright ink is.
    haze: vec4f,
    // How well stars can be seen.
    horizon: vec4f,
    zenith: vec4f,
    // How much of the glow there is.
    glow: vec4f,
    sun_color: vec4f,
    cloud: vec4f,
    cloud_foot: vec4f,
}

@group(0) @binding(0) var<uniform> view: View;
// `GlowMap` in `render.rs`: for each cube of blocks, 1 more than its slot in the pages, or 0 where
// no block shines.
@group(0) @binding(2) var<storage, read> glow_index: array<u32>;
@group(0) @binding(3) var glow_sampler: sampler;
// How much light is left of `MAX_LIGHT`, and how much of a place is not solid.
@group(0) @binding(4) var glow_page_0: texture_3d<f32>;
@group(0) @binding(5) var glow_page_1: texture_3d<f32>;
@group(0) @binding(6) var glow_page_2: texture_3d<f32>;
@group(0) @binding(7) var glow_page_3: texture_3d<f32>;
@group(0) @binding(8) var glow_page_4: texture_3d<f32>;
@group(0) @binding(9) var glow_page_5: texture_3d<f32>;
@group(0) @binding(10) var glow_page_6: texture_3d<f32>;
@group(0) @binding(11) var glow_page_7: texture_3d<f32>;
@group(1) @binding(0) var shadow_maps: texture_depth_2d_array;
@group(1) @binding(1) var shadow_sampler: sampler_comparison;
// The part of `view.shadow` for the map that is being drawn.
@group(2) @binding(0) var<uniform> shadow_projection: mat4x4f;

const INK = vec3f(0.055, 0.030, 0.040);
// The width of outlines for each block of distance: 2.6 pixels of 1080.
const OUTLINE = 0.00278;
const TURN = 6.2831853;
// Where light comes from when there is little or no sun.
const ABOVE = vec3f(0.34, 0.86, 0.38);

// Paint in the light of the sun, in three flat steps. `soft` is more for what lets some light
// through, and `open` less in corners, from 0 to 1. `p` is a place on the surface for uneven
// borders, and `pixel` the size of a pixel, both in blocks. `strokes` is how strong the pen
// strokes in the shade are.
fn lit_color(
    color: vec3f,
    world: vec3f,
    normal: vec3f,
    soft: f32,
    open: f32,
    p: vec2f,
    pixel: f32,
    strokes: f32,
) -> vec3f {
    let border = 0.2 * (noise_at(p * 2.6, pixel * 2.6) - 0.5);
    var steps = vec2f(0.0, 1.0);
    if view.shade.w > 0.0 {
        // What faces the sun by this much has all of its light. Less when the sun is low, so
        // that level ground is still lit.
        let full = clamp(1.1 * view.sun.y, 0.01, 0.5);
        let facing = smoothstep(0.0, full, dot(normal, view.sun.xyz) + soft + border * full);
        steps = light_steps(min(facing, sunlight(world, normal, 0)));
        if view.sunlit.w < 1.0 {
            let before = light_steps(min(facing, sunlight(world, normal, 2)));
            steps = mix(before, steps, view.sunlit.w);
        }
    }
    let from_above = light_steps(smoothstep(0.0, 0.8, dot(normal, ABOVE) + soft + border * 0.5));
    let uneven = open + 0.12 * (noise_at(p * 3.0, pixel * 3.0) - 0.5);
    let corner = soft_step(0.34, uneven, max(0.06, 0.7 * fwidth(uneven)));
    let daylight = mix(view.shade.rgb, view.sunlit.rgb, steps.x) + view.above.rgb * from_above.x;
    let light = with_glow(daylight, color, world, normal, soft)
        * mix(vec3f(0.80, 0.78, 0.86), vec3f(1.0), corner);

    let slant = fract((p.x + p.y * 0.9 + 0.05 * noise(p * 4.0)) * 6.0) - 0.5;
    let stroke = smoothstep(0.10 + pixel * 6.0, 0.06, abs(slant))
        * steps.y
        * smoothstep(0.35, 0.55, noise(p * 1.4 + 70.0))
        * (1.0 - smoothstep(0.008, 0.028, pixel));
    return mix(color * light, INK, stroke * strokes * 0.20 * view.shade.w);
}

// The light of a flame, and what is left of it on grass, leaves and blue cloth. With only the
// first, green would look like mustard.
const FLAME = vec3f(1.0, 0.62, 0.27);
const PALE_FLAME = vec3f(0.80, 0.80, 0.58);
const BRIGHTNESS = vec3f(0.30, 0.59, 0.11);

// Adds the light of blocks to `light`, as far as it is stronger. `color` is that of the paint.
fn with_glow(light: vec3f, color: vec3f, world: vec3f, normal: vec3f, soft: f32) -> vec3f {
    let there = glow_at(world + normal * 0.5);
    if there.x <= 0.0 {
        return light;
    }
    let pixel = distance(world, view.camera.xyz) * view.camera.w;
    // Uneven borders, in blocks. Not at the very end, so that no light reaches further than it
    // should.
    let uneven = 0.9 * (noise3(world * 0.6 + 5.0) - 0.5) + 0.25 * (noise3(world * 2.3) - 0.5);
    let left = there.x + uneven * min(0.5 * there.x, 1.0);
    // Two painted rings around what shines, and beyond them a light that fades into the dark.
    let blur = max(0.07, 1.5 * pixel);
    var strength = 0.42 * smoothstep(0.0, 5.6, left) + 0.24 * soft_step(6.8, left, blur)
        + 0.32 * soft_step(9.3, left, blur);
    // Light gets weaker by 1 for each block of the way, so the difference between two places
    // says how much a surface faces it. Not on the sides of cubes, with no light inside.
    let behind = glow_at(world - normal * 0.4);
    let facing = clamp((there.x - behind.x) / 0.9, -1.0, 1.0) + soft;
    let shaded = 1.0 - soft_step(0.12, facing, 0.10);
    strength *= 1.0 - 0.62 * shaded * smoothstep(0.7, 0.95, behind.y);
    // Strong greens and blues keep their color, and gray becomes only a little warm.
    let cool = max(color.g, color.b);
    let most = max(max(color.r, cool), 0.001);
    let strong = smoothstep(0.2, 0.6, 1.0 - min(min(color.r, color.g), color.b) / most);
    let pale = smoothstep(-0.45, 0.20, (cool - color.r) / most) * mix(0.3, 1.0, strong);
    let glow = strength * mix(FLAME, PALE_FLAME, pale);
    // The light of the night counts less than that of the day, so that even weak light is warm.
    let bright = dot(glow, BRIGHTNESS);
    let already = dot(light, BRIGHTNESS);
    let part = max(bright - already * already / (already + 0.15), 0.0) / max(bright, 0.001);
    // Less of the blue of the night, or both together would be gray.
    return light * (1.0 - 0.6 * part) + glow * part;
}

// How much light of blocks is left at a place, in blocks, and how much there is not solid.
fn glow_at(world: vec3f) -> vec2f {
    let cube = vec3i(floor(world / GLOW_CUBE));
    if cube.y < 0 || cube.y >= GLOW_INDEX_HEIGHT {
        return vec2f();
    }
    let around = cube.xz & vec2i(GLOW_INDEX_WIDTH - 1);
    let number = glow_index[(around.y * GLOW_INDEX_HEIGHT + cube.y) * GLOW_INDEX_WIDTH + around.x];
    if number == 0 {
        return vec2f();
    }
    let slot = (number - 1) % (GLOW_PAGE.x * GLOW_PAGE.y * GLOW_PAGE.z);
    let corner = vec3u(slot, slot / GLOW_PAGE.x, slot / (GLOW_PAGE.x * GLOW_PAGE.y)) % GLOW_PAGE;
    let width = GLOW_CUBE + 2.0;
    let at = (vec3f(corner) * width + 1.0 + world - vec3f(cube) * GLOW_CUBE) / (vec3f(GLOW_PAGE) * width);
    let found = glow_texel((number - 1) / (GLOW_PAGE.x * GLOW_PAGE.y * GLOW_PAGE.z), at);
    // Solid blocks have no light and must not count.
    return vec2f(MAX_LIGHT * found.x / max(found.y, 0.02), found.y);
}

fn glow_texel(page: u32, at: vec3f) -> vec2f {
    switch page {
        case 0: { return textureSampleLevel(glow_page_0, glow_sampler, at, 0.0).xy; }
        case 1: { return textureSampleLevel(glow_page_1, glow_sampler, at, 0.0).xy; }
        case 2: { return textureSampleLevel(glow_page_2, glow_sampler, at, 0.0).xy; }
        case 3: { return textureSampleLevel(glow_page_3, glow_sampler, at, 0.0).xy; }
        case 4: { return textureSampleLevel(glow_page_4, glow_sampler, at, 0.0).xy; }
        case 5: { return textureSampleLevel(glow_page_5, glow_sampler, at, 0.0).xy; }
        case 6: { return textureSampleLevel(glow_page_6, glow_sampler, at, 0.0).xy; }
        default: { return textureSampleLevel(glow_page_7, glow_sampler, at, 0.0).xy; }
    }
}

// The brightness in three steps, and how much of the darkest shade there is.
fn light_steps(lit: f32) -> vec2f {
    let blur = 0.7 * fwidth(lit);
    let soft = max(0.03, blur);
    let steps = 0.5 * soft_step(0.22, lit, soft) + 0.5 * soft_step(0.72, lit, soft);
    return vec2f(steps, 1.0 - soft_step(0.12, lit, max(0.06, blur)));
}

// The part of the sun's light that arrives, from 0 to 1. `first` is the sharp map to use, and
// the wide one comes after it.
fn sunlight(world: vec3f, normal: vec3f, first: u32) -> f32 {
    // From one map to the next, and then to no shadows, without a visible border.
    let to_wide = smoothstep(0.75, 0.95, from_middle(world, first));
    let to_none = smoothstep(0.75, 0.95, from_middle(world, first + 1));
    var light = 1.0;
    if to_wide < 1.0 {
        light = shadow_light(world, normal, first);
    }
    if to_wide > 0.0 {
        var wide = 1.0;
        if to_none < 1.0 {
            wide = mix(shadow_light(world, normal, first + 1), 1.0, to_none);
        }
        light = mix(light, wide, to_wide);
    }
    return light;
}

// How far a place is from the middle of a shadow map, where its edges are at 1.
fn from_middle(world: vec3f, map: u32) -> f32 {
    let at = abs((view.shadow[map] * vec4f(world, 1.0)).xy);
    return max(at.x, at.y);
}

fn shadow_light(world: vec3f, normal: vec3f, map: u32) -> f32 {
    // The width and height of what the map shows, in blocks.
    let rows = transpose(view.shadow[map]);
    let size = 2.0 / vec2f(length(rows[0].xyz), length(rows[1].xyz));
    let texel = size / vec2f(textureDimensions(shadow_maps));
    let step = max(vec2f(0.014), texel);
    // As far from the surface as the samples below reach to the side. Then level ground does
    // not shade itself, however low the sun is.
    let away = 1.15 * (2.0 * step + texel);
    let place = view.shadow[map] * vec4f(world + normal * max(away.x, away.y), 1.0);
    let at = place.xy * vec2f(0.5, -0.5) + 0.5;
    var sum = 0.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let place_there = at + vec2f(f32(x), f32(y)) * step / size;
            sum += textureSampleCompareLevel(shadow_maps, shadow_sampler, place_there, map, place.z);
        }
    }
    return smoothstep(0.42, 0.58, sum / 25.0);
}

// The color of something as seen from the camera: with haze, and fading to the sky.
fn in_air(color: vec3f, world: vec3f) -> vec3f {
    let to = world - view.camera.xyz;
    let hazy = mix(color, view.haze.rgb, smoothstep(25.0, 240.0, length(to)) * 0.45);
    return fade_to_sky(hazy, to, smoothstep(0.6 * view.sun.w, view.sun.w, length(to.xz)));
}

// Ink gets more see-through further away, so that it fades into whatever is behind it. It is
// darker at night, because it must stay darker than all that it surrounds.
fn outline_in_air(color: vec3f, world: vec3f) -> vec4f {
    let away = distance(world, view.camera.xyz);
    let fade = smoothstep(0.1 * view.sun.w, OUTLINE_END * view.sun.w, away);
    return vec4f(in_air(color * view.haze.w, world), 1.0 - fade);
}

fn fade_to_sky(color: vec3f, to: vec3f, fade: f32) -> vec3f {
    if fade <= 0.0 {
        return color;
    }
    return mix(color, sky(normalize(to)), fade);
}

// How far to move the back of something outwards, so that it shows as an outline.
fn outline_width(world: vec3f) -> f32 {
    let away = distance(world, view.camera.xyz);
    // Thinner far away, or distant hills would be all ink. But never so thin that it breaks
    // up between pixels.
    let width = OUTLINE * mix(1.0, 0.4, smoothstep(10.0, 90.0, away));
    let uneven = 0.75 + 0.5 * noise3(world * 2.3);
    return max(width * uneven, 0.9 * view.camera.w) * away;
}

// Where a place in the world is on the screen. First relative to the camera, because the large
// numbers of places in the world would make things tremble.
fn on_screen(world: vec3f) -> vec4f {
    return view.view_projection * vec4f(world - view.camera.xyz, 1.0);
}

// Triangles that are not seen have all corners at the same place behind the camera.
fn outline_position(world: vec3f, seen: bool) -> vec4f {
    return select(vec4f(0.0, 0.0, -1.0, 1.0), on_screen(world), seen);
}

fn sky(direction: vec3f) -> vec3f {
    let up = clamp(direction.y, 0.0, 1.0);
    // Solid noise has no seam and no pole.
    let q = direction * vec3f(4.0, 9.0, 4.0);
    let high = smoothstep(0.02, 0.55, up + 0.12 * (noise3(q) - 0.5));
    var color = mix(view.horizon.rgb, view.zenith.rgb, high);
    let v = noise3(q * 0.7) * 0.6 + noise3(q * 1.89 + 9.0) * 0.4;
    // Around where the sun is or went down, mostly along the horizon.
    let along = dot(direction.xz, view.sun.xz) / max(length(view.sun.xz), 0.01);
    let from_sun = distance(direction, view.sun.xyz);
    let glow = max(
        smoothstep(-0.35, 1.0, along) * exp(-4.5 * up),
        0.8 * exp(-3.5 * from_sun),
    ) * view.glow.w;
    color = mix(color, view.glow.rgb, glow);
    color *= 1.0 + 0.35 * wash_of(v, 1.0);
    if view.horizon.w > 0.0 {
        color = mix(color, vec3f(0.80, 0.76, 0.62), stars(direction) * view.horizon.w);
    }
    color = draw_sun(color, direction, from_sun);

    let cloud = clouds(direction);
    let pixel = view.camera.w * CLOUDS / TURN;
    let inside = cloud.x + 0.006 * (noise3(q * 9.0) - 0.5);
    let soft = max(0.002, pixel * 0.7);
    let foot = smoothstep(0.17, 0.15, cloud.y + 0.05 * noise3(q * 3.0));
    let paint = mix(mix(view.cloud.rgb, view.cloud_foot.rgb, foot), view.glow.rgb, 0.45 * glow);
    color = mix(color, paint, smoothstep(-soft, soft, inside));
    let line = smoothstep(0.0050 + max(0.0025, pixel), 0.0050, abs(inside - 0.003))
        * smoothstep(0.10, 0.25, noise3(q * 2.0 + 5.0));
    return mix(color, vec3f(0.20, 0.17, 0.18) * view.haze.w, line * 0.75);
}

// The radius of the sun, as a part of the distance to it.
const SUN_SIZE = 0.050;

// A disc with a pen line around it, like the clouds. It sinks into the haze at the horizon.
fn draw_sun(color: vec3f, direction: vec3f, from_sun: f32) -> vec3f {
    if from_sun > 1.3 * SUN_SIZE {
        return color;
    }
    let pixel = view.camera.w;
    let inside = SUN_SIZE - from_sun + 0.004 * (noise3(direction * 45.0) - 0.5);
    let soft = max(0.0008, pixel * 0.7);
    let line = smoothstep(0.0022 + max(0.0010, pixel), 0.0022, abs(inside - 0.002))
        * smoothstep(0.15, 0.30, noise3(direction * 30.0 + 5.0));
    // A little darker towards the lower edge.
    let low = smoothstep(0.004, -0.004, dot(direction - view.sun.xyz, vec3f(0.0, 1.0, 0.0))
        + 0.5 * SUN_SIZE + 0.01 * (noise3(direction * 25.0) - 0.5));
    let paint = view.sun_color.rgb * mix(vec3f(1.0), vec3f(0.97, 0.86, 0.80), low);
    let drawn = mix(mix(color, paint, smoothstep(-soft, soft, inside)),
        vec3f(0.20, 0.17, 0.18) * view.haze.w, line * 0.75);
    return mix(color, drawn, smoothstep(-0.005, 0.03, direction.y));
}

// A few small stars with four points, from 0 to 1. Rows of squares go around the sky, with
// fewer squares higher up.
fn stars(direction: vec3f) -> f32 {
    const ROW = 0.13;
    if direction.y < 0.05 {
        return 0.0;
    }
    let height = asin(min(direction.y, 1.0)) / ROW;
    let row = floor(height);
    let around = cos((row + 0.5) * ROW);
    let count = max(floor(TURN * around / ROW), 1.0);
    let turn = fract(atan2(direction.z, direction.x) / TURN + 1.0) * count;
    let id = vec2f(floor(turn) + 3.7, row);
    let random = hash22(id);
    let size = mix(0.0035, 0.0085, pow(random.y, 3.0));
    let place = 0.15 + 0.7 * hash22(id + 31.3);
    let at = abs(vec2f((fract(turn) - place.x) * TURN / count * around, (fract(height) - place.y) * ROW));
    let points = sqrt(at / size);
    let edge = 1.0 - points.x - points.y;
    let round = 1.0 - length(at) / (0.35 * size);
    let shape = smoothstep(0.0, 0.25, max(edge, 0.6 * round));
    return shape * step(random.x, 0.38) * smoothstep(0.08, 0.35, direction.y);
}

// At most this many clouds stand around the horizon.
const CLOUDS = 13.0;

// Heaps of balls with a flat foot. Returns the distance inside the edge, where a cloud's place
// is 1 wide, and how high up in the cloud this is.
fn clouds(direction: vec3f) -> vec2f {
    let around = atan2(direction.z, direction.x) / TURN * CLOUDS;
    let height = asin(clamp(direction.y, -1.0, 1.0)) / TURN * CLOUDS;
    let at = vec2f(select(around, around + CLOUDS, around < 0.0), height);
    var best = vec2f(-1.0, 0.0);
    // The highest cloud ends below this.
    if height < 0.0 || height > 0.75 {
        return best;
    }
    for (var i = -1.0; i <= 1.0; i += 1.0) {
        let cell = floor(at.x) + i;
        let id = (cell + CLOUDS) % CLOUDS;
        let random = hash22(vec2f(id, 13.65));
        if random.x < 0.25 {
            continue;
        }
        let size = 0.34 * (0.7 + 0.6 * random.y);
        let foot = vec2f(cell + 0.3 + 0.4 * random.y, 0.15 * (1.0 + 0.7 * random.x));
        for (var ball = 0.0; ball < 6.0; ball += 1.0) {
            let varied = hash22(vec2f(id * 7.0 + ball, 1.95));
            let side = (ball - 2.5) / 2.5;
            let radius = size * (0.42 - 0.2 * abs(side) + 0.12 * varied.x);
            let center = foot
                + vec2f(side * size * 1.05, radius * 0.55 + size * 0.1 * varied.y);
            let inside = min(radius - distance(at, center), at.y - foot.y);
            if inside > best.x {
                best = vec2f(inside, (at.y - foot.y) / size);
            }
        }
    }
    return best;
}

// Uneven paint, as a part of the brightness: broad washes, and darker where a wash ends.
// `pixel` is the size of a pixel in units of `p`, as for all that follow.
fn wash(p: vec2f, pixel: f32) -> f32 {
    let v = noise_at(p, pixel) * 0.6 + noise_at(p * 2.7 + 9.0, pixel * 2.7) * 0.4;
    return wash_of(v, 1.0 - smoothstep(0.03, 0.12, pixel));
}

fn wash_of(v: f32, edges: f32) -> f32 {
    return (v - 0.5) * 0.30 - smoothstep(0.05, 0.0, abs(v - 0.5)) * 0.055 * edges;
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

// The same, but even where it is too fine for the pixels and would flicker.
fn noise_at(p: vec2f, pixel: f32) -> f32 {
    return mix(noise(p), 0.5, smoothstep(0.25, 0.8, pixel));
}

fn noise3(p: vec3f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    var layers = vec2f();
    for (var z = 0; z < 2; z++) {
        let j = i + vec3f(0.0, 0.0, f32(z));
        let low = mix(hash3(j), hash3(j + vec3f(1.0, 0.0, 0.0)), u.x);
        let high = mix(hash3(j + vec3f(0.0, 1.0, 0.0)), hash3(j + vec3f(1.0, 1.0, 0.0)), u.x);
        layers[z] = mix(low, high, u.y);
    }
    return mix(layers.x, layers.y, u.z);
}
