struct View {
    view_projection: mat4x4f,
    camera: vec4f,
    // The color, and the distance at which everything has faded to it.
    sky: vec4f,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var textures: texture_2d_array<f32>;
@group(0) @binding(2) var texture_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) world_position: vec3f,
    @location(1) texture_position: vec2f,
    @location(2) brightness: f32,
    @location(3) @interpolate(flat) layer: u32,
}

// Brightness of each `Side` in `mesh.rs`: east, up, south, west, down, north and cross.
const SIDE_LIGHT = array(0.7, 1.0, 0.85, 0.6, 0.4, 0.5, 0.95);
// Brightness of a corner by how many blocks around it are empty.
const CORNER_LIGHT = array(0.45, 0.65, 0.82, 1.0);
// How much to grow quads, in blocks for each block of distance.
const GAP_COVER = 0.0002;

@vertex
fn vertex(
    @location(0) chunk: vec3f,
    @location(1) vertex: u32,
    @location(2) layer: u32,
) -> VertexOutput {
    // Unpacks `Vertex` in `mesh.rs`.
    let local = vec3f(vec3u(vertex, vertex >> 6, vertex >> 12) & vec3u(63));
    let shade = (vertex >> 18) & 3;
    let side = (vertex >> 20) & 7;

    // Textures are upright, not mirrored, and repeat for each block.
    var texture_position: vec2f;
    switch side {
        case 0: { texture_position = vec2f(-local.z, -local.y); }
        case 1: { texture_position = vec2f(local.x, local.z); }
        case 3: { texture_position = vec2f(local.z, -local.y); }
        case 4: { texture_position = vec2f(local.x, -local.z); }
        case 5: { texture_position = vec2f(-local.x, -local.y); }
        default: { texture_position = vec2f(local.x, -local.y); }
    }

    // The corner of one quad can be on the edge of a longer one, and rounding would leave
    // tiny gaps there. Growing every quad by a small part of a pixel closes them.
    let outwards = vec3f(vec3u(vertex >> 23, vertex >> 25, vertex >> 27) & vec3u(3)) - 1.0;
    let to_camera = distance(chunk + local, view.camera.xyz);
    let world_position = chunk + local + outwards * to_camera * GAP_COVER;
    return VertexOutput(
        view.view_projection * vec4f(world_position, 1.0),
        world_position,
        texture_position,
        SIDE_LIGHT[side] * CORNER_LIGHT[shade],
        layer,
    );
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    let color = textureSample(textures, texture_sampler, input.texture_position, input.layer);
    if color.a < 0.5 {
        discard;
    }
    let distance = distance(input.world_position.xz, view.camera.xz);
    let fade = smoothstep(0.7 * view.sky.w, view.sky.w, distance);
    return vec4f(mix(color.rgb * input.brightness, view.sky.rgb, fade), 1.0);
}
