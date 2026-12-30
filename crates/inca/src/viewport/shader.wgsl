// Inca viewport shaders: gradient background, shaded meshes, lines.

struct Light {
    pos: vec4<f32>,    // xyz position, w = type (0 ambient, 1 directional, 2 point, 3 spot, 4 area)
    dir: vec4<f32>,    // xyz direction the light points to
    color: vec4<f32>,  // rgb * intensity
    params: vec4<f32>, // x cos(outer), y cos(inner), z decay rate
    half_u: vec4<f32>, // area light half-width axis (xyz); zero for other types
    half_v: vec4<f32>, // area light half-height axis (xyz); zero for other types
};

struct Frame {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    cam_pos: vec4<f32>,  // w = 1 for ortho
    cam_dir: vec4<f32>,
    bg_top: vec4<f32>,
    bg_bottom: vec4<f32>,
    mode: vec4<f32>,     // x lighting (0 default, 1 all lights, 2 flat, 3 none), y light count, z xray, w backface culling
    post: vec4<f32>,     // x exposure (stops), y gamma
    render: vec4<f32>,   // x tone mapping (0 none, 1 ACES, 2 AgX, 3 Neutral, 4 Linear), y transparent bg, z pixels-per-point, w viewport studio flag
    sky: vec4<f32>,      // x sky present, y show background, z tan(fov_y/2), w aspect
    sky_col: vec4<f32>,  // sky dome colour (rgb), intensity (a)
    lights: array<Light, 32>,
    shadow_mats: array<mat4x4<f32>, 32>, // first face of each shadowing light
    shadow_info: array<vec4<f32>, 32>,   // x layer (-1 none), y type (1 ortho, 2 spot, 3 point), z radius
};

struct Draw {
    model: mat4x4<f32>,
    normal: mat4x4<f32>,
    mvp: mat4x4<f32>,    // view_proj * model, filled per viewport
    tint: vec4<f32>,     // rgb, a = mix amount
    params: vec4<f32>,   // x unlit, y alpha, z specular IOR, w specular intensity
    params2: vec4<f32>,  // x roughness, y dot half-size / cull backfaces, z cull wires/dots, w textured
    shadow: vec4<f32>,   // x receives shadows, y casts shadows, z coat, w coat roughness
    spec: vec4<f32>,     // rgb specular tint (JS specularColor), a metalness; lines: backface wire rgb, a enables it
    sheen: vec4<f32>,    // rgb sheenColor * sheen (three.js uniform), a sheen amount
    trans: vec4<f32>,    // x transmission, y thickness (local space)
    image: vec4<f32>,    // image planes: x/y = top-left UV, z/w = size
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> draw: Draw;

// ---------------------------------------------------------------- background
struct BgOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) t: f32,
    @location(1) ndc: vec2<f32>,
};

@vertex
fn vs_bg(@builtin(vertex_index) i: u32) -> BgOut {
    var p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    var o: BgOut;
    o.pos = vec4(p[i], 0.0, 1.0);
    o.t = p[i].y * 0.5 + 0.5;
    o.ndc = p[i];
    return o;
}

// The JS `proceduralSky` equirect (linear): zenith/horizon above, ground below. The
// equirect row maps to direction.y, so the colour only depends on that.
fn sky_color(s: f32) -> vec3<f32> {
    let zen = vec3(0.30, 0.48, 0.85);
    let hor = vec3(0.92, 0.95, 1.0);
    let gnd = vec3(0.32, 0.29, 0.26);
    let gh = vec3(0.55, 0.52, 0.48);
    if (s >= 0.0) {
        return mix(hor, zen, pow(s, 0.55));
    }
    return mix(gh, gnd, pow(-s, 0.35));
}

// three.js `equirectUv`: u from atan2(z, x), v from asin(y). The texture's row 0 is the
// nadir, matching the JS DataTexture (`v = 0` at the bottom).
fn equirect_uv(d: vec3<f32>) -> vec2<f32> {
    let u = atan2(d.z, d.x) * (1.0 / 6.28318530718) + 0.5;
    let v = asin(clamp(d.y, -1.0, 1.0)) * (1.0 / 3.14159265359) + 0.5;
    return vec2<f32>(u, v);
}

fn sky_radiance(d: vec3<f32>) -> vec3<f32> {
    if (frame.sky.x > 1.5) {
        // trilinear from the CPU-built mip chain (the JS linear-filters the base level only,
        // but the mips avoid shimmering on large HDRIs)
        return textureSample(sky_tex, sky_samp, equirect_uv(d)).rgb;
    }
    return sky_color(clamp(d.y, -1.0, 1.0));
}

// Normalised cosine-weighted environment average (the PMREM roughness-1 irradiance the JS
// `scene.environment` feeds to diffuse shading).
fn sky_irradiance(n: vec3<f32>) -> vec3<f32> {
    if (frame.sky.x > 1.5) {
        return textureSampleLevel(sky_irr, sky_samp, equirect_uv(n), 0.0).rgb;
    }
    return sky_color(clamp(n.y, -1.0, 1.0));
}

@fragment
fn fs_bg(i: BgOut) -> @location(0) vec4<f32> {
    // Render Settings > Transparent Background: leave the clear alpha at zero
    if (frame.render.y > 0.5) {
        return vec4(0.0);
    }
    if (frame.sky.x > 0.5 && frame.sky.y > 0.5) {
        var dir = frame.cam_dir.xyz;
        if (frame.cam_pos.w < 0.5) {
            let right = normalize(vec3(frame.view[0][0], frame.view[1][0], frame.view[2][0]));
            let up = normalize(vec3(frame.view[0][1], frame.view[1][1], frame.view[2][1]));
            dir = normalize(dir + right * i.ndc.x * frame.sky.z * frame.sky.w + up * i.ndc.y * frame.sky.z);
        }
        var c = sky_radiance(dir) * frame.sky_col.rgb;
        c = tone_map(max(c * exp2(frame.post.x), vec3(0.0)));
        c = pow(max(c, vec3(0.0)), vec3(1.0 / frame.post.y));
        return vec4(linear_to_srgb(c), 1.0);
    }
    return vec4(mix(frame.bg_bottom.rgb, frame.bg_top.rgb, clamp(i.t, 0.0, 1.0)), 1.0);
}

