// Long boards with their grain, each with more or less of the color.

fn boards_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let p = place.p;
    let q = place.q;
    let pixel = place.pixel;

    var paint = below;
    paint.seam_ink = 0.75;
    paint.wash = vec3f(0.7, 2.0, 0.0);
    let board = piece(q, vec2f(2.0, 1.0 / 3.0), pixel);
    let tint = 1.0 + 0.10 * (hash3(place.block) - 0.5);
    paint.color = mix(paint.color, layer.color, board.y) * tint;
    let gap = min(fract(q.y * 3.0), 1.0 - fract(q.y * 3.0)) / 3.0;
    let gaps = max(pen(gap, p, 0.011, pixel), smoothstep(0.014 + pixel, 0.008, board.x) * 0.8);
    let lines = noise(vec2f(p.x * 1.2 + board.y * 30.0, p.y * 14.0)) - 0.62;
    let grain = pen(lines * 0.09, p * vec2f(1.0, 9.0), 0.005, pixel * 0.5) * 0.35;
    paint.ink = max(paint.ink, max(gaps, grain));
    return paint;
}
