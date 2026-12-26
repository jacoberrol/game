// A few thin lines.

fn cracks_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let p = place.p;

    var paint = below;
    let crack = noise(p * vec2f(1.1, 1.9) + 14.0) - 0.5;
    let ink = pen(crack * 0.45, p + 9.0, 0.011, place.pixel)
        * smoothstep(0.52, 0.60, noise(p * 0.9 + 33.0));
    paint.ink = max(paint.ink, ink);
    return paint;
}
