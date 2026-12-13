// Camera image plane: an unlit, textured quad drawn before the scene. It uses the
// imagePlane node's Maya attributes (fit, maintainRatio, displayMode, alphaGain).
struct Frame {
    view_proj: mat4x4<f32>,
};

struct Draw {
    model: mat4x4<f32>,
    normal: mat4x4<f32>,
    mvp: mat4x4<f32>,
    tint: vec4<f32>,
    params: vec4<f32>,  // x display mode, y fit, z alpha gain
    params2: vec4<f32>, // x image aspect, y plane aspect, z maintain ratio
    shadow: vec4<f32>,
    spec: vec4<f32>,
    sheen: vec4<f32>,
    trans: vec4<f32>,
    image: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> draw: Draw;
@group(2) @binding(0) var image_tex: texture_2d<f32>;
@group(2) @binding(1) var image_samp: sampler;

struct ImageIn {
    @location(0) pos: vec3<f32>,
    @location(3) uv: vec2<f32>,
};

struct ImageOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_image(v: ImageIn) -> ImageOut {
    var o: ImageOut;
    o.clip = frame.view_proj * draw.model * vec4(v.pos, 1.0);
    o.uv = v.uv;
    return o;
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.299, 0.587, 0.114));
}

@fragment
fn fs_image(i: ImageOut) -> @location(0) vec4<f32> {
    let mode = i32(draw.params.x + 0.5);
    if (mode == 0) {
        discard;
    }
    // Outline mode: a rectangle with an X, Maya-style, in white.
    if (mode == 1) {
        let edge = min(min(i.uv.x, 1.0 - i.uv.x), min(i.uv.y, 1.0 - i.uv.y));
        let diag = abs(i.uv.y - i.uv.x);
        let diag2 = abs(i.uv.y - (1.0 - i.uv.x));
        if (edge < 0.004 || diag < 0.004 || diag2 < 0.004) {
            return vec4(1.0, 1.0, 1.0, 1.0);
        }
        discard;
    }

    var uv = i.uv;
    // Take the gradients of the raw varying before the non-uniform letterbox
    // discard. On Vulkan the LOD derived from the transformed UV collapses to
    // the coarsest mip along the quad's shared triangle edge, drawing a seam.
    let uv_dx = dpdx(i.uv);
    let uv_dy = dpdy(i.uv);
    var uv_scale = vec2(draw.image.z, draw.image.w);
    if (draw.params2.z > 0.5) {
        // Image/plane aspect. `wf`/`hf` are the image's size as a fraction of the plane.
        let ratio = draw.params2.x / max(draw.params2.y, 1e-6);
        let fit = i32(draw.params.y + 0.5);
        var wf = 1.0;
        var hf = 1.0;
        if (fit == 0) { // Fill: cover the plane, crop the excess
            wf = max(1.0, ratio);
            hf = wf / max(ratio, 1e-6);
        } else if (fit == 1) { // Best: fit inside the plane
            wf = min(1.0, ratio);
            hf = wf / max(ratio, 1e-6);
        } else if (fit == 2) { // Horizontal: fill the width, crop/letterbox height
            wf = 1.0;
            hf = 1.0 / max(ratio, 1e-6);
        } else if (fit == 3) { // Vertical: fill the height
            hf = 1.0;
            wf = ratio;
        }
        uv = vec2((uv.x - 0.5) / max(wf, 1e-6) + 0.5, (uv.y - 0.5) / max(hf, 1e-6) + 0.5);
        uv_scale = vec2(draw.image.z / max(wf, 1e-6), draw.image.w / max(hf, 1e-6));
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
            discard;
        }
    }
    uv = vec2(draw.image.x + uv.x * draw.image.z, draw.image.y + uv.y * draw.image.w);
    let t = textureSampleGrad(image_tex, image_samp, uv, uv_dx * uv_scale, uv_dy * uv_scale);
    let gain = max(draw.params.z, 0.0);
    let c = max(t.rgb * draw.tint.rgb + draw.spec.rgb, vec3(0.0));
    if (mode == 2) { // RGB
        return vec4(c, 1.0);
    }
    if (mode == 3) { // RGBA
        return vec4(c, t.a * gain);
    }
    if (mode == 4) { // Luminance
        return vec4(vec3(luma(c)), 1.0);
    }
    // Alpha
    return vec4(vec3(t.a), 1.0);
}
