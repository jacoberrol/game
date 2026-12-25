// Draws the sky behind everything else.

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) screen: vec2f,
}

// One triangle that covers the screen, as far away as possible.
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> VertexOutput {
    let screen = vec2f(f32(index & 1) * 4.0 - 1.0, f32(index >> 1) * 4.0 - 1.0);
    return VertexOutput(vec4f(screen, 1.0, 1.0), screen);
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4f {
    let far = view.inverse * vec4f(input.screen, 1.0, 1.0);
    return vec4f(sky(normalize(far.xyz / far.w)), 1.0);
}
