// `a`, `b`: two colors of boards. `c`: only a tint of the outline.

fn planks(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let p = place.p;
    let q = place.q;
    let pixel = place.pixel;

    var paint = painted(a);
    paint.seam_ink = 0.75;
    let board = piece(q, vec2f(2.0, 1.0 / 3.0), pixel);
    let tint = 1.0 + 0.10 * (hash3(place.block) - 0.5);
    paint.color = mix(a, b, board.y) * tint * (1.0 + wash(p * vec2f(0.7, 2.0), pixel * 2.0));
    let gap = min(fract(q.y * 3.0), 1.0 - fract(q.y * 3.0)) / 3.0;
    paint.ink = max(pen(gap, p, 0.011, pixel), smoothstep(0.014 + pixel, 0.008, board.x) * 0.8);
    let grain = noise(vec2f(p.x * 1.2 + board.y * 30.0, p.y * 14.0)) - 0.62;
    paint.ink = max(paint.ink, pen(grain * 0.09, p * vec2f(1.0, 9.0), 0.005, pixel * 0.5) * 0.35);
    return paint;
}
