// `a`: the glass. `b`: the glare and the frame. `c` is not used.

fn glass(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let q = place.q;
    let to_edges = place.to_edges;
    let pixel = place.pixel;
    let near = place.near;

    var paint = painted(a);
    let edge = min(min(to_edges.x, to_edges.y), min(to_edges.z, to_edges.w));
    let frame = 1.0 - smoothstep(0.085, 0.09 + pixel, edge);
    let streak = fract((q.x + q.y) * 0.8);
    let soft = 0.01 + pixel;
    let glare = soft_step(0.30, streak, soft) - soft_step(0.42, streak, soft)
        + soft_step(0.48, streak, soft) - soft_step(0.51, streak, soft);
    paint.color = mix(a, b, max(frame, glare));
    paint.ink = smoothstep(0.013 + pixel, 0.008, abs(edge - 0.088)) * 0.9;
    paint.alpha = max(max(0.30 + 0.35 * glare, frame), paint.ink * near);
    return paint;
}
