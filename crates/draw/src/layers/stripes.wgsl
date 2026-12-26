// Broad upright stripes of cloth, with folds that hang down.

fn stripes_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let p = place.p;
    let pixel = place.pixel;

    var paint = below;
    paint.seam_ink = 0.35;
    paint.wash = vec3f(1.7, 0.8, 0.0);
    // They bend a little.
    let bend = 0.05 * (noise(p * vec2f(1.3, 2.1) + 21.0) - 0.5);
    let stripe = abs(fract(p.x * 2.0 + 2.0 * bend) - 0.5) * 0.5;
    let between = soft_step(0.125, stripe, 0.004 + 1.1 * pixel);
    paint.color = mix(layer.color, paint.color, between);
    let fold = noise_at(vec2f(p.x * 5.0 + 0.8 * noise(p * 0.9), p.y * 0.45), pixel * 5.0);
    paint.color *= 1.0 - 0.14 * soft_step(0.62, fold, 0.06 + pixel * 5.0);
    paint.ink = max(paint.ink, pen((fold - 0.62) * 0.12, p + 5.0, 0.005, pixel) * 0.35);
    return paint;
}
