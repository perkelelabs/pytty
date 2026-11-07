// kukka grid shaders. Blending happens in linear space on an sRGB target with
// premultiplied alpha. Glyph coverage is gamma-corrected so text weight matches native
// (gamma-space) text rendering.

struct Uniforms {
    viewport: vec2<f32>,
    grid_origin: vec2<f32>,
    cell_size: vec2<f32>,
    grid_size: vec2<u32>,
    // sRGB colour and opacity of the padding.
    padding_color: vec4<f32>,
    // The platform's text contrast (DirectWrite on Windows, zeros elsewhere): alpha
    // correction ratios for the display gamma, and the grayscale enhanced contrast in x.
    text_gamma: vec4<f32>,
    text_contrast: vec4<f32>,
    // The background image's rectangle in px (one tile when it repeats), then its opacity
    // (0 without one) in x and 1 in y when it repeats.
    background_rect: vec4<f32>,
    background_image: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
// One texel per cell: sRGB colour (decoded to linear on load) and opacity.
@group(0) @binding(1) var backgrounds: texture_2d<f32>;
// R8 coverage.
@group(0) @binding(2) var alpha_atlas: texture_2d<f32>;
// sRGB RGBA, straight alpha.
@group(0) @binding(3) var color_atlas: texture_2d<f32>;

// An inline image or the badge; for backgrounds, the background image.
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

// Premultiplied output for pixels that may stay translucent. Compositors expect
// premultiplied sRGB, so pre-compensate: the target then stores encode(c) * a.
fn translucent(c: vec3<f32>, a: f32) -> vec4<f32> {
    if (a >= 1.0) {
        return vec4<f32>(c, 1.0);
    }
    return vec4<f32>(srgb_to_linear(linear_to_srgb(c) * a), a);
}

fn to_clip(px: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(px / u.viewport * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

// Background: one full-screen triangle, each pixel looks up its cell.

@vertex
fn vs_background(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_background(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // Sampled first: textures need uniform control flow for their mip level.
    let default_bg = default_background(pos.xy);
    let cell = floor((pos.xy - u.grid_origin) / u.cell_size);
    if (any(cell < vec2<f32>(0.0)) || any(cell >= vec2<f32>(u.grid_size))) {
        return default_bg;
    }
    let c = textureLoad(backgrounds, vec2<i32>(cell), 0);
    if (u.background_image.x > 0.0 && is_default(c.rgb)) {
        return default_bg;
    }
    return translucent(c.rgb, c.a);
}

// The default background with the background image over it at its opacity (texels are
// premultiplied in linear light); outside a non-repeating image, the colour alone.
fn default_background(pos: vec2<f32>) -> vec4<f32> {
    let uv = (pos - u.background_rect.xy) / u.background_rect.zw;
    let texel = textureSample(image, image_sampler, uv);
    let inside = u.background_image.y > 0.5 || (all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0)));
    let k = select(0.0, u.background_image.x, inside);
    let c = srgb_to_linear(u.padding_color.rgb) * (1.0 - texel.a * k) + texel.rgb * k;
    return translucent(c, u.padding_color.a);
}

// Whether a cell's background is the default one, compared as 8-bit sRGB, the precision
// both colours came in.
fn is_default(c: vec3<f32>) -> bool {
    return all(round(linear_to_srgb(c) * 255.0) == round(u.padding_color.rgb * 255.0));
}

// With images under non-default cell backgrounds (kitty z below INT32_MIN / 2): first the
// default background everywhere, then the images, then the cells whose background differs.

@fragment
fn fs_default_background(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return default_background(pos.xy);
}

@fragment
fn fs_cell_background(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let cell = floor((pos.xy - u.grid_origin) / u.cell_size);
    if (any(cell < vec2<f32>(0.0)) || any(cell >= vec2<f32>(u.grid_size))) {
        discard;
    }
    let c = textureLoad(backgrounds, vec2<i32>(cell), 0);
    if (is_default(c.rgb)) {
        discard;
    }
    return translucent(c.rgb, c.a);
}

// Quads: glyphs, sprites, cursor and overlays. `kind`: 0 solid colour, 1 alpha atlas
// coverage, 2 colour atlas texel, 3 stripes (see `quad_kind` in backend/mod.rs).

struct QuadIn {
    @location(0) pos: vec2<i32>,
    @location(1) size: vec2<u32>,
    @location(2) uv: vec2<u32>,
    @location(3) color: vec4<f32>,
    @location(4) bg: vec4<f32>,
    @location(5) kind: u32,
}

struct QuadOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) bg: vec3<f32>,
    @location(3) @interpolate(flat) kind: u32,
    // DirectWrite's enhanced contrast for this text colour, and the colour's intensity.
    @location(4) @interpolate(flat) contrast: vec2<f32>,
}

