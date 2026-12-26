// Stitches next to the outer edges.

fn stitches_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let p = place.p;
    let pixel = place.pixel;

    var paint = below;
    let to_hem = place.to_edges + 9.0 * (1.0 - place.open);
    let hem = min(min(to_hem.x, to_hem.y), min(to_hem.z, to_hem.w));
    let is_first = min(to_hem.x, to_hem.y) < min(to_hem.z, to_hem.w);
    let along = select(p.x, p.y, is_first != place.swapped);
    let stitch = smoothstep(0.30 + pixel * 6.0, 0.22, abs(fract(along * 8.0) - 0.5));
    let thread = smoothstep(0.013 + pixel, 0.008, abs(hem - 0.13)) * stitch;
    paint.color = mix(paint.color, layer.color, thread * place.near);
    return paint;
}
