// The page, with the colour behind it screened on: up to three palettes (one,
// and any fading out under it) of three soft spots, two lobes each, drifting
// and turning about the middle of the window.
//
// Frame-constant spot positions, lobe widths, weighted colours and trig phases
// are precomputed once per frame on the CPU (pass.rs::scene) so the fragment
// shader evaluates only pixel-dependent warp and Gaussian falloff.

struct Layer {
    // x: eased opacity (> 0 when active), y: 1 if turning else 0,
    // z: -turn * 9 * t, w: -turn * 0.9 * sin(26 * t).
    head: vec4<f32>,
    // rgb: shown * spot.rgb * weight, w: -1 / (0.36 * breath)^2.
    spots: array<vec4<f32>, 3>,
    // xy: head position (aspect-scaled), zw: tail position (aspect-scaled).
    lobes: array<vec4<f32>, 3>,
}

struct Scene {
    inv_size: vec2<f32>,
    aspect: f32,
    // 1 where the window blends in sRGB, 0 where it blends in linear light.
    encoded: f32,
    // x: 45 * t, y: -38 * t.
    warp: vec2<f32>,
    _pad: vec2<f32>,
    layers: array<Layer, 3>,
}

@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var page: texture_2d<f32>;

const NEG_INV_TAIL_R2: f32 = -14.7928994; // -1.0 / (0.26 * 0.26)

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

fn linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn colour(middle: vec2<f32>, l: u32) -> vec3<f32> {
    let h = scene.layers[l].head;
    var p = middle;
    // Turn about the middle, the middle further than the edges, and back.
    if (h.y > 0.5) {
        let a = h.z + h.w * exp(-length(p) * 1.6);
        let ca = cos(a);
        let sa = sin(a);
        p = vec2<f32>(ca * p.x - sa * p.y, sa * p.x + ca * p.y);
    }
    // Bend the spots out of round.
    p += 0.09 * vec2<f32>(sin(p.y * 4.0 + scene.warp.x), cos(p.x * 3.6 + scene.warp.y));

    var c = vec3<f32>(0.0);
    for (var i = 0u; i < 3u; i++) {
        let spot = scene.layers[l].spots[i];
        let lobes = scene.layers[l].lobes[i];
        let d0 = p - lobes.xy;
        let d1 = p - lobes.zw;
        let light = exp(dot(d0, d0) * spot.w) + 0.55 * exp(dot(d1, d1) * NEG_INV_TAIL_R2);
        c += spot.rgb * light;
    }
    return c;
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let under = textureLoad(page, vec2<i32>(at.xy), 0);
    let uv = at.xy * scene.inv_size - 0.5;
    let middle = vec2<f32>(uv.x * scene.aspect, uv.y);

    var c = vec3<f32>(0.0);
    for (var l = 0u; l < 3u; l++) {
        if (scene.layers[l].head.x > 0.0) {
            c += colour(middle, l);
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
