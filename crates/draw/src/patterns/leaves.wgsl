// `a`: the middle. `b`: the top. `c`: the bottom.

struct LeafPaint {
    color: vec3f,
    ink: f32,
    // Which way it faces for the light, a little uneven.
    normal: vec3f,
}

// `facing` is away from the middle of the tree top.
fn leaves(input: VertexOutput, paint: u32, facing: vec3f, pixel: f32) -> LeafPaint {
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
    return LeafPaint(color, ink, normal);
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