// ---------------------------------------------------------------- meshes
@group(2) @binding(0) var tex_array: texture_2d_array<f32>;
@group(2) @binding(1) var tex_samp: sampler;
@group(2) @binding(5) var bump_array: texture_2d_array<f32>;
// sky dome equirect (mip 0 = background, mips are unused for now), its diffuse irradiance,
// and a repeat-u/clamp-v linear sampler
@group(2) @binding(2) var sky_tex: texture_2d<f32>;
@group(2) @binding(3) var sky_irr: texture_2d<f32>;
@group(2) @binding(4) var sky_samp: sampler;
@group(3) @binding(0) var shadow_map: texture_depth_2d_array;
@group(3) @binding(1) var shadow_samp: sampler_comparison;
// resolved opaque colour (copy of the viewport target) for the transmission pass; it lives in
// the frame group because the device only supports four bind groups
@group(0) @binding(1) var transmission_tex: texture_2d<f32>;
@group(0) @binding(2) var transmission_samp: sampler;

const SHADOW_NEAR: f32 = 0.5;
const SHADOW_FAR: f32 = 500.0;
const SHADOW_BIAS: f32 = -0.0005;
const SHADOW_NORMAL_BIAS: f32 = 0.02;

struct MeshIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) uv: vec2<f32>,
    /// x = texture layer (-1 = none), y = scalar tint
    @location(4) tex: vec2<f32>,
    /// additive emissive colour (JS `emissive` / `incandescence`)
    @location(5) emission: vec3<f32>,
    /// x = roughness map, y = metalness map, z = emission map, w = alpha map (-1 = none)
    @location(6) aux: vec4<f32>,
    /// x = specular colour map, y = bump map (-1 = none); z/w = emissive/bump scale
    @location(7) extra: vec4<f32>,
    /// per-channel UVs: each texture has its own repeat/offset/rotation matrix
    @location(8) uv_rough: vec2<f32>,
    @location(9) uv_metal: vec2<f32>,
    @location(10) uv_emit: vec2<f32>,
    @location(11) uv_alpha: vec2<f32>,
    @location(12) uv_spec: vec2<f32>,
    @location(13) uv_bump: vec2<f32>,
    /// bitmask of maps connected from outAlpha (color, rough, metal, emission, alpha, spec, bump)
    @location(14) alpha_src: f32,
};
// 14 user inter-stage variables plus front_facing fit the OpenGL limit of 15.
struct MeshOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    /// xy = uv, zw = tex (x = texture layer, y = scalar tint)
    @location(3) uv_tex: vec4<f32>,
    @location(4) emission: vec3<f32>,
    @location(5) aux: vec4<f32>,
    @location(6) extra: vec4<f32>,
    @location(7) uv_rough: vec2<f32>,
    @location(8) uv_metal: vec2<f32>,
    @location(9) uv_emit: vec2<f32>,
    @location(10) uv_alpha: vec2<f32>,
    @location(11) uv_spec: vec2<f32>,
    @location(12) uv_bump: vec2<f32>,
    @location(13) @interpolate(flat) alpha_src: u32,
};

@vertex
fn vs_mesh(v: MeshIn) -> MeshOut {
    var o: MeshOut;
    let w = draw.model * vec4(v.pos, 1.0);
    o.world = w.xyz;
    o.clip = frame.view_proj * w;
    o.normal = (draw.normal * vec4(v.normal, 0.0)).xyz;
    o.color = v.color;
    o.uv_tex = vec4<f32>(v.uv, v.tex);
    o.emission = v.emission;
    o.aux = v.aux;
    o.extra = v.extra;
    o.uv_rough = v.uv_rough;
    o.uv_metal = v.uv_metal;
    o.uv_emit = v.uv_emit;
    o.uv_alpha = v.uv_alpha;
    o.uv_spec = v.uv_spec;
    o.uv_bump = v.uv_bump;
    o.alpha_src = u32(v.alpha_src);
    return o;
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3(0.0031308));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((max(c, vec3(0.0)) + 0.055) / 1.055, vec3(2.4));
    return select(hi, lo, c <= vec3(0.04045));
}

// outAlpha connections use the alpha channel; outColor connections use RGB.
fn map_vec3(texel: vec4<f32>, alpha: bool) -> vec3<f32> {
    return select(texel.rgb, texel.aaa, alpha);
}

fn map_scalar(texel: vec4<f32>, alpha: bool, fallback: f32) -> f32 {
    return select(fallback, texel.a, alpha);
}

// ---------------------------------------------------------------- tone mapping
// The five mappings exposed by Render Settings (three.js `ACESFilmicToneMapping`,
// `AgXToneMapping`, `NeutralToneMapping`, `LinearToneMapping`, `NoToneMapping`).
fn tone_aces(x: vec3<f32>) -> vec3<f32> {
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3(0.0), vec3(1.0));
}

