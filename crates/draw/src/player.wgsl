// Draws players and animals.

// `Placed` in `figure.rs`. The bones are rows of matrices.
struct Figure {
    feet: vec4f,
    bones: array<mat3x4f, 15>,
}

@group(3) @binding(0) var<storage, read> figures: array<Figure>;

// `Corner` in `body.rs`.
struct Input {
    @builtin(instance_index) figure: u32,
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) place: vec3f,
    @location(3) color: vec4f,
    @location(4) accent: vec4f,
    @location(5) bones: vec4u,
    @location(6) weights: vec4f,
    @location(7) pattern: u32,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) color: vec4f,
    @location(3) accent: vec3f,
    // The place on the standing body, so that the paint moves along.
    @location(4) place: vec3f,
    @location(5) @interpolate(flat) pattern: u32,
}

struct OutlineOutput {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) color: vec3f,
}

@vertex
fn vertex(input: Input) -> VertexOutput {
    let bones = bones_of(input);
    let world = world_position(input, bones);
    return VertexOutput(
        on_screen(world),
        world,
        input.normal * bones_turn(bones),
        input.color,
        input.accent.rgb,
        input.place,
        input.pattern,
    );
}

@vertex
fn shadow_vertex(input: Input) -> @builtin(position) vec4f {
    return shadow_projection * vec4f(world_position(input, bones_of(input)), 1.0);
}

@vertex
fn outline_vertex(input: Input) -> OutlineOutput {
    let bones = bones_of(input);
    let on_surface = world_position(input, bones);
    let normal = normalize(input.normal * bones_turn(bones));
    // Thinner than around trees, because hands and boots are small.
    var world = on_surface + normal * outline_width(on_surface) * 0.75;
    // Not under the ground, where the lines around the boots could not be seen.
    world.y = max(world.y, figures[input.figure].feet.y + 0.006);
    return OutlineOutput(on_screen(world), world, mix(INK, input.color.rgb * 0.12, 0.5));
}

fn bones_of(input: Input) -> mat3x4f {
    let bones = input.bones;
    let weights = input.weights;
    return figures[input.figure].bones[bones.x] * weights.x
        + figures[input.figure].bones[bones.y] * weights.y
        + figures[input.figure].bones[bones.z] * weights.z;
}

fn bones_turn(bones: mat3x4f) -> mat3x3f {
    return mat3x3f(bones[0].xyz, bones[1].xyz, bones[2].xyz);
}

fn world_position(input: Input, bones: mat3x4f) -> vec3f {
    return figures[input.figure].feet.xyz + vec4f(input.position, 1.0) * bones;
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    let pixel = length(fwidth(input.world)) * 0.7;
    let p = vec2f(input.place.x + input.place.z, input.place.y);
    let painted = paint(input, pixel);
    let color = painted.rgb * (1.0 + 0.55 * wash(p * 4.0, pixel * 4.0));
    let normal = normalize(input.normal);
    let open = input.color.a;
    let lit = lit_color(color, input.world, normal, 0.1, open, p * 2.0, pixel * 2.0, 0.5);
    let inked = mix(lit, INK, painted.a * mix(0.6, 1.0, view.shade.w));
    return vec4f(in_air(inked, input.world), 1.0);
}

@fragment
fn outline_fragment(input: OutlineOutput) -> @location(0) vec4f {
    return outline_in_air(input.color, input.world);
}

// The same numbers as `Pattern` in `body.rs`.
const PLAIN = 0u;
const KNIT = 1u;
const RIBS = 2u;
const STRIPES = 3u;
const SHIRT = 4u;
const RAIN_JACKET = 5u;
const COAT = 6u;
const TROUSERS = 7u;
const BOOT = 8u;
const HAND = 9u;
const SCARF = 10u;
const STRANDS = 11u;
const COILS = 12u;
const SLEEVE = 13u;
const TWEED = 14u;
const COLLAR = 15u;
const LOCS = 16u;
const WOOL = 17u;
const SHORN = 18u;

