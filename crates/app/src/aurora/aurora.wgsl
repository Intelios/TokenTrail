// The page, with the colour behind it screened on: up to three palettes (one,
// and any fading out under it) of three soft spots, two lobes each, drifting
// and turning about the middle of the window.
//
// Every speed is a whole number of turns per loop, so the loop has no seam.

struct Layer {
    // How far it has faded in, and whether its spots turn together.
    head: vec4<f32>,
    // Colour (sRGB) and weight.
    spots: array<vec4<f32>, 3>,
    // From the middle, as a part of the window.
    homes: array<vec4<f32>, 3>,
}

struct Scene {
    size: vec2<f32>,
    phase: f32,
    // 1 where the window blends in sRGB, 0 where it blends in linear light.
    encoded: f32,
    layers: array<Layer, 3>,
}

@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var page: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

fn lobe(p: vec2<f32>, at: vec2<f32>, size: f32) -> f32 {
    let d = p - at;
    return exp(-dot(d, d) / (size * size));
}

fn linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn colour(middle: vec2<f32>, aspect: f32, t: f32, l: u32) -> vec3<f32> {
    let turn = scene.layers[l].head.y;
    // Turn about the middle, the middle further than the edges, and back.
    var p = middle;
    let a = -turn * (9.0 * t + 0.9 * exp(-length(p) * 1.6) * sin(26.0 * t));
    p = vec2<f32>(cos(a) * p.x - sin(a) * p.y, sin(a) * p.x + cos(a) * p.y);
    // Bend the spots out of round.
    p += 0.09 * vec2<f32>(sin(p.y * 4.0 + 45.0 * t), cos(p.x * 3.6 - 38.0 * t));

    var c = vec3<f32>(0.0);
    for (var i = 0u; i < 3u; i++) {
        let spot = scene.layers[l].spots[i];
        let home = scene.layers[l].homes[i].xy * vec2<f32>(aspect, 1.0);
        let k = f32(i);
        // A third of the way round from each other, so they never pile up
        // into grey, each straying a little ahead, behind, in and out.
        let round = 8.0 * t + 2.0943951 * k + 0.45 * sin((31.0 + 5.0 * k) * t + 1.7 * k);
        let reach = mix(0.17, 0.33, turn) + 0.07 * sin((37.0 - 6.0 * k) * t + 2.3 * k);
        let breath = 1.0 + 0.12 * sin((43.0 - 5.0 * k) * t + k);
        // Its tail follows further out.
        let head = home + reach * vec2<f32>(1.25 * cos(round), sin(round));
        let tail = home + 1.45 * reach * vec2<f32>(1.25 * cos(round - 0.75), sin(round - 0.75));
        let light = lobe(p, head, 0.36 * breath) + 0.55 * lobe(p, tail, 0.26);
        c += spot.rgb * spot.a * light;
    }
    return c;
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let under = textureLoad(page, vec2<i32>(at.xy), 0);
    let uv = at.xy / scene.size - 0.5;
    let aspect = scene.size.x / scene.size.y;

    var c = vec3<f32>(0.0);
    for (var l = 0u; l < 3u; l++) {
        let shown = scene.layers[l].head.x;
        if (shown > 0.0) {
            c += shown * colour(uv * vec2<f32>(aspect, 1.0), aspect, scene.phase, l);
        }
    }
    // Down to black at the window's edges.
    let e = abs(uv) * 2.0;
    c *= (1.0 - smoothstep(0.45, 1.0, e.x)) * (1.0 - smoothstep(0.45, 1.0, e.y));
    // Without this a slow gradient on black shows its steps crawling.
    let noise = fract(52.9829189 * fract(dot(floor(at.xy), vec2<f32>(0.06711056, 0.00583715))));
    c = clamp(c + (noise - 0.5) / 255.0, vec3<f32>(0.0), vec3<f32>(1.0));
    if (scene.encoded < 0.5) {
        c = linear(c);
    }
    return vec4<f32>(under.rgb + c * (1.0 - under.rgb), under.a);
}