fn tone_agx(c: vec3<f32>) -> vec3<f32> {
    // inset (columns as in the three.js mat3 constructor)
    var color = vec3<f32>(
        dot(c, vec3<f32>(0.856627153315983, 0.137318972929847, 0.11189821299995)),
        dot(c, vec3<f32>(0.0951212405381588, 0.761241990602591, 0.0767994186031903)),
        dot(c, vec3<f32>(0.0482516061458583, 0.101439036467562, 0.811302368396859)),
    );
    color = max(color, vec3(1e-10));
    color = log2(color);
    color = clamp((color + 12.47393) / (4.026069 + 12.47393), vec3(0.0), vec3(1.0));
    // AgXDefaultContrastApprox
    let x2 = color * color;
    let x4 = x2 * x2;
    color = 15.5 * x4 * x2 - 40.14 * x4 * color + 31.96 * x4 - 6.868 * x2 * color + 0.4298 * x2 + 0.1191 * color - 0.00232;
    // outset
    color = vec3<f32>(
        dot(color, vec3<f32>(1.1271005818144368, -0.11060664309660323, -0.016493938717834573)),
        dot(color, vec3<f32>(-0.1413297634984383, 1.157823702216272, -0.016493938717834257)),
        dot(color, vec3<f32>(-0.14132976349843826, -0.11060664309660294, 1.2519364065950405)),
    );
    return pow(max(color, vec3(0.0)), vec3(2.2));
}

fn tone_neutral(c0: vec3<f32>) -> vec3<f32> {
    let start = 0.8 - 0.04;
    let desat = 0.15;
    let x = min(min(c0.r, c0.g), c0.b);
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    var c = c0 - offset;
    let peak = max(max(c.r, c.g), c.b);
    if (peak < start) {
        return c;
    }
    let d = 1.0 - start;
    let new_peak = 1.0 - d * d / (peak + d - start);
    c = c * new_peak / peak;
    let g = 1.0 - 1.0 / (desat * (peak - new_peak) + 1.0);
    return c * (1.0 - g) + new_peak * g;
}

fn tone_map(c: vec3<f32>) -> vec3<f32> {
    let m = frame.render.x;
    if (m < 0.5) {
        return c;
    } else if (m < 1.5) {
        return tone_aces(c);
    } else if (m < 2.5) {
        return tone_agx(c);
    } else if (m < 3.5) {
        return tone_neutral(c);
    }
    return c;
}

// three.js `interleavedGradientNoise`, which rotates the PCF kernel per pixel.
fn interleaved_gradient_noise(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// three.js `vogelDiskSample`: five samples with the golden-angle spiral.
fn vogel_disk_sample(index: i32, count: i32, phi: f32) -> vec2<f32> {
    const GOLDEN_ANGLE: f32 = 2.399963229728653;
    let r = sqrt((f32(index) + 0.5) / f32(count));
    let theta = f32(index) * GOLDEN_ANGLE + phi;
    return vec2<f32>(cos(theta), sin(theta)) * r;
}

// three.js r186 PCFShadowMap: five Vogel-disk samples with the interleaved-gradient
// rotation. The comparison sampler's linear filtering supplies the 2x2 hardware PCF taps.
fn shadow_pcf(base: i32, uv: vec2<f32>, depth: f32, radius: f32, phi: f32) -> f32 {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return 1.0;
    }
    // The JS renders 2048² maps; scale its `shadowRadius` (in JS texels) into the active map
    // so the world-space PCF footprint stays the same. Never go below half a texel.
    const JS_SHADOW_SIZE: f32 = 2048.0;
    let size = f32(textureDimensions(shadow_map).x);
    let texel = max(radius / JS_SHADOW_SIZE, 0.5 / size);
    var sum = 0.0;
    for (var k = 0; k < 5; k = k + 1) {
        sum = sum + textureSampleCompareLevel(shadow_map, shadow_samp, uv + vogel_disk_sample(k, 5, phi) * texel, base, depth);
    }
    return sum / 5.0;
}

// 1 = lit, 0 = fully shadowed. `n` is the two-sided normal used for shading.
fn shadow_factor(world: vec3<f32>, n: vec3<f32>, pos: vec3<f32>, info: vec4<f32>, m: mat4x4<f32>, phi: f32) -> f32 {
    if (info.x < 0.0) {
        return 1.0;
    }
    let base = i32(info.x);
    let radius = max(info.z, 1.0);
    let biased = world + n * SHADOW_NORMAL_BIAS;
    if (info.y < 2.5) {
        // directional (orthographic) or spot (perspective)
        let p = m * vec4<f32>(biased, 1.0);
        if (p.w <= 0.0) {
            return 1.0;
        }
        let ndc = p.xyz / p.w;
        let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        return shadow_pcf(base, uv, ndc.z + SHADOW_BIAS, radius, phi);
    }
    // point light: pick the cube face whose axis is largest and look it up like the
    // six 90-degree depth maps rendered by `prepare_shadow_faces`
    let d = biased - pos;
    let ax = abs(d.x);
    let ay = abs(d.y);
    let az = abs(d.z);
    var face = 0;
    var uv2 = vec2<f32>(0.0);
    if (ax >= ay && ax >= az) {
        if (d.x > 0.0) {
            face = 0;
            uv2 = vec2<f32>(-d.z, -d.y) / ax;
        } else {
            face = 1;
            uv2 = vec2<f32>(d.z, -d.y) / ax;
        }
    } else if (ay >= az) {
        if (d.y > 0.0) {
            face = 2;
            uv2 = vec2<f32>(d.x, d.z) / ay;
        } else {
            face = 3;
            uv2 = vec2<f32>(d.x, -d.z) / ay;
        }
    } else {
        if (d.z > 0.0) {
            face = 4;
            uv2 = vec2<f32>(d.x, -d.y) / az;
        } else {
            face = 5;
            uv2 = vec2<f32>(-d.x, -d.y) / az;
        }
    }
    // A cube face's projection depth uses the view-space z (the dominant axis), not the
    // Euclidean distance; using `length(d)` would self-shadow every off-axis fragment.
    let z = max(ax, max(ay, az));
    if (z <= SHADOW_NEAR || z >= SHADOW_FAR) {
        return 1.0;
    }
    let uv = vec2<f32>(uv2.x * 0.5 + 0.5, 0.5 - uv2.y * 0.5);
    // wgpu's 0..1 perspective depth (glam `perspective_rh`)
    let depth = SHADOW_FAR * (z - SHADOW_NEAR) / (z * (SHADOW_FAR - SHADOW_NEAR));
    return shadow_pcf(base + face, uv, depth + SHADOW_BIAS, radius, phi);
}

