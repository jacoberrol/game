@group(0) @binding(0) var<uniform> view_projection: mat4x4f;

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) normal: vec3f,
    @location(1) color: vec3f,
}

@vertex
fn vertex(
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) color: vec3f,
) -> VertexOutput {
    return VertexOutput(view_projection * vec4f(position, 1.0), normal, color);
}

const TO_SUN = vec3f(0.2, 0.8, 0.55);
const AMBIENT = 0.25;

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    let sunlight = max(dot(normalize(input.normal), normalize(TO_SUN)), 0.0);
    return vec4f(input.color * (AMBIENT + (1.0 - AMBIENT) * sunlight), 1.0);
}
