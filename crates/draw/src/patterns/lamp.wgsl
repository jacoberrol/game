// `a`: the frame. `b`: the light. `c`: the light at the edges.

fn lamp(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let side = place.side;
    let face = place.face;
    let p = place.p;
    let pixel = place.pixel;

    var paint = painted(a);
    paint.seam_ink = 0.9;
    paint.color = a * (1.0 + 1.2 * wash(p * 1.5, pixel * 1.5));
    if side == UP || side == DOWN {
        // A lid with a ring to carry it by.
        let radius = length(face - 0.5);
        paint.color = mix(paint.color, a * 1.5, 1.0 - soft_step(0.36, radius, 0.01 + 0.7 * pixel));
        paint.ink = max(pen_line(radius - 0.36, p, 0.009, pixel), pen_line(radius - 0.17, p, 0.011, pixel)) * 0.8;
        paint.ink = max(paint.ink, pen_line(radius - 0.10, p, 0.009, pixel) * 0.8);
    } else {
        // Four panes with round corners, and a flame behind them.
        let half_size = vec2f(0.155, 0.165);
        let center = vec2f(0.5) + sign(face - 0.5) * vec2f(0.185, 0.195);
        let beyond = abs(face - center) - half_size + 0.05;
        let pane = 0.05 - length(max(beyond, vec2f())) - min(max(beyond.x, beyond.y), 0.0);
        // Far away, the bars between them are too fine. They fade into one dimmer pane.
        let far = smoothstep(0.03, 0.055, pixel);
        let from_edge = 0.34 - max(abs(face.x - 0.5), abs(face.y - 0.5));
        let soft_edge = 0.004 + 0.7 * pixel;
        let inside = mix(soft_step(0.0, pane, soft_edge), 0.82 * soft_step(0.0, from_edge, soft_edge), far);
        let from_flame = length((face - vec2f(0.5, 0.42)) * vec2f(1.0, 0.8))
            + 0.05 * (noise(p * 5.0) - 0.5);
        let soft = 0.02 + pixel;
        var glow = mix(c, b, 1.0 - soft_step(0.34, from_flame, soft));
        glow = mix(glow, mix(b, vec3f(1.0), 0.55), 1.0 - soft_step(0.18, from_flame, soft));
        paint.color = mix(paint.color, glow * (1.0 + 0.6 * wash(p * 1.8, pixel * 1.8)), inside);
        paint.shine = inside;
        paint.ink = pen_line(pane, p, 0.009, pixel) * 0.85;
    }
    return paint;
}