const PI: f32 = 3.14159265359;

// Fresnel with separate F0 and grazing F90, like three.js `specularF90`
// (`mix(specularIntensity, 1, metalness)`).
fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>, f90: vec3<f32>) -> vec3<f32> {
    let t = pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
    return f0 + (f90 - f0) * t;
}

// GGX/Trowbridge-Reitz normal distribution.
fn d_ggx(ndh: f32, rough: f32) -> f32 {
    let a = rough * rough;
    let a2 = a * a;
    let d = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / max(PI * d * d, 1e-7);
}

// Smith height-correlated visibility, with the NdotL factor already cancelled out
// (the caller feeds the light radiance directly, as three.js does).
fn v_smith(ndv: f32, ndl: f32, rough: f32) -> f32 {
    let a = rough * rough;
    let k = a * 0.5;
    let gv = ndv / (ndv * (1.0 - k) + k);
    let gl = ndl / (ndl * (1.0 - k) + k);
    return gv * gl / max(4.0 * ndv, 1e-4);
}

fn max3(c: vec3<f32>) -> f32 {
    return max(c.x, max(c.y, c.z));
}

// A small studio seen in reflections under Use Default Lighting: a sky gradient that is
// bright above and dark below, and a soft box up and to the left of the viewer. It turns
// with the camera, like the default light, so a metal always has something to reflect.
// Without it, a metal reflects nothing but the light's highlight and shows black.
fn default_studio_env(r: vec3<f32>, right: vec3<f32>, up: vec3<f32>, toward_viewer: vec3<f32>, rough: f32) -> f32 {
    let sky = 0.06 + 0.8 * pow(clamp(dot(r, up) * 0.5 + 0.5, 0.0, 1.0), 2.0);
    let box_dir = normalize(-0.45 * right + 0.7 * up + 0.55 * toward_viewer);
    let spread = 0.06 + rough * rough * 1.5;
    let d = r - box_dir;
    // a rougher surface spreads the box wider and dimmer (about the same energy)
    let soft_box = exp(-dot(d, d) / spread) * 3.0 * sqrt(0.06 / spread);
    // rough metals see a blurrier, flatter studio
    return (sky + soft_box) * (1.0 - rough * 0.5) + 0.15 * rough;
}

// three.js `D_Charlie` (Production Friendly Microfacet Sheen BRDF).
fn d_charlie(rough: f32, ndh: f32) -> f32 {
    let alpha = rough * rough;
    let inv_alpha = 1.0 / max(alpha, 1e-5);
    let cos2h = ndh * ndh;
    let sin2h = max(1.0 - cos2h, 0.0078125);
    return (2.0 + inv_alpha) * pow(sin2h, inv_alpha * 0.5) / (2.0 * PI);
}

// three.js `V_Neubelt`: the sheen visibility term includes no NdotL factor.
fn v_neubelt(ndv: f32, ndl: f32) -> f32 {
    return clamp(1.0 / max(4.0 * (ndl + ndv - ndl * ndv), 1e-5), 0.0, 1.0);
}

// three.js `IBLSheenBRDF`: curve fit for the hemisphere-integrated Charlie lobe.
fn ibl_sheen_brdf(n: vec3<f32>, v: vec3<f32>, rough: f32) -> f32 {
    let ndv = clamp(dot(n, v), 0.0, 1.0);
    let r2 = rough * rough;
    let r_inv = 1.0 / (rough + 0.1);
    let a = -1.9362 + 1.0678 * rough + 0.4573 * r2 - 0.8469 * r_inv;
    let b = -0.6014 + 0.5538 * rough - 0.4670 * r2 - 0.1255 * r_inv;
    return clamp(exp(a * ndv + b), 0.0, 1.0);
}

// three.js `bumpmap_pars_fragment`: perturb the normal from the screen-space derivative of the
// height map. Explicit LOD sampling keeps this valid when only some faces have a bump map.
fn bump_height(uv: vec2<f32>, layer: i32, alpha: bool) -> f32 {
    let t = textureSampleLevel(bump_array, tex_samp, uv, layer, 0.0);
    return select(t.r, t.a, alpha);
}

fn bump_normal(n_in: vec3<f32>, world: vec3<f32>, uv: vec2<f32>, layer: i32, scale: f32, alpha: bool) -> vec3<f32> {
    let n = normalize(n_in);
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    let h = bump_height(uv, layer, alpha);
    let hx = bump_height(uv + dx, layer, alpha);
    let hy = bump_height(uv + dy, layer, alpha);
    let dhdx = (hx - h) * scale;
    let dhdy = (hy - h) * scale;
    let sx = dpdx(world);
    let sy = dpdy(world);
    let r1 = cross(sy, n);
    let r2 = cross(n, sx);
    let det = dot(sx, r1);
    var grad = sign(det) * (dhdx * r1 + dhdy * r2);
    // Clamp extreme slopes so an overdriven bump cannot invert the normal into black bands.
    let cap = abs(det) * 0.95;
    let g = length(grad);
    if g > cap {
        grad = grad * (cap / max(g, 1e-8));
    }
    return normalize(abs(det) * n - grad);
}

