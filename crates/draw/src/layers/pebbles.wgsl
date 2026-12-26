// Small round stones.

fn pebbles_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let p = place.p;
    let pixel = place.pixel;

    var paint = below;
    let stone = spot(p * 1.7, 0.35, vec2f(0.10, 0.18));
    let part = smoothstep(0.0, 0.02 + pixel, stone) * place.near;
    paint.color = mix(paint.color, layer.color, part * layer.strength);
    paint.ink = max(paint.ink, pen(stone, p, 0.014, pixel * 1.7) * 0.7);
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
