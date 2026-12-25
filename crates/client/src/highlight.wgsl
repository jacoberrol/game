// The outline of the block that the player looks at, and cracks while it is dug. Both are on
// the flat parts of a shape that is a little larger than the block.

const PAPER = vec3f(0.98, 0.86, 0.62);

// The same as `Vertex` in `highlight.rs`. `cracks` is how far they have spread, from 0 to 1. `lift`
// is how many blocks nearer the shape counts as, for blocks that stick out of their place.
struct Input {
    @location(0) position: vec3f,
    @location(1) outwards: vec3f,
    @location(2) at: vec3f,
    @location(3) normal: vec3f,
    @location(4) edge_0: vec3f,
    @location(5) edge_1: vec3f,
    @location(6) edge_2: vec3f,
    @location(7) edge_3: vec3f,
    @location(8) edge_4: vec3f,
    @location(9) edge_5: vec3f,
    @location(10) cracks: f32,
    @location(11) lift: f32,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    // From 0 to 1 in the block.
    @location(1) at: vec3f,
    @location(2) @interpolate(flat) normal: vec3f,
    @location(3) @interpolate(flat) cracks: f32,
    // For each edge of this part: how far away its line is, how far along it this is, and how
    // long the edge is.
    @location(4) edge_0: vec3f,
    @location(5) edge_1: vec3f,
    @location(6) edge_2: vec3f,
    @location(7) edge_3: vec3f,
    @location(8) edge_4: vec3f,
    @location(9) edge_5: vec3f,
}

@vertex
fn vertex(input: Input) -> VertexOutput {
    let away = distance(input.position, view.camera.xyz);
    let world = input.position + input.outwards * (0.004 + 0.001 * away);
    var position = on_screen(world);
    if input.lift > 0.0 {
        let nearer = on_screen(world - normalize(world - view.camera.xyz) * min(input.lift, 0.8 * away));
        position.z = nearer.z / nearer.w * position.w;
    }
    return VertexOutput(position, world, input.at, input.normal, input.cracks,
        input.edge_0, input.edge_1, input.edge_2, input.edge_3, input.edge_4, input.edge_5);
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    let pixel = length(fwidth(input.world)) * 0.7;
    let edges = array(input.edge_0, input.edge_1, input.edge_2, input.edge_3, input.edge_4, input.edge_5);
    var edge = 9.0;
    var along = 0.0;
    var long = 1.0;
    for (var i = 0; i < 6; i++) {
        let on_edge = clamp(edges[i].y, 0.0, edges[i].z);
        let away = length(vec2f(edges[i].x, edges[i].y - on_edge));
        if away < edge {
            edge = away;
            along = on_edge;
            long = edges[i].z;
        }
    }
    let wave = noise3(input.world * 5.0) - 0.5;
    // A thin paper line with ink on its inner side, to be seen on anything. `fine` is how much
    // of the block one pixel is across the line. `point` is the same for 1 of 1080 parts of the
    // height of the screen, so that lines are not too thin on screens with small pixels.
    let fine = clamp(fwidth(edge), 0.0002, 0.05);
    let point = fine * max(1.0, 0.00107 / view.camera.w);
    let paper_end = max(0.0085, 1.7 * point) * (1.0 + 0.4 * wave);
    let ink_end = paper_end + max(0.0075, 1.8 * point) * (1.0 + 0.4 * wave);
    var paper = soft_step(paper_end, edge, 0.6 * fine);
    var line = 1.0 - soft_step(ink_end, edge, 0.6 * fine);
    // Pen strokes along each edge, with one around each corner.
    let dashes = max(round(6.0 * long), 1.0);
    let from_dash = abs(fract(along / long * dashes + 0.5) - 0.5) * long / dashes;
    let end = 0.052 + 0.012 * wave;
    paper = max(paper, soft_step(end - (ink_end - paper_end), from_dash, 0.6 * pixel));
    line *= 1.0 - soft_step(end, from_dash, 0.6 * pixel);

    let crack = cracks(input.at, input.normal, input.cracks, pixel);
    let glow = with_glow(vec3f(), PAPER, input.world, input.normal, 0.0);
    let light = clamp(dot(max(view.above.rgb + view.sunlit.rgb, glow), vec3f(0.4)), 0.42, 1.0);
    let ink = INK * view.haze.w;
    let color = mix(PAPER * light, ink, paper);
    return vec4f(color, max(line, 0.92 * crack));
}

// Ink along the borders of uneven pieces, from the middle of each side outwards.
fn cracks(at: vec3f, normal: vec3f, spread: f32, pixel: f32) -> f32 {
    if spread <= 0.0 {
        return 0.0;
    }
    // The place on this side, with other pieces on each.
    let side = select(select(at.xy, at.xz, abs(normal.y) > 0.5), at.zy, abs(normal.x) > 0.8);
    let wobble = vec2f(noise(side * 7.0), noise(side * 7.0 + 20.0)) - 0.5;
    let p = side * 3.1 + 0.25 * wobble + 40.0 + 11.0 * dot(normal, vec3f(1.0, 2.0, 3.0));
    let cell = floor(p);
    var nearest = vec2f(9.0);
    for (var i = 0; i < 9; i++) {
        let to = piece_center(cell + vec2f(vec2i(i % 3, i / 3) - 1)) - p;
        if dot(to, to) < dot(nearest, nearest) {
            nearest = to;
        }
    }
    var border = 9.0;
    for (var i = 0; i < 25; i++) {
        let to = piece_center(cell + vec2f(vec2i(i % 5, i / 5) - 2)) - p;
        let between = to - nearest;
        if dot(between, between) > 0.0001 {
            border = min(border, dot(0.5 * (to + nearest), normalize(between)));
        }
    }
    // As if a slope, from above or below, were as far from the middle of the block as its sides.
    let is_slope = abs(normal.y) > 0.5 && abs(normal.y) < 0.9;
    let from_center = select(at - 0.5, vec3f(at.xz - 0.5, 0.5), is_slope);
    let from_middle = length(from_center) - 0.5;
    let reached = spread * 0.42 - from_middle + 0.10 * (noise3(at * 4.0 + 9.0) - 0.5);
    let width = 0.042 * smoothstep(0.0, 0.22, reached) * (0.6 + 0.6 * spread);
    return smoothstep(width + 1.6 * pixel, width - 1.6 * pixel, border) * smoothstep(0.0, 0.03, reached);
}

fn piece_center(cell: vec2f) -> vec2f {
    return cell + 0.15 + 0.7 * hash22(cell);
}