fn env_radiance(r: vec3<f32>, n: vec3<f32>, rough: f32) -> vec3<f32> {
    var env = sky_color(clamp(r.y, -1.0, 1.0));
    if (frame.sky.x > 1.5) {
        let max_lod = max(f32(textureNumLevels(sky_tex) - 1), 0.0);
        env = textureSampleLevel(sky_tex, sky_samp, equirect_uv(r), clamp(rough * max_lod, 0.0, max_lod)).rgb;
    }
    return mix(env, sky_irradiance(n), rough) * frame.sky_col.rgb * frame.sky_col.w;
}

fn shade(n_in: vec3<f32>, world: vec3<f32>, base: vec3<f32>, front: bool, rough_in: f32, metal_in: f32, tint_in: vec3<f32>, emission: vec3<f32>, phi: f32, diffuse_scale: f32) -> vec3<f32> {
    var n = normalize(n_in);
    var v = normalize(frame.cam_pos.xyz - world);
    if (frame.cam_pos.w > 0.5) {
        v = -frame.cam_dir.xyz;
    }
    // two-sided: light the side that faces the camera (independent of winding / front_facing)
    if (dot(n, v) < 0.0) {
        n = -n;
    }
    let spec_k = clamp(draw.params.w, 0.0, 1.0);
    let metal = clamp(metal_in, 0.0, 1.0);
    let rough = clamp(rough_in, 0.03, 1.0);
    let tint = tint_in;
    // three.js physical material: F0 = min(((ior - 1)/(ior + 1))² * specularColor, 1) *
    // specularIntensity for dielectrics; metals blend straight to the base colour.
    let ior = max(draw.params.z, 1.0);
    let dielectric_f0 = (ior - 1.0) / (ior + 1.0);
    let f0 = mix(min(vec3<f32>(dielectric_f0 * dielectric_f0) * tint, vec3<f32>(1.0)) * spec_k, base, metal);
    let f90 = mix(vec3<f32>(spec_k), vec3<f32>(1.0), metal);
    let ndv = max(dot(n, v), 1e-4);
    let diffuse = base * (1.0 - metal) * diffuse_scale;
    // Standard Surface coat/sheen. The JS leaves `sheenRoughness` at the three.js default
    // (1.0) and the sheen colour is premultiplied by the amount in `build_draws`.
    let coat = clamp(draw.shadow.z, 0.0, 1.0);
    let coat_rough = clamp(draw.shadow.w, 0.0525, 1.0);
    let sheen_col = draw.sheen.rgb;
    let sheen_rough = 1.0;
    let cc_f0 = vec3<f32>(0.04);
    let cc_f90 = vec3<f32>(1.0);
    let fcc = fresnel_schlick(ndv, cc_f0, cc_f90);
    if (frame.mode.x < 0.5) {
        // JS `prepareScene`: the default light sits at camera + (-0.15, 0.2, 0) in camera
        // space and aims down the view axis, so the surface-to-light vector is constant
        let right = normalize(vec3(frame.view[0][0], frame.view[1][0], frame.view[2][0]));
        let up = normalize(vec3(frame.view[0][1], frame.view[1][1], frame.view[2][1]));
        let l = normalize(-0.15 * right + 0.2 * up - frame.cam_dir.xyz);
        let ndl = max(dot(n, l), 0.0);
        let h = normalize(l + v);
        let ndh = max(dot(n, h), 0.0);
        let f = fresnel_schlick(max(dot(v, h), 0.0), f0, f90);
        // the default directional light is white*PI in the JS
        let spec = f * d_ggx(ndh, rough) * v_smith(ndv, ndl, rough) * PI;
        let sheen_energy = 1.0 - max3(sheen_col) * max(ibl_sheen_brdf(n, v, sheen_rough), ibl_sheen_brdf(n, l, sheen_rough));
        let sheen_direct = sheen_col * d_charlie(sheen_rough, ndh) * v_neubelt(ndv, ndl) * ndl * PI;
        let cc_spec = fresnel_schlick(max(dot(v, h), 0.0), cc_f0, cc_f90) * d_ggx(ndh, coat_rough) * v_smith(ndv, ndl, coat_rough) * PI * step(0.0001, ndl);
        // metals reflect the default studio (dielectrics keep the plain default light)
        let r = reflect(-v, n);
        let studio = default_studio_env(r, right, up, -frame.cam_dir.xyz, rough);
        // render.w: the interactive viewport only; hardware renders keep the plain default light
        let env_spec = studio * fresnel_schlick(ndv, f0, f90) * metal * frame.render.w;
        let lit = (diffuse * ndl + spec + env_spec) * sheen_energy + sheen_direct;
        return (lit + emission) * (1.0 - coat * fcc) + cc_spec * coat;
    }
    if (frame.mode.x > 2.5) {
        return base * 0.06 * diffuse_scale + emission;
    }
    if (frame.mode.x > 1.5) {
        return base * diffuse_scale + emission;
    }
    var c = vec3(0.0);
    var cc = vec3(0.0);
    if (frame.sky.x > 0.5) {
        // sky-dome environment: diffuse irradiance plus a roughness-mip specular reflection
        let irr = sky_irradiance(n) * frame.sky_col.rgb * frame.sky_col.w;
        let r = reflect(-v, n);
        let sheen_albedo = ibl_sheen_brdf(n, v, sheen_rough);
        let sheen_energy = 1.0 - max3(sheen_col) * sheen_albedo;
        let env = env_radiance(r, n, rough);
        c = (diffuse * irr + env * fresnel_schlick(ndv, f0, f90)) * sheen_energy + irr * sheen_col * sheen_albedo;
        // three.js samples the environment again at the clearcoat roughness
        cc = env_radiance(r, n, coat_rough) * fcc;
    }
    let count = i32(frame.mode.y);
    for (var i = 0; i < count; i = i + 1) {
        let L = frame.lights[i];
        let ty = L.pos.w;
        if (ty < 0.5) {
            let sheen_energy = 1.0 - max3(sheen_col) * ibl_sheen_brdf(n, v, sheen_rough);
            c = c + diffuse * L.color.rgb * sheen_energy;
            continue;
        }
        var l: vec3<f32>;
        var att = 1.0;
        if (ty < 1.5) {
            l = -normalize(L.dir.xyz);
        } else if (ty > 3.5) {
            // RectAreaLight: representative point clamped to the rectangle. The JS uses LTC;
            // this reproduces its constant radiance and the inverse-square plus projected-area
            // falloff (`A * cos(light) / r²`) without the LTC tables.
            let rel = world - L.pos.xyz;
            let u = L.half_u.xyz;
            let v = L.half_v.xyz;
            let closest = L.pos.xyz
                + clamp(dot(rel, u) / max(dot(u, u), 1e-8), -1.0, 1.0) * u
                + clamp(dot(rel, v) / max(dot(v, v), 1e-8), -1.0, 1.0) * v;
            let d = closest - world;
            let dist2 = dot(d, d);
            let area = 4.0 * length(u) * length(v);
            // clamp the near field to the light's equivalent radius so a shading point on the
            // surface cannot divide by zero
            let near_r = max(0.5 * sqrt(area / PI), 1e-3);
            l = normalize(d);
            let cos_light = max(dot(-l, normalize(L.dir.xyz)), 0.0);
            att = area * cos_light / max(dist2, near_r * near_r);
        } else {
            let d = L.pos.xyz - world;
            let dist = length(d);
            l = d / max(dist, 1e-5);
            if (L.params.z > 0.5) {
                att = 1.0 / pow(max(dist, 0.01), L.params.z);
            }
            if (ty > 2.5 && ty < 3.5) {
                let cd = dot(-l, normalize(L.dir.xyz));
                att = att * smoothstep(L.params.x, L.params.y, cd);
            }
        }
        let ndl = max(dot(n, l), 0.0);
        let h = normalize(l + v);
        let ndh = max(dot(n, h), 0.0);
        let f = fresnel_schlick(max(dot(v, h), 0.0), f0, f90);
        let spec = f * d_ggx(ndh, rough) * v_smith(ndv, ndl, rough) * PI;
        // three.js applies sheen to punctual lights but not RectAreaLight; clearcoat gets its
        // own GGX lobe (F0 = 0.04) on every light type.
        var sheen_direct = vec3<f32>(0.0);
        var sheen_energy = 1.0;
        if (ty < 3.5) {
            sheen_direct = sheen_col * d_charlie(sheen_rough, ndh) * v_neubelt(ndv, ndl) * ndl * PI;
            sheen_energy = 1.0 - max3(sheen_col) * max(ibl_sheen_brdf(n, v, sheen_rough), ibl_sheen_brdf(n, l, sheen_rough));
        }
        let cc_spec = fresnel_schlick(max(dot(v, h), 0.0), cc_f0, cc_f90) * d_ggx(ndh, coat_rough) * v_smith(ndv, ndl, coat_rough) * PI * step(0.0001, ndl);
        var shadow = 1.0;
        if (draw.shadow.x > 0.5) {
            shadow = shadow_factor(world, n, L.pos.xyz, frame.shadow_info[i], frame.shadow_mats[i], phi);
        }
        let radiance = L.color.rgb * att * shadow;
        c = c + ((diffuse * ndl + spec * step(0.0001, ndl)) * sheen_energy + sheen_direct) * radiance;
        cc = cc + cc_spec * radiance;
    }
    return (c + emission) * (1.0 - coat * fcc) + cc * coat;
}

