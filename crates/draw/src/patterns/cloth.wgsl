// `a`, `b`: two colors of stripes. `c`: the stitches along the outer edges.

fn cloth(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let p = place.p;
    let to_edges = place.to_edges;
    let swapped = place.swapped;
    let pixel = place.pixel;
    let near = place.near;

    var paint = painted(a);
    paint.seam_ink = 0.35;
    // Broad stripes that bend a little, as if the cloth had folds.
    let bend = 0.05 * (noise(p * vec2f(1.3, 2.1) + 21.0) - 0.5);
    let stripe = abs(fract(p.x * 2.0 + 2.0 * bend) - 0.5) * 0.5;
    let blue = soft_step(0.125, stripe, 0.004 + 1.1 * pixel);
    paint.color = mix(b, a, blue) * (1.0 + 1.3 * wash(p * vec2f(1.7, 0.8), pixel * 1.7));
    // Folds that hang down.
    let fold = noise_at(vec2f(p.x * 5.0 + 0.8 * noise(p * 0.9), p.y * 0.45), pixel * 5.0);
    paint.color *= 1.0 - 0.14 * soft_step(0.62, fold, 0.06 + pixel * 5.0);
    paint.ink = pen((fold - 0.62) * 0.12, p + 5.0, 0.005, pixel) * 0.35;
    // Stitches next to the outer edges.
    let to_hem = to_edges + 9.0 * (1.0 - place.open);
    let hem = min(min(to_hem.x, to_hem.y), min(to_hem.z, to_hem.w));
    let along = select(p.x, p.y, min(to_hem.x, to_hem.y) < min(to_hem.z, to_hem.w) != swapped);
    let stitch = smoothstep(0.30 + pixel * 6.0, 0.22, abs(fract(along * 8.0) - 0.5));
    let thread = smoothstep(0.013 + pixel, 0.008, abs(hem - 0.13)) * stitch;
    paint.color = mix(paint.color, c, thread * near);
    return paint;
}
