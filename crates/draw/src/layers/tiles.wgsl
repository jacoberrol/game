// Rows of round tiles, each with more or less of the color. A few are darker.

fn tiles_layer(layer: Layer, place: Place, below: Paint) -> Paint {
    let q = place.q;
    let open = place.open;
    let pixel = place.pixel;
    let near = place.near;

    var paint = below;
    paint.seam_ink = 0.3;
    var at = q;
    var tint = 1.0 + 0.10 * (hash3(place.block) - 0.5);
    if place.is_slope {
        // One plane, where the blocks hardly show.
        tint = 1.0;
        paint.seam_ink = 0.1;
    } else if place.side == UP {
        // Tiles on top point to the edge where the roof goes down.
        if open.w > 0.0 {
            at = vec2f(q.y, -q.x);
        } else if open.z > 0.0 {
            at = vec2f(q.y, q.x);
        } else if open.x > 0.0 {
            at = q;
        } else {
            at = vec2f(q.x, -q.y);
        }
    }
    let tile = scale(at, vec2f(1.0 / 3.0, 1.0 / 3.0), pixel);
    paint.wash = vec3f(1.6, 1.6, tile.y * 9.0);
    paint.color = mix(paint.color, layer.color, smoothstep(0.25, 0.75, tile.y)) * tint;
    paint.color = mix(paint.color, below.color * 0.61, step(0.84, tile.y) * 0.55);
    // Shade from the row above, and light at the round end.
    paint.color *= 1.0 - 0.26 * smoothstep(0.17, 0.30, tile.z) * near;
    paint.color = mix(paint.color, layer.color * 1.12, smoothstep(0.075, 0.03, tile.x) * 0.45 * near);
    let edges = smoothstep(0.019 + pixel, 0.011, tile.x)
        * mix(0.6, 0.95, smoothstep(0.25, 0.4, noise(place.p * 1.9)));
    paint.ink = max(paint.ink, edges);
    return paint;
}

// Tiles with round lower ends that lie over the row below. Returns the distance to the edge of
// the tile, a random number for it, and how far up from its lower end this is.
fn scale(p: vec2f, size: vec2f, pixel: f32) -> vec3f {
    var row = floor(p.y / size.y);
    var up = p.y - row * size.y;
    var x = p.x / size.x + row * 0.5;
    var across = (fract(x) - 0.5) * size.x;
    // How high the round end is here.
    let end = 0.42 * size.y * (1.0 - sqrt(max(1.0 - pow(2.0 * across / size.x, 2.0), 0.0)));
    var edge = abs(up - end);
    if up < end {
        // Between two round ends, the row below shows.
        row -= 1.0;
        x = p.x / size.x + row * 0.5;
        up += size.y;
    } else {
        edge = min(edge, 0.5 * size.x - abs(across));
    }
    let random = mix(hash2(vec2f(floor(x), row) + 5.7), 0.5, smoothstep(0.1, 0.4, pixel));
    return vec3f(edge, random, up);
}
