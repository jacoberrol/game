// Draws players.

struct Input {
    // `Corner` in `figure.rs`.
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) paint: vec4f,
    // `Figure` in `figure.rs`.
    @location(3) feet: vec3f,
    @location(4) yaw: f32,
    @location(5) color: vec3f,
    @location(6) size: vec2f,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) color: vec3f,
    // The place on the figure, so that its paint moves along.
    @location(3) place: vec3f,
}

@vertex
fn vertex(input: Input) -> VertexOutput {
    let world = world_position(input);
    let position = on_screen(world);
    return output(input, position, world, color_of(input));
}

@vertex
fn shadow_vertex(input: Input) -> @builtin(position) vec4f {
    return shadow_projection * vec4f(world_position(input), 1.0);
}

@vertex
fn outline_vertex(input: Input) -> VertexOutput {
    let on_surface = world_position(input);
    let world = on_surface + world_normal(input) * outline_width(on_surface);
    // From inside a figure, its outline would cover everything.
    let from_feet = view.camera.xyz - input.feet;
    let is_inside = length(from_feet.xz) < 0.5 * input.size.x
        && from_feet.y > 0.0 && from_feet.y < input.size.y;
    let position = outline_position(world, !is_inside);
    return output(input, position, world, mix(INK, color_of(input) * 0.12, 0.5));
}

fn output(input: Input, position: vec4f, world: vec3f, color: vec3f) -> VertexOutput {
    return VertexOutput(
        position,
        world,
        world_normal(input),
        color,
        input.position * input.size.xyx,
    );
}

fn color_of(input: Input) -> vec3f {
    return mix(input.paint.rgb, input.color, input.paint.a);
}

fn world_position(input: Input) -> vec3f {
    return input.feet + turn(input.position * input.size.xyx, input.yaw);
}

fn world_normal(input: Input) -> vec3f {
    return turn(normalize(input.normal / input.size.xyx), input.yaw);
}

// Yaw grows to the right, and is 0 along negative z.
fn turn(point: vec3f, yaw: f32) -> vec3f {
    let s = sin(yaw);
    let c = cos(yaw);
    return vec3f(point.x * c - point.z * s, point.y, point.x * s + point.z * c);
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    let pixel = length(fwidth(input.world)) * 0.7;
    let p = vec2f(input.place.x + input.place.z, input.place.y);
    let color = input.color * (1.0 + 0.8 * wash(p * 2.5, pixel * 2.5));
    let normal = normalize(input.normal);
    let lit = lit_color(color, input.world, normal, 0.1, 1.0, p, pixel, 1.0);
    return vec4f(in_air(lit, input.world), 1.0);
}

@fragment
fn outline_fragment(input: VertexOutput) -> @location(0) vec4f {
    return outline_in_air(input.color, input.world);
}
