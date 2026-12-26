// `a`: the block. `b`: light patches. `c`: dark patches.

fn rock(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let p = place.p;
    let pixel = place.pixel;

    var paint = painted(a);
    paint.color = mix(a, b, patches(0.5, p * vec2f(0.8, 1.5), pixel * 1.5));
    paint.color = mix(paint.color, c, patches(0.68, p * vec2f(1.2, 2.2) + 40.0, pixel * 2.2) * 0.5);
    paint.color *= 1.0 + wash(p * 0.8, pixel * 0.8);
    // Cracks.
    let crack = noise(p * vec2f(1.1, 1.9) + 14.0) - 0.5;
    paint.ink = pen(crack * 0.45, p + 9.0, 0.011, pixel)
        * smoothstep(0.52, 0.60, noise(p * 0.9 + 33.0));
    return paint;
}