@fragment
fn fs_mesh(i: MeshOut, @builtin(front_facing) ff: bool) -> @location(0) vec4<f32> {
    // the projection flips screen handedness: our counter-clockwise faces arrive as back-facing
    let front = !ff;
    // frame.mode.w = viewport Backface Culling; params2.y = live-surface overlay backface cull
    if ((frame.mode.w > 0.5 || draw.params2.y > 0.5) && !front) {
        discard;
    }
    var base = mix(i.color, draw.tint.rgb, draw.tint.a);
    var emission = i.emission;
    var rough = clamp(draw.params2.x, 0.03, 1.0);
    var metal = clamp(draw.spec.a, 0.0, 1.0);
    var tint = draw.spec.rgb;
    var alpha = draw.params.y;
    var n = i.normal;
    // Hardware Texturing: every channel `applyAttrs` assigns to the textured material. The branch
    // is uniform per draw, so implicit derivatives (mip selection, bump) are well defined.
    if (draw.params2.w > 0.5) {
        let flags = i.alpha_src;
        let uv0 = i.uv_tex.xy;
        let tex0 = i.uv_tex.zw;
        let color_texel = textureSample(tex_array, tex_samp, uv0, i32(max(tex0.x, 0.0)));
        let rough_texel = textureSample(tex_array, tex_samp, i.uv_rough, i32(max(i.aux.x, 0.0)));
        let metal_texel = textureSample(tex_array, tex_samp, i.uv_metal, i32(max(i.aux.y, 0.0)));
        let emission_texel = textureSample(tex_array, tex_samp, i.uv_emit, i32(max(i.aux.z, 0.0)));
        let alpha_texel = textureSample(tex_array, tex_samp, i.uv_alpha, i32(max(i.aux.w, 0.0)));
        let spec_texel = textureSample(tex_array, tex_samp, i.uv_spec, i32(max(i.extra.x, 0.0)));
        if (tex0.x >= 0.0) {
            // `m.color = white * base/diffuse`, so the map is tinted by the material scalar
            base = map_vec3(color_texel, (flags & 1u) != 0u) * tex0.y;
        }
        if (i.aux.x >= 0.0) {
            // three.js roughnessMap reads G; outAlpha uses alpha instead
            rough = clamp(rough * map_scalar(rough_texel, (flags & 2u) != 0u, rough_texel.g), 0.03, 1.0);
        }
        if (i.aux.y >= 0.0) {
            // three.js metalnessMap reads B; outAlpha uses alpha instead
            metal = clamp(metal * map_scalar(metal_texel, (flags & 4u) != 0u, metal_texel.b), 0.0, 1.0);
        }
        if (i.aux.z >= 0.0) {
            emission = emission * map_vec3(emission_texel, (flags & 8u) != 0u);
        }
        if (i.aux.w >= 0.0) {
            // three.js alphaMap reads G; outAlpha uses alpha instead
            alpha = alpha * map_scalar(alpha_texel, (flags & 16u) != 0u, alpha_texel.g);
        }
        if (i.extra.x >= 0.0) {
            tint = tint * map_vec3(spec_texel, (flags & 32u) != 0u);
        }
        if (i.extra.y >= 0.0) {
            n = bump_normal(n, i.world, i.uv_bump, i32(i.extra.y), i.extra.w, (flags & 64u) != 0u);
        }
    }
    var c = base;
    if (draw.params.x < 0.5) {
        // lit surfaces: material colours are linear and the result is gamma-encoded once, as in the
        // JS (three.js sRGB output); the egui texture path shows these values as they are.
        // Emissive is additive and unlit, like three.js `totalEmissiveRadiance`.
        // three.js rotates its PCF kernel from the fragment's window coordinates
        let phi = interleaved_gradient_noise(i.clip.xy) * 6.28318530718;
        c = shade(n, i.world, base, front, rough, metal, tint, emission, phi, 1.0);
        if (draw.trans.x > 0.0001) {
            // three.js transmission pass: refract the view ray through the surface, offset by
            // the local thickness and sample the opaque colour where the ray exits the object.
            var nw = normalize(n);
            var vw = normalize(frame.cam_pos.xyz - i.world);
            if (frame.cam_pos.w > 0.5) {
                vw = -frame.cam_dir.xyz;
            }
            if (dot(nw, vw) < 0.0) {
                nw = -nw;
            }
            let ior_t = max(draw.params.z, 1.0);
            let refr = refract(-vw, nw, 1.0 / ior_t);
            let dir = select(-vw, normalize(refr), dot(refr, refr) > 1e-10);
            let scale = vec3<f32>(length(draw.model[0].xyz), length(draw.model[1].xyz), length(draw.model[2].xyz));
            let exit = i.world + dir * (draw.trans.y * scale);
            let ndc = frame.view_proj * vec4<f32>(exit, 1.0);
            let w = max(ndc.w, 1e-5);
            let uv = clamp(vec2<f32>(ndc.x / w * 0.5 + 0.5, 0.5 - ndc.y / w * 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
            // `_trans` stores the same bytes as `color_view`, i.e. the opaque pass's output
            // after `linear_to_srgb`. Decode it to recover the linear shading value (there is
            // no linear target). The copy already contains the viewport exposure, which is
            // applied again at the end of this shader, so divide it back out here.
            let raw = textureSample(transmission_tex, transmission_samp, uv).rgb;
            let bg = srgb_to_linear(raw) / exp2(frame.post.x);
            let spec_k = clamp(draw.params.w, 0.0, 1.0);
            let dielectric = (ior_t - 1.0) / (ior_t + 1.0);
            let f0 = mix(min(vec3<f32>(dielectric * dielectric) * tint, vec3<f32>(1.0)) * spec_k, base, metal);
            let f90 = mix(vec3<f32>(spec_k), vec3<f32>(1.0), metal);
            let f = fresnel_schlick(max(dot(nw, vw), 1e-4), f0, f90);
            let f_avg = (f.r + f.g + f.b) / 3.0;
            // three.js: outgoing = totalSpecular + mix(totalDiffuse, transmitted, transmission),
            // where transmitted = (1 - F) * diffuseContribution * refracted colour.
            let spec_only = shade(n, i.world, base, front, rough, metal, tint, emission, phi, 0.0);
            let t = clamp(draw.trans.x, 0.0, 1.0);
            let transmitted = (1.0 - f_avg) * base * (1.0 - metal) * bg;
            c = spec_only + mix(c - spec_only, transmitted, t);
        }
        c = tone_map(max(c * exp2(frame.post.x), vec3(0.0)));
        c = pow(max(c, vec3(0.0)), vec3(1.0 / frame.post.y));
        c = linear_to_srgb(c);
    } else {
        c = pow(max(c * exp2(frame.post.x), vec3(0.0)), vec3(1.0 / frame.post.y));
    }
    return vec4(c, alpha);
}

// ---------------------------------------------------------------- component dots

struct PointIn {
    @location(0) pos: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) normal: vec3<f32>,
};
struct PointOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_point(v: PointIn, @builtin(vertex_index) vi: u32) -> PointOut {
    // two triangles, expanded to a fixed-size screen-space square per instance
    var corner = array<vec2<f32>, 6>(
        vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0),
        vec2(-1.0, 1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
    );
    var o: PointOut;
    o.color = v.color;
    var clip = draw.mvp * vec4(v.pos, 1.0);
    // dots of faces turned away from the camera are skipped (the JS face-centre `dotMat`)
    if (draw.params2.z > 0.5 && dot(v.normal, v.normal) > 0.0) {
        let world = draw.model * vec4(v.pos, 1.0);
        let d = frame.cam_pos.xyz - world.xyz;
        let to_cam = select(normalize(d), -frame.cam_dir.xyz, frame.cam_pos.w > 0.5);
        if (dot((draw.normal * vec4(v.normal, 0.0)).xyz, to_cam) <= 0.0) {
            clip = vec4(0.0, 0.0, 2.0, 1.0);
        }
    }
    let size = max(frame.post.zw, vec2(1.0));
    let off = corner[vi] * vec2(draw.params2.y * 2.0 / size.x, draw.params2.y * 2.0 / size.y) * clip.w;
    clip = clip + vec4(off, 0.0, 0.0);
    o.clip = clip;
    return o;
}

@fragment
fn fs_point(i: PointOut) -> @location(0) vec4<f32> {
    return i.color;
}
struct LineIn {
    @location(0) pos: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) normal_b: vec3<f32>,
    @location(4) soft: f32,
    @location(5) other: vec3<f32>,
};
struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    // the edge's screen-space endpoints in pixels, flat so every fragment of the edge uses the
    // same span (derivatives of a 1px line varying are unstable and made the dots drift)
    @location(1) @interpolate(flat) sa: vec2<f32>,
    @location(2) @interpolate(flat) sb: vec2<f32>,
    @location(3) @interpolate(flat) soft: f32,
    @location(4) @interpolate(flat) normal: vec3<f32>,
    @location(5) @interpolate(flat) normal_b: vec3<f32>,
    @location(6) world: vec3<f32>,
};

