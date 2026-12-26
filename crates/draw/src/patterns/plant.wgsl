// `a`, `b`: the lower and upper part of the leaves. `c`: the heads.

// Only the leaves of the plant. Parts with a color of their own, such as heads and flowers, get
// it in `scene.wgsl`.
fn plant(input: VertexOutput) -> vec3f {
    return mix(color_of(input, 0), color_of(input, 1), step(0.5, input.place.w));
}
