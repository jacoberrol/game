// `a`, `b`: two colors of boards. `c`: the lock.

// The side of a chest with the lock, by the number of `Facing` in the core.
const FRONT = array(SOUTH, 0u, 5u, 3u);

fn chest(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let side = place.side;
    let face = place.face;
    let p = place.p;
    let to_edges = place.to_edges;
    let pixel = place.pixel;
    let near = place.near;

    var paint = painted(a);
    paint.seam_ink = 0.9;
    let edge = min(min(to_edges.x, to_edges.y), min(to_edges.z, to_edges.w));
    // Boards, darker ones around them, and a lid.
    let board = floor(face.y * 4.0);
    let random = mix(hash2(vec2f(board, hash3(place.block) * 50.0) + 0.5), 0.5, smoothstep(0.1, 0.4, pixel));
    paint.color = mix(a, b, random) * (1.0 + wash(p * vec2f(0.8, 2.2), pixel * 2.2));
    let gap = min(fract(face.y * 4.0), 1.0 - fract(face.y * 4.0)) / 4.0;
    paint.ink = pen(gap, p, 0.009, pixel) * 0.8;
    let grain = noise(vec2f(p.x * 1.4 + random * 30.0, p.y * 15.0)) - 0.62;
    paint.ink = max(paint.ink, pen(grain * 0.09, p * vec2f(1.0, 9.0), 0.005, pixel * 0.5) * 0.3);
    let frame = 1.0 - soft_step(0.13, edge, 0.004 + 0.7 * pixel);
    paint.color = mix(paint.color, a * vec3f(0.66, 0.60, 0.58) * (1.0 + wash(p * 1.7 + 5.0, pixel * 1.7)), frame);
    paint.ink = max(paint.ink * (1.0 - frame), pen_line(edge - 0.13, p, 0.009, pixel) * 0.85);
    if side != UP && side != DOWN {
        let lid = face.y - 0.64;
        paint.ink = max(paint.ink, pen_line(lid, p, 0.015, pixel));
        paint.color *= 1.0 - 0.25 * smoothstep(-0.07, 0.0, lid) * step(lid, 0.0) * near;
    }
    if side == FRONT[(place.packed >> 26) & 3] {
        let from_lock = abs(face - vec2f(0.5, 0.60)) - vec2f(0.075, 0.095);
        let lock = 0.03 - length(max(from_lock, vec2f())) - min(max(from_lock.x, from_lock.y), 0.0);
        let on_lock = soft_step(0.0, lock, 0.004 + 0.7 * pixel);
        paint.color = mix(paint.color, c * (1.0 + wash(p * 2.0, pixel * 2.0)), on_lock);
        paint.ink = max(paint.ink * (1.0 - on_lock), pen_line(lock, p, 0.010, pixel) * 0.9);
        let hole = min(length(face - vec2f(0.5, 0.62)) - 0.022,
            max(abs(face.x - 0.5) - 0.010, abs(face.y - 0.585) - 0.03));
        paint.ink = max(paint.ink, smoothstep(pixel, -0.004, hole));
    }
    return paint;
}
