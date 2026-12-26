// A metal plate on each block, with rivets and a sheen in the color.

fn plates_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let q = place.q;
    let pixel = place.pixel;

    var paint = below;
    paint.seam_ink = 0.9;
    paint.wash = vec3f(1.1, 1.1, 0.0);
    // Each plate a little lighter or darker, with broad soft patches of sheen and shade.
    let tint = 1.0 + 0.10 * (hash3(place.block) - 0.5);
    let sheen = noise_at(vec2f(q.x + q.y, (q.y - q.x) * 0.35) * 0.9 + 17.0, pixel);
    paint.color = mix(paint.color, layer.color, 0.45 * soft_step(0.58, sheen, 0.03 + pixel)) * tint;
    paint.color *= 1.0 - 0.17 * soft_step(0.66, 1.0 - sheen, 0.03 + pixel);
    // A rivet in each corner and halfway between them.
    let from_corner = 0.5 - abs(place.face - 0.5);
    let rivet = min(
        length(from_corner - 0.11),
        min(length(from_corner - vec2f(0.11, 0.5)), length(from_corner - vec2f(0.5, 0.11))),
    );
    paint.color = mix(paint.color, layer.color, smoothstep(0.042 + pixel, 0.037, rivet) * place.near);
    paint.ink = max(paint.ink, smoothstep(0.009 + pixel, 0.005, abs(rivet - 0.042)) * 0.8);
    return paint;
}
