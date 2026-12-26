// `a`: the block. `b`: light patches. `c`: dark dots.

fn plain(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let face = place.face;
    let p = place.p;
    let pixel = place.pixel;

    var paint = painted(a);
    paint.color = mix(a, b, patches(0.5, p * 1.1, pixel * 1.1)) * (1.0 + wash(p, pixel));
    // One dot in the middle of each block, so that it shows at any place.
    let dot = 0.11 - length(face - 0.5);
    paint.color = mix(paint.color, c, smoothstep(-pixel, pixel, dot));
    return paint;
}
