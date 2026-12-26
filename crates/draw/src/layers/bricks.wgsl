// Bricks with dark joints, each with more or less of the color. A few are darker.

fn bricks_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let pixel = place.pixel;

    var paint = below;
    let brick = piece(place.q, vec2f(1.0, 0.5), pixel);
    paint.seam_ink = 0.75;
    paint.wash = vec3f(1.2, 1.2, brick.y * 9.0);
    let tint = 1.0 + 0.12 * (hash3(place.block) - 0.5);
    paint.color = mix(paint.color, layer.color, brick.y) * tint;
    paint.color = mix(paint.color, below.color * 0.58, step(0.86, brick.y) * 0.45);
    let joints = smoothstep(0.028 + pixel, 0.018, brick.x)
        * mix(0.35, 0.9, smoothstep(0.25, 0.4, noise(place.p * 1.9)));
    paint.ink = max(paint.ink, joints);
    return paint;
}
