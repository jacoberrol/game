// `a`, `b`: two colors of bricks. `c`: a few of them.

fn brick(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let p = place.p;
    let q = place.q;
    let pixel = place.pixel;

    var paint = painted(a);
    paint.seam_ink = 0.75;
    let brick = piece(q, vec2f(1.0, 0.5), pixel);
    let tint = 1.0 + 0.12 * (hash3(place.block) - 0.5);
    paint.color = mix(a, b, brick.y) * tint * (1.0 + 1.2 * wash(p * 1.2 + brick.y * 9.0, pixel * 1.2));
    paint.color = mix(paint.color, c * 1.15, step(0.86, brick.y) * 0.45);
    paint.ink = smoothstep(0.028 + pixel, 0.018, brick.x)
        * mix(0.35, 0.9, smoothstep(0.25, 0.4, noise(p * 1.9)));
    return paint;
}