// Quads of a row are relative to it, and drawn with vertices 4 * row to 4 * row + 3: a row
// that moved (scrolling) draws from the same slot, at its new row. Quads over the grid are
// drawn as row 0.
@vertex
fn vs_quad(@builtin(vertex_index) i: u32, q: QuadIn) -> QuadOut {
    let corner = vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
    let row = vec2<f32>(0.0, f32(i >> 2u) * u.cell_size.y);
    let size = vec2<f32>(q.size);
    var out: QuadOut;
    out.position = to_clip(u.grid_origin + row + vec2<f32>(q.pos) + corner * size);
    out.uv = vec2<f32>(q.uv) + corner * size;
    out.color = vec4<f32>(srgb_to_linear(q.color.rgb), q.color.a);
    out.bg = srgb_to_linear(q.bg.rgb);
    out.kind = q.kind;
    // As DirectWrite: full enhanced contrast for dark text, none for light text.
    let lightness = dot(q.color.rgb, vec3<f32>(0.30, 0.59, 0.11));
    let k = u.text_contrast.x * saturate(lightness * -4.0 + 3.0);
    out.contrast = vec2<f32>(k, dot(q.color.rgb, vec3<f32>(0.25, 0.5, 0.25)));
    return out;
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The platform's text contrast on coverage: DirectWrite's enhanced contrast and alpha
// correction (`DWrite_EnhanceContrast`, `DWrite_ApplyAlphaCorrection` in Windows Terminal's
// dwrite_helpers.hlsl, MIT, Microsoft). Leaves coverage alone where the uniforms are zero.
fn platform_alpha(a: f32, k: f32, intensity: f32) -> f32 {
    let c = a * (k + 1.0) / (a * k + 1.0);
    let g = u.text_gamma;
    return saturate(c + c * (1.0 - c) * ((g.x * intensity + g.y) * c + (g.z * intensity + g.w)));
}

// Coverage is linear, but fonts are designed for (and native stacks blend in) gamma
// space: pick the linear alpha that yields the luminance gamma-space blending would.
fn correct_coverage(a: f32, fg: vec3<f32>, bg: vec3<f32>) -> f32 {
    let fl = luminance(fg);
    let bl = luminance(bg);
    let d = fl - bl;
    if (abs(d) < 0.001) {
        return a;
    }
    let mixed = mix(linear_to_srgb(vec3<f32>(bl)).x, linear_to_srgb(vec3<f32>(fl)).x, a);
    let wanted = srgb_to_linear(vec3<f32>(mixed)).x;
    return clamp((wanted - bl) / d, 0.0, 1.0);
}

@fragment
fn fs_quad(in: QuadOut) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(floor(in.uv));
    // Diagonal stripes, each half a cell high and one per cell height, anti-aliased
    // (computed for every quad: derivatives need uniform control flow).
    let band = abs(fract((in.position.x + in.position.y) / u.cell_size.y) - 0.5) * 2.0;
    let edge = fwidth(band);
    let stripe = smoothstep(0.5 - edge, 0.5 + edge, band);
    switch in.kind {
        case 1u: {
            let coverage = platform_alpha(textureLoad(alpha_atlas, texel, 0).r, in.contrast.x, in.contrast.y);
            let a = correct_coverage(coverage, in.color.rgb, in.bg) * in.color.a;
            return vec4<f32>(in.color.rgb * a, a);
        }
        case 2u: {
            let c = textureLoad(color_atlas, texel, 0);
            return vec4<f32>(c.rgb * c.a, c.a);
        }
        case 3u: {
            let a = in.color.a * stripe;
            return vec4<f32>(in.color.rgb * a, a);
        }
        default: {
            return vec4<f32>(in.color.rgb * in.color.a, in.color.a);
        }
    }
}

// Inline images, scaled to their cell rectangle.

struct ImageOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // The source rectangle, texture coordinates: u0, v0, u1, v1.
    @location(1) @interpolate(flat) source: vec4<f32>,
}

@vertex
fn vs_image(
    @builtin(vertex_index) i: u32,
    @location(0) rect: vec4<f32>,
    @location(1) source: vec4<f32>,
) -> ImageOut {
    let corner = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    var out: ImageOut;
    out.position = to_clip(u.grid_origin + rect.xy + corner * rect.zw);
    out.uv = mix(source.xy, source.zw, corner);
    out.source = source;
    return out;
}

// Texels are premultiplied in linear light (see `premultiply_linear`). Samples stay half a
// texel inside the source rectangle, so a cropped image shows none of its surroundings.
@fragment
fn fs_image(in: ImageOut) -> @location(0) vec4<f32> {
    let half = 0.5 / vec2<f32>(textureDimensions(image));
    let uv = clamp(in.uv, in.source.xy + half, max(in.source.zw - half, in.source.xy + half));
    return textureSample(image, image_sampler, uv);
}