@vertex
fn vs_line(v: LineIn) -> LineOut {
    var o: LineOut;
    var clip = draw.mvp * vec4(v.pos, 1.0);
    // wires belonging only to faces turned away from the camera are skipped (the JS `cullable`)
    if (draw.params2.z > 0.5 && dot(v.normal, v.normal) > 0.0) {
        let world = draw.model * vec4(v.pos, 1.0);
        let d = frame.cam_pos.xyz - world.xyz;
        let to_cam = select(normalize(d), -frame.cam_dir.xyz, frame.cam_pos.w > 0.5);
        let na = (draw.normal * vec4(v.normal, 0.0)).xyz;
        let nb = (draw.normal * vec4(v.normal_b, 0.0)).xyz;
        if (dot(na, to_cam) <= 0.0 && dot(nb, to_cam) <= 0.0) {
            clip = vec4(0.0, 0.0, 2.0, 1.0);
        }
    }
    o.clip = clip;
    o.color = mix(v.color, vec4(draw.tint.rgb, v.color.a), draw.tint.a);
    o.sa = vec2<f32>(0.0);
    o.sb = vec2<f32>(0.0);
    o.soft = v.soft;
    o.normal = v.normal;
    o.normal_b = v.normal_b;
    o.world = (draw.model * vec4(v.pos, 1.0)).xyz;
    if (v.soft > 0.5) {
        let size = max(frame.post.zw, vec2(1.0));
        let ppp = max(frame.render.z, 1.0);
        let ca = draw.mvp * vec4(v.pos, 1.0);
        let cb = draw.mvp * vec4(v.other, 1.0);
        let pa = ca.xy / max(ca.w, 1e-6);
        let pb = cb.xy / max(cb.w, 1e-6);
        o.sa = vec2(pa.x * 0.5 + 0.5, 0.5 - pa.y * 0.5) * size * ppp;
        o.sb = vec2(pb.x * 0.5 + 0.5, 0.5 - pb.y * 0.5) * size * ppp;
    }
    return o;
}