// The color of the paint, and how much ink is on it.
fn paint(input: VertexOutput, pixel: f32) -> vec4f {
    let p = input.place;
    let color = input.color.rgb;
    let accent = input.accent;
    let is_front = p.z < 0.0;
    let x = abs(p.x);
    // Around the back, the way around has its seam there.
    switch input.pattern {
        case KNIT: {
            if p.y < 0.915 && p.y > 0.870 {
                return vec4f(color * 0.94, ribs(p.x, 0.013, pixel));
            }
            return vec4f(color, knit(p.xy, pixel));
        }
        case RIBS: {
            return vec4f(color * 0.95, ribs(p.x, 0.014, pixel));
        }
        case STRIPES: {
            let stripe = abs(fract(p.y / 0.052) - 0.5) * 0.052;
            let is_stripe = filled(stripe - 0.0085, pixel) * step(0.90, p.y) * step(p.y, 1.42);
            return vec4f(mix(color, accent, is_stripe), 0.0);
        }
        case SHIRT: {
            var ink = 0.0;
            if is_front {
                ink = max(line(p.x - 0.014, 0.0016, pixel), 0.8 * line(p.x + 0.014, 0.0012, pixel));
                ink = max(ink, buttons(vec2f(p.x, p.y - 0.02), 0.085, 0.005, pixel));
                // A pocket on the chest.
                let pocket = box(vec2f(p.x + 0.072, p.y - 1.265), vec2f(0.030, 0.034));
                ink = max(ink, 0.8 * line(pocket, 0.0016, pixel));
            }
            return vec4f(color, max(ink, 0.6 * line(p.y - 0.852, 0.0012, pixel)));
        }
        case RAIN_JACKET: {
            var ink = 0.7 * line(p.y - 0.800, 0.0014, pixel);
            if is_front {
                ink = max(ink, line(p.x - 0.022, 0.0018, pixel));
                // Snaps on the flap over the zip.
                ink = max(ink, buttons(vec2f(p.x, p.y), 0.115, 0.0065, pixel));
                let pocket = box(vec2f(x - 0.105, p.y - 0.915), vec2f(0.042, 0.048));
                ink = max(ink, line(pocket, 0.0018, pixel));
                let flap = line(p.y - 0.938, 0.0018, pixel) * step(x, 0.147) * step(0.063, x);
                ink = max(ink, flap);
            }
            // A seam across the shoulders.
            ink = max(ink, 0.7 * line(p.y - 1.330 - 0.15 * x * x, 0.0014, pixel));
            return vec4f(color, ink);
        }
        case COAT: {
            var ink = 0.0;
            var cloth = color;
            if is_front {
                // The lapels leave a gap that shows what is under the coat.
                let gap = (p.y - 1.270) * 0.27 - x;
                cloth = mix(color, accent, filled(-gap, pixel) * step(1.27, p.y));
                let lapel = (p.y - 1.225) * 0.46 - x;
                if p.y > 1.225 {
                    ink = max(line(gap, 0.0020, pixel), line(lapel, 0.0018, pixel));
                    let notch = line(p.y - 1.385 - 0.35 * (x - 0.05), 0.0018, pixel);
                    ink = max(ink, notch * step(0.0, lapel) * step(gap, 0.0));
                } else {
                    ink = line(p.x - 0.020, 0.0018, pixel);
                }
                let button = vec2f(p.x + 0.012, p.y - 0.935);
                if p.y > 0.86 && p.y < 1.21 {
                    ink = max(ink, buttons(button, 0.125, 0.0095, pixel));
                }
                let slot = box(vec2f(x - 0.105, p.y - 0.930), vec2f(0.040, 0.012));
                ink = max(ink, line(slot, 0.0017, pixel));
            } else if p.y < 0.86 {
                // The slit at the back.
                ink = line(half_turn(input), 0.0018, pixel);
            }
            return vec4f(cloth, ink);
        }
        case TROUSERS: {
            // A crease in front, and folds behind the knees.
            let crease = 0.35 * line(p.x, 0.0014, pixel) * step(p.y, 0.80);
            let fold = p.y - 0.505 - 0.10 * x + 0.02 * noise(p.xy * 30.0);
            let folds = min(abs(fold), abs(fold + 0.024));
            let is_back = step(0.02, p.z);
            return vec4f(color, max(crease * step(p.z, 0.0), 0.7 * line(folds, 0.0013, pixel) * is_back));
        }
        case BOOT: {
            let sole = filled(p.y - 0.020, pixel);
            var ink = line(p.y - 0.020, 0.0017, pixel);
            // Laces over the instep.
            let lace = abs(fract(p.y / 0.021) - 0.5) * 0.021;
            if p.z < 0.0 && p.z > -0.085 && p.y > 0.075 {
                ink = max(ink, line(lace, 0.0016, pixel) * step(abs(p.x), 0.020));
            }
            return vec4f(mix(color, color * 0.45, sole), ink);
        }
        case HAND: {
            // Between the fingers.
            let finger = abs(fract((p.z + 0.011) / 0.0155) - 0.5) * 0.0155;
            let between = 0.0078 - finger;
            let is_finger = step(p.y, 0.800 - 0.3 * abs(p.z + 0.012));
            return vec4f(color, 0.75 * line(between, 0.0010, pixel) * is_finger);
        }
        case SCARF: {
            let is_end = p.z > 0.5;
            if is_end {
                let stripes = max(
                    filled(abs(p.y - 0.045) - 0.007, pixel),
                    filled(abs(p.y - 0.070) - 0.005, pixel),
                );
                let fringe = ribs(p.x, 0.009, pixel) * step(p.y, 0.022);
                let ribs = 0.4 * ribs(p.x, 0.012, pixel);
                return vec4f(mix(color, accent, stripes), max(fringe, ribs));
            }
            return vec4f(color, 0.45 * ribs(p.x, 0.015, pixel));
        }
        case STRANDS: {
            let across = p.x / 0.013;
            let strand = floor(across);
            let bend = 0.25 * sin(p.y * 40.0 + strand);
            let drawn = smoothstep(0.52, 0.62, noise(vec2f(strand * 3.7, p.y * 14.0)));
            let ink = line((fract(across + bend) - 0.5) * 0.013, 0.0011, pixel) * drawn;
            // Broad locks of lighter and darker paint.
            let lock = 1.0 + 0.30 * (noise_at(vec2f(p.x * 45.0, p.y * 4.0), pixel * 45.0) - 0.5);
            return vec4f(color * lock, 0.7 * ink);
        }
        case COILS: {
            // Small arcs, as on the tops of trees.
            let at = p.xy / 0.030;
            let cell = floor(at);
            let random = hash22(cell + 5.0);
            let middle = 0.35 + 0.3 * random;
            let to = fract(at) - middle;
            let arc = abs(length(to) - 0.22) * 0.030;
            let is_arc = step(to.x * (random.x - 0.5) + to.y * 0.5, 0.05) * step(0.35, random.y);
            return vec4f(color, 0.75 * line(arc, 0.0013, pixel) * is_arc);
        }
        case LOCS: {
            // Ink where a strand meets the next one, and short marks where it is wound.
            let groove = smoothstep(0.0, 0.15, p.z) * smoothstep(0.52, 0.42, p.z);
            let inside = 1.0 - 0.35 * smoothstep(0.42, 0.0, p.z);
            let wound = abs(fract((p.y + p.x * 0.5) / 0.034) - 0.5) * 0.034;
            let mark = line(wound, 0.0010, pixel) * smoothstep(0.92, 0.75, p.z);
            return vec4f(color * inside, max(0.85 * groove, 0.5 * mark));
        }
        case WOOL: {
            // Curls: arcs that hang down, here and there.
            let at = p.xy / 0.105;
            let random = hash22(floor(at) + 11.0);
            let to = fract(at) - 0.38 - 0.24 * random;
            let arc = abs(length(to) - 0.27) * 0.105;
            let is_down = smoothstep(-0.05, 0.05, to.x * sign(p.x) + to.y * (random.y - 0.5));
            return vec4f(color, 0.8 * line(arc, 0.0032, pixel) * is_down * step(0.40, random.x));
        }
        case SHORN: {
            // Rows that the shears left.
            let row = (fract(p.y / 0.055 + 0.15 * sin(p.x * 9.0)) - 0.5) * 0.055;
            let drawn = smoothstep(0.45, 0.60, noise(vec2f(p.x * 16.0, floor(p.y / 0.055) * 3.7)));
            return vec4f(color, 0.45 * line(row, 0.0022, pixel) * drawn);
        }
        case SLEEVE: {
            // Folds inside the elbow, and the seam of the cuff.
            let fold = p.y - 1.112 + 0.12 * p.x + 0.02 * noise(p.xy * 25.0);
            let folds = min(abs(fold), abs(fold - 0.026));
            let is_inside = smoothstep(0.035, 0.015, x) * step(p.z, 0.0);
            let cuff = 0.8 * line(p.y - 0.925, 0.0015, pixel);
            return vec4f(color, max(cuff, 0.7 * line(folds, 0.0013, pixel) * is_inside));
        }
        case TWEED: {
            let at = p.xz / 0.016;
            let fleck = step(0.62, noise(at * 2.0)) * (1.0 - smoothstep(0.004, 0.010, pixel));
            return vec4f(mix(color, accent, 0.45 * fleck), 0.0);
        }
        case COLLAR: {
            // Two points that meet at the top button.
            let gap = abs(p.x) - (1.482 - p.y) * 0.75;
            let is_gap = filled(gap, pixel) * step(p.z, 0.0);
            return vec4f(mix(color, accent, is_gap), line(gap, 0.0020, pixel) * step(p.z, 0.0));
        }
        default: {
            return vec4f(color, 0.0);
        }
    }
}

