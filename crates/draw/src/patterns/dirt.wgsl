// `a`: the block. `b`: light patches. `c`: dark stones.

fn dirt(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let p = place.p;
    let pixel = place.pixel;
    let near = place.near;

    var paint = painted(a);
    paint.seam_ink = 0.3;
    paint.color = mix(a, b, patches(0.5, p * 1.3, pixel * 1.3)) * (1.0 + wash(p, pixel));
    let stone = spot(p * 1.7, 0.35, vec2f(0.10, 0.18));
    paint.color = mix(paint.color, c, smoothstep(0.0, 0.02 + pixel, stone) * 0.6 * near);
    paint.ink = pen(stone, p, 0.014, pixel * 1.7) * 0.7;
    return paint;
}

// Round spots, at most one in each square with a width of 1. Returns the distance inside the
// edge, which is negative outside.
fn spot(p: vec2f, chance: f32, size: vec2f) -> f32 {
    let cell = floor(p);
    if hash2(cell + 9.3) > chance {
        return -1.0;
    }
    let random = hash22(cell);
    let radius = mix(size.x, size.y, random.x);
    let center = radius + (1.0 - 2.0 * radius) * random;
    return radius - length((fract(p) - center) * vec2f(1.0, 1.25));
}
