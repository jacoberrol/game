// Uneven patches, a little wider than high.

fn patches_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let scale = vec2f(0.8, 1.5);
    // About this part of the noise is more than the limit.
    let limit = 0.5 + 0.7 * (0.5 - layer.amount);
    // Two layers must not have their patches at the same places.
    let at = place.p * scale + 40.0 * layer.number;

    var paint = below;
    let part = patches(limit, at, place.pixel * scale.y);
    paint.color = mix(paint.color, layer.color, part * layer.strength);
    return paint;
}
