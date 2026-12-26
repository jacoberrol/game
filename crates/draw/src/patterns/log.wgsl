// `a`, `b`: two colors of bark. `c`: the wood at the ends.

// Along a branch, whose bark goes with it. `around` is from 0 to 1.
fn branch(input: VertexOutput, pixel: f32) -> Paint {
    var place: Place;
    place.a = color_of(input, 0);
    place.b = color_of(input, 1);
    place.p = vec2f(input.place.x * 1.5, dot(input.world, vec3f(0.8, 0.5, 0.8)));
    place.pixel = pixel;
    return log(place);
}

fn log(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let side = place.side;
    let face = place.face;
    let p = place.p;
    let pixel = place.pixel;

    var paint = painted(a);
    paint.seam_ink = 0.25;
    if side == UP || side == DOWN {
        let radius = length(face - 0.5) + 0.03 * (noise(p * 5.0) - 0.5);
        paint.color = mix(c, a, soft_step(0.41, radius, 0.01 + 0.7 * pixel));
        for (var i = 1.0; i < 4.0; i += 1.0) {
            paint.ink = max(paint.ink, pen(radius - i * 0.11, p * 2.0, 0.009, pixel) * 0.7);
        }
    } else {
        let bark = vec2f(p.x * 4.0 + 0.9 * noise(p * vec2f(1.6, 0.8)), p.y * 0.5);
        paint.color = mix(a, b, patches(0.52, bark, pixel * 4.0));
        paint.color *= 1.0 + wash(p * vec2f(2.0, 0.6), pixel * 2.0);
        let line = floor(bark.x * 0.9);
        let across = (fract(bark.x * 0.9) - 0.5) * 0.28;
        paint.ink = pen(across, vec2f(line * 7.3, p.y * 0.8), 0.010, pixel) * 0.75
            * smoothstep(0.42, 0.52, noise(vec2f(line * 3.1, p.y * 1.1)));
    }
    return paint;
}
