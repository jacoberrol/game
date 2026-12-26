// `a`: the metal. `b`: its sheen and rivets. `c`: its dark parts.

fn plates(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let face = place.face;
    let p = place.p;
    let q = place.q;
    let pixel = place.pixel;
    let near = place.near;

    var paint = painted(a);
    paint.seam_ink = 0.9;
    // Each plate a little lighter or darker, with broad soft patches of sheen.
    let tint = 1.0 + 0.10 * (hash3(place.block) - 0.5);
    let sheen = noise_at(vec2f(q.x + q.y, (q.y - q.x) * 0.35) * 0.9 + 17.0, pixel);
    paint.color = mix(a, b, 0.45 * soft_step(0.58, sheen, 0.03 + pixel));
    paint.color = mix(paint.color, c, 0.35 * soft_step(0.66, 1.0 - sheen, 0.03 + pixel));
    paint.color *= tint * (1.0 + wash(p * 1.1, pixel * 1.1));
    // A rivet in each corner and halfway between them.
    let from_corner = 0.5 - abs(face - 0.5);
    let rivet = min(
        length(from_corner - 0.11),
        min(length(from_corner - vec2f(0.11, 0.5)), length(from_corner - vec2f(0.5, 0.11))),
    );
    paint.color = mix(paint.color, b, smoothstep(0.042 + pixel, 0.037, rivet) * near);
    paint.ink = smoothstep(0.009 + pixel, 0.005, abs(rivet - 0.042)) * 0.8;
    return paint;
}
