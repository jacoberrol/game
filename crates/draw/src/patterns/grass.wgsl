// `a`, `b`: two greens on top that hang over the soil. `c`: the soil.

fn grass(place: Place) -> Paint {
    let a = place.a;
    let b = place.b;
    let c = place.c;
    let side = place.side;
    let face = place.face;
    let p = place.p;
    let pixel = place.pixel;
    let near = place.near;

    var paint = painted(a);
    // Only just enough to tell blocks apart up close.
    let away = distance(place.world, view.camera.xyz);
    paint.seam_ink = 0.07 * (1.0 - smoothstep(5.0, 15.0, away));
    let xz = place.world.xz;
    let broad = noise(xz * 0.22) * 0.65 + noise(xz * 0.6 + 4.0) * 0.35;
    var green = mix(a, b, soft_step(0.5, broad, 0.05 + 0.3 * pixel));
    let dark = patches(0.66, xz * 0.3 + 60.0, pixel * 0.3) * 0.6;
    green = mix(green, a * vec3f(0.80, 0.90, 0.82), dark) * (1.0 + 0.5 * wash(xz * 0.5, pixel * 0.5));
    if side == UP {
        paint.color = green;
        // Short strokes in groups of three.
        let cell = floor(xz * 1.4);
        let random = hash22(cell + 2.0);
        if random.x < 0.34 {
            let at = fract(xz * 1.4) - vec2f(0.3 + 0.4 * random.y, 0.5);
            for (var i = -1.0; i <= 1.0; i += 1.0) {
                let across = abs(at.x - i * (0.10 - 0.25 * at.y));
                let end = 0.115 - 0.03 * abs(i);
                let stroke = smoothstep(0.016 + pixel * 1.4, 0.012, across)
                    * smoothstep(end + 0.015, end - 0.015, abs(at.y));
                paint.ink = max(paint.ink, stroke * 0.55);
            }
        }
    } else if side == DOWN {
        paint.color = c;
    } else {
        // Grass that hangs over the soil. Its edge comes from the place in the world, so
        // that it runs on around corners.
        let along = xz + 7.3 * place.block.y;
        let wave = noise_at(along * 0.8, pixel * 0.8) * 0.25
            + noise_at(along * 2.3 + 20.0, pixel * 2.3) * 0.5
            + noise_at(along * 4.3 + 40.0, pixel * 4.3) * 0.25;
        let hang = 0.33 + 0.18 * (wave - 0.5) + tufts(xz, place.block.y, pixel);
        let down = 1.0 - face.y;
        let dark = patches(0.58, p * vec2f(1.2, 3.0), pixel * 3.0);
        let soil = mix(c, c * 0.82, dark) * (1.0 + wash(p, pixel));
        let under = down - hang;
        let soft = clamp(0.7 * fwidth(under), 0.006, 0.2);
        let shade = 0.22 * smoothstep(0.09, 0.0, under) * near;
        paint.color = mix(green, soil * (1.0 - shade), soft_step(0.0, under, soft));
        paint.ink = pen_line(under, along, 0.010, max(pixel, soft)) * 0.4;
    }
    return paint;
}

// How far tufts of grass hang below the edge of the grass at a height, in blocks. Each is a few
// round blades next to each other, with only the plain edge between tufts.
fn tufts(xz: vec2f, height: f32, pixel: f32) -> f32 {
    // Goes on along walls in both directions, so that tufts run on around corners. The noise
    // makes some blades wider. Unequal parts, or zigzag walls would repeat.
    let along = xz.x + 0.87 * xz.y + 0.08 * noise(xz * 3.5 + 80.0) + 7.3 * height;
    // At most one tuft in each stretch of the wall.
    let stretch = 1.5;
    let number = floor(along / stretch);
    let random = hash22(vec2f(number, height));
    if random.x > 0.9 {
        return 0.0;
    }
    let more = hash22(vec2f(number, height + 0.5));
    let width = mix(0.19, 0.27, more.x);
    let count = 2.0 + floor(more.y * 2.99);
    let start = random.y * (stretch - count * width);
    let at = (along - number * stretch - start) / width;
    if at < 0.0 || at > count {
        return 0.0;
    }
    // Blades start from a low swell, so that the gaps between them stay shallow.
    let swell = smoothstep(0.0, 0.8, at) * smoothstep(0.0, 0.8, count - at);
    let long = mix(0.035, 0.068, hash2(vec2f(floor(at), number + 0.5)));
    let wave = 0.5 - 0.5 * cos(at * 6.2832);
    // Too fine to draw from far away.
    let near = 1.0 - smoothstep(0.03, 0.10, pixel);
    // Wider at the bottom than the gaps are at the top.
    return (0.012 * swell + long * wave * (1.4 - 0.4 * wave)) * near;
}
