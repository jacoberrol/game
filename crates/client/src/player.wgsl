// Draws players as boxes.

struct View {
    view_projection: mat4x4f,
    camera: vec4f,
    // The color, and the distance at which everything has faded to it.
    sky: vec4f,
}

@group(0) @binding(0) var<uniform> view: View;

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) world_position: vec3f,
    @location(1) @interpolate(flat) color: vec3f,
}

const CORNERS = array(
    vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
    vec2f(-1.0, -1.0), vec2f(1.0, 1.0), vec2f(-1.0, 1.0),
);
// Brightness of sides that face along each axis, the same as for blocks.
const LIGHT_POSITIVE = vec3f(0.7, 1.0, 0.85);
const LIGHT_NEGATIVE = vec3f(0.6, 0.4, 0.5);

@vertex
fn vertex(
    @builtin(vertex_index) index: u32,
    @location(0) feet: vec3f,
    @location(1) yaw: f32,
    @location(2) color: vec3f,
    // Width and height.
    @location(3) size: vec2f,
) -> VertexOutput {
    // The box has two sides along each axis. `u` cross `v` points out of the box.
    let side = index / 6;
    let axis = side % 3;
    let outwards = select(-1.0, 1.0, side < 3);
    let corner = CORNERS[index % 6];
    var normal = vec3f();
    normal[axis] = outwards;
    var local = normal;
    local[(axis + 1) % 3] = corner.x * outwards;
    local[(axis + 2) % 3] = corner.y;

    let scaled = vec3f(local.x * size.x / 2, (local.y + 1) / 2 * size.y, local.z * size.x / 2);
    let world_position = feet + turn(scaled, yaw);
    let facing = turn(normal, yaw);
    let light = select(LIGHT_NEGATIVE, LIGHT_POSITIVE, facing > vec3f());
    return VertexOutput(
        view.view_projection * vec4f(world_position, 1.0),
        world_position,
        color * dot(facing * facing, light),
    );
}

// Yaw grows to the right, and is 0 along negative z.
fn turn(point: vec3f, yaw: f32) -> vec3f {
    let s = sin(yaw);
    let c = cos(yaw);
    return vec3f(point.x * c - point.z * s, point.y, point.x * s + point.z * c);
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    let distance = distance(input.world_position.xz, view.camera.xz);
    let fade = smoothstep(0.7 * view.sky.w, view.sky.w, distance);
    return vec4f(mix(input.color, view.sky.rgb, fade), 1.0);
}