// Soft edges are dotted in screen space, like Maya: the edge is split into a whole number of
// screen-space steps, with a dash at each vertex, so a junction always gets a "+" and zooming
// in adds dashes instead of stretching them.
const SOFT_EDGE_PERIOD: f32 = 5.0;
const SOFT_EDGE_DOT: f32 = 2.0;

@fragment
fn fs_line(i: LineOut) -> @location(0) vec4<f32> {
    if (i.soft > 0.5) {
        let d = i.sb - i.sa;
        let span = max(length(d), 1.0);
        let step = span / max(round(span / SOFT_EDGE_PERIOD), 1.0);
        let s = clamp(dot(i.clip.xy - i.sa, d) / span, 0.0, span);
        if (abs(s - round(s / step) * step) > SOFT_EDGE_DOT * 0.5) {
            discard;
        }
    }
    // Live Constraint wireframe overlay: an edge touching a back-facing face (including
    // silhouette edges shared with a hidden face) uses the lighter backface colour.
    var color = i.color;
    if (draw.spec.a > 0.5) {
        let has_a = dot(i.normal, i.normal) > 0.0;
        let has_b = dot(i.normal_b, i.normal_b) > 0.0;
        if (has_a || has_b) {
            let d = frame.cam_pos.xyz - i.world;
            let to_cam = select(normalize(d), -frame.cam_dir.xyz, frame.cam_pos.w > 0.5);
            let na = (draw.normal * vec4(i.normal, 0.0)).xyz;
            let nb = (draw.normal * vec4(i.normal_b, 0.0)).xyz;
            let back_a = has_a && dot(na, to_cam) <= 0.0;
            let back_b = has_b && dot(nb, to_cam) <= 0.0;
            if (back_a || back_b) {
                color = vec4(draw.spec.rgb, 1.0);
            }
        }
    }
    return color;
}