// How far around a place is from the middle of the back, in blocks.
fn half_turn(input: VertexOutput) -> f32 {
    return input.place.x - sign(input.place.x) * 0.45;
}

// Rows of small V shapes in columns.
fn knit(p: vec2f, pixel: f32) -> f32 {
    let column = 0.020;
    let x = abs(fract(p.x / column) - 0.5) * column;
    let row = 0.017;
    let y = (fract((p.y - 0.9 * x) / row) - 0.5) * row;
    let patches = smoothstep(0.35, 0.60, noise(p * 13.0));
    return 0.50 * line(y, 0.0013, pixel) * step(x, 0.0075) * (0.25 + 0.75 * patches);
}

fn ribs(x: f32, width: f32, pixel: f32) -> f32 {
    return 0.55 * line((fract(x / width) - 0.5) * width, 0.0013, pixel);
}

// Round buttons above each other.
fn buttons(p: vec2f, apart: f32, size: f32, pixel: f32) -> f32 {
    let y = (fract(p.y / apart) - 0.5) * apart;
    return filled(length(vec2f(p.x, y)) - size, pixel);
}

// How far outside a box a place is.
fn box(p: vec2f, size: vec2f) -> f32 {
    let out = abs(p) - size;
    return length(max(out, vec2f(0.0))) + min(max(out.x, out.y), 0.0);
}

// Ink where `away` is close to 0. It fades before it gets finer than a pixel.
fn line(away: f32, width: f32, pixel: f32) -> f32 {
    let soft = max(pixel, 0.0004);
    return smoothstep(width + soft, max(width - soft, 0.0), abs(away))
        * (1.0 - smoothstep(1.5 * width, 6.0 * width, pixel));
}

// 1 where `away` is below 0.
fn filled(away: f32, pixel: f32) -> f32 {
    return smoothstep(pixel, -pixel, away);
}
