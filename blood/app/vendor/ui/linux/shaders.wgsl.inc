// Owned WGSL shaders for ui on Linux (libs/ui/linux/shaders.wgsl.inc), the port of mac/shaders.metal.inc:
// - Instanced 80-byte QuadInst: continuous squircle corners, crisp 1px borders,
//   Wallace Gaussian box shadows, rounded clip, Jimenez dither.
// - Instanced 32-byte GlyphInst: FreeType R8 4-subpixel-bin atlas.
// - Instanced 64-byte StrokeInst: quadratic Bezier and circle-arc distance fields, an arc-length
//   window with a feathered tail, dashes, and round caps, so a canvas line is one instance.
// - Instanced 64-byte ImageInst: an uploaded RGBA8 texture stretched over a rect, clipped and tinted.
// The structs below are mac/ui_types.h (derived from libs/ui/gpu_abi.blood) byte for byte, with
// each f16x4 read as two u32 halves and each f16x2 as one u32, since storage buffers here carry no
// f16. Colours arrive linear and premultiplied.
// Termy: ink() turns each into premultiplied encoded sRGB, and everything after it, blending on the
// target included, happens in that encoding, as in Rune with srgb_blend.

struct QuadInst {
    rect: vec4<f32>,
    clip: vec4<f32>,
    kind: u32,
    flags: u32,
    radii: vec2<u32>,
    border: vec2<u32>,
    fill: vec2<u32>,
    second_ink: vec2<u32>,
    shadow: vec2<u32>,
}

struct TriInst {
    a: vec2<f32>,
    b: vec2<f32>,
    c: vec2<f32>,
    ink_a: vec2<u32>,
    ink_b: vec2<u32>,
    ink_c: vec2<u32>,
    info: vec4<u32>,
}

struct GlyphInst {
    pos: vec2<f32>,
    color: vec2<u32>,
    size: u32,
    uv_pos: u32,
    uv_size: u32,
    clip_ix: u32,
}

// meta in ui_types.h; meta is a reserved word in WGSL.
struct StrokeInst {
    ctrl: vec4<f32>,
    end_w: vec4<f32>,
    arc: vec2<u32>,
    ink: vec2<u32>,
    info: vec4<u32>,
}

struct ImageInst {
    rect: vec4<f32>,
    clip: vec4<f32>,
    uv: vec4<f32>,
    tint: vec2<u32>,
    image: u32,
    flags: u32,
}

struct FrameUniforms {
    viewport_pt: vec2<f32>,
    scale: f32,
    frame_ix: u32,
}

struct ClipRect {
    rect: vec4<f32>,
    radii: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: FrameUniforms;
@group(0) @binding(1) var<storage, read> quads: array<QuadInst>;
@group(0) @binding(2) var<storage, read> glyphs: array<GlyphInst>;
@group(0) @binding(3) var<storage, read> clips: array<ClipRect>;
@group(0) @binding(4) var<storage, read> strokes: array<StrokeInst>;
@group(0) @binding(5) var<storage, read> images: array<ImageInst>;
@group(0) @binding(6) var atlas: texture_2d<f32>;
@group(0) @binding(7) var atlas_samp: sampler;
// Termy: colour glyphs, straight-alpha sRGB.
@group(0) @binding(9) var color_atlas: texture_2d<f32>;
@group(1) @binding(0) var image_tex: texture_2d<f32>;

fn f16x4(v: vec2<u32>) -> vec4<f32> {
    return vec4<f32>(unpack2x16float(v.x), unpack2x16float(v.y));
}

fn srgb_encode(x: vec3<f32>) -> vec3<f32> {
    let v = clamp(x, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - 0.055, v * 12.92, v <= vec3<f32>(0.0031308));
}

// A premultiplied linear colour as premultiplied encoded sRGB. The binary16 channels are a hair off
// the colour asked for: it goes back to its 8-bit value, and an alpha next to half an 8-bit step,
// such as 0.1, back onto it, so to_bytes rounds it as Rune does.
fn ink(v: vec2<u32>) -> vec4<f32> {
    let c = f16x4(v);
    if (!(c.a > 0.0)) { return vec4<f32>(0.0); }
    let steps = c.a * 510.0;
    let a = select(c.a, round(steps) / 510.0, abs(steps - round(steps)) < steps * 0.0005);
    let rgb = vec3<u32>(round(srgb_encode(c.rgb / c.a) * 255.0));
    return vec4<f32>(vec3<f32>(unit(rgb.x), unit(rgb.y), unit(rgb.z)) * a, a);
}

// An 8-bit channel as Rune holds it: decoded to linear and encoded again in f32, which leaves the
// values marked here a bit under or over v / 255. It decides which way half a step rounds: white at
// 0.5 is 127, not 128.
const UNIT_UNDER = array<u32, 8>(0x81043800u, 0xffffffbfu, 0u, 0xfffc0002u, 0x10u, 0x08000000u, 0x00800000u, 0xaaaa0000u);
const UNIT_OVER = array<u32, 8>(0xc000u, 0x40u, 0x40u, 0x8000u, 0x20u, 0x10000001u, 0u, 0u);
fn unit(v: u32) -> f32 {
    var under = UNIT_UNDER;
    var over = UNIT_OVER;
    let r = f32(v) / 255.0;
    if (((under[v >> 5u] >> (v & 31u)) & 1u) != 0u) { return r * 0.9999999; }
    if (((over[v >> 5u] >> (v & 31u)) & 1u) != 0u) { return r * 1.0000001; }
    return r;
}

// Rune rounds a translucent fill and a glyph to the target's 8 bits before they blend.
fn to_bytes(c: vec4<f32>) -> vec4<f32> {
    return round(clamp(c, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0) / 255.0;
}

fn to_ndc(pt: vec2<f32>) -> vec4<f32> {
    let vp = max(u.viewport_pt, vec2<f32>(1.0));
    return vec4<f32>((pt.x / vp.x) * 2.0 - 1.0, 1.0 - (pt.y / vp.y) * 2.0, 0.0, 1.0);
}

// Termy: a box draws from whole pixels to whole pixels, each edge on its nearest, as Rune's do
// (pixel_snap/edges.rs). One half a pixel across or more keeps a pixel, a thinner one its own edges.
fn on_pixels(r: vec4<f32>) -> vec4<f32> {
    let origin = round(r.xy * u.scale * 64.0) / 64.0;
    let end = round((r.xy + r.zw) * u.scale * 64.0) / 64.0;
    let lo = floor(origin + 0.5);
    let hi = max(floor(end + 0.5), lo + 1.0);
    let whole = end - origin >= vec2<f32>(0.5);
    return vec4<f32>(select(r.xy, lo / u.scale, whole), select(r.zw, (hi - lo) / u.scale, whole));
}

// Termy: a border is whole pixels wide, rounded down but never under one, as in Rune.
fn line_width(w: f32) -> f32 {
    return select(w, max(floor(w * u.scale + 1.0 / 64.0), 1.0) / u.scale, w > 0.0);
}

// Per-instance scissor clip in points: all-zero is none, and one with no area hides the instance.
fn clipped(c: vec4<f32>, pt: vec2<f32>) -> bool {
    if (all(c == vec4<f32>(0.0))) { return false; }
    return !(c.z > 0.0) || !(c.w > 0.0) || pt.x < c.x || pt.x > c.x + c.z || pt.y < c.y || pt.y > c.y + c.w;
}

// Exact 4-corner CSG intersection clip coverage in [0, 1].
// All-zero rect is unclipped (1.0); max(radii) <= 0.01 keeps the exact AABB fast path (0 or 1).
// Inherited radii are never shrunk to the sub-rect, avoiding bleed on short lines/nested clips
// and eliminating midline discontinuities when r_i > min(w, h) * 0.5.
fn clip_coverage(cr: ClipRect, pt: vec2<f32>, aa: f32) -> f32 {
    if (all(cr.rect == vec4<f32>(0.0))) { return 1.0; }
    let c = on_pixels(cr.rect);
    let x0 = c.x;
    let y0 = c.y;
    let x1 = c.x + c.z;
    let y1 = c.y + c.w;
    if (!(c.z > 0.0 && c.w > 0.0 && c.z < 1e9 && c.w < 1e9) ||
        !(pt.x >= x0 && pt.x <= x1 && pt.y >= y0 && pt.y <= y1)) {
        return 0.0;
    }
    let tl = select(0.0, cr.radii.x, cr.radii.x > 0.01 && cr.radii.x < 1e9);
    let tr = select(0.0, cr.radii.y, cr.radii.y > 0.01 && cr.radii.y < 1e9);
    let br = select(0.0, cr.radii.z, cr.radii.z > 0.01 && cr.radii.z < 1e9);
    let bl = select(0.0, cr.radii.w, cr.radii.w > 0.01 && cr.radii.w < 1e9);
    let max_r = max(max(tl, tr), max(br, bl));
    if (max_r <= 0.01) { return 1.0; }
    let qbox = vec2<f32>(max(x0 - pt.x, pt.x - x1), max(y0 - pt.y, pt.y - y1));
    var d = length(max(qbox, vec2<f32>(0.0))) + min(max(qbox.x, qbox.y), 0.0);
    if (tl > 0.0 && pt.x < x0 + tl && pt.y < y0 + tl) { d = max(d, length(pt - vec2<f32>(x0 + tl, y0 + tl)) - tl); }
    if (tr > 0.0 && pt.x > x1 - tr && pt.y < y0 + tr) { d = max(d, length(pt - vec2<f32>(x1 - tr, y0 + tr)) - tr); }
    if (br > 0.0 && pt.x > x1 - br && pt.y > y1 - br) { d = max(d, length(pt - vec2<f32>(x1 - br, y1 - br)) - br); }
    if (bl > 0.0 && pt.x < x0 + bl && pt.y > y1 - bl) { d = max(d, length(pt - vec2<f32>(x0 + bl, y1 - bl)) - bl); }
    return clamp(0.5 - d / (2.0 * aa), 0.0, 1.0);
}

// Termy: Rune's box shadow (Evan Wallace's): exact along x, four samples along y. In pixels.
fn erf2(x: vec2<f32>) -> vec2<f32> {
    let s = sign(x);
    let a = abs(x);
    var r = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    r = r * r;
    return s - s / (r * r);
}

// Radii are top left, top right, bottom right, bottom left.
fn shadow_row(x: f32, y: f32, sigma: f32, radii: vec4<f32>, half: vec2<f32>) -> f32 {
    let corner = select(radii.xy, radii.wz, y > 0.0);
    let delta = min(vec2<f32>(half.y) - corner - vec2<f32>(abs(y)), vec2<f32>(0.0));
    let curved = vec2<f32>(half.x) - corner + sqrt(max(vec2<f32>(0.0), corner * corner - delta * delta));
    let integral = 0.5 + 0.5 * erf2((x + vec2<f32>(-curved.y, curved.x)) * (sqrt(0.5) / sigma));
    return integral.y - integral.x;
}

fn box_shadow(p: vec2<f32>, half: vec2<f32>, sigma: f32, radii: vec4<f32>) -> f32 {
    let start = clamp(-3.0 * sigma, p.y - half.y, p.y + half.y);
    let end = clamp(3.0 * sigma, p.y - half.y, p.y + half.y);
    let step = (end - start) / 4.0;
    var y = start + step * 0.5;
    var v = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        let g = exp(-(y * y) / (2.0 * sigma * sigma)) / (sqrt(2.0 * 3.14159265) * sigma);
        v = v + shadow_row(p.x, p.y - y, sigma, radii, half) * g * step;
        y = y + step;
    }
    return v;
}

// Continuous Apple-style squircle SDF: gentle p=2.7 superellipse for cards/panes, blending
// smoothly to a true circular arc (p=2.0) by rad >= 0.95 * min_half so pills/switches stay round.
fn sdf_rrect(p: vec2<f32>, half_size: vec2<f32>, r: f32, squircle: bool) -> f32 {
    let min_half = min(half_size.x, half_size.y);
    let rad = min(r, min_half);
    let q = abs(p) - (half_size - vec2<f32>(rad));
    let qp = max(q, vec2<f32>(0.0));
    var outer: f32;
    if (squircle && rad > 1.5 && rad < min_half * 0.95 && qp.x > 0.0 && qp.y > 0.0) {
        let ratio = rad / max(min_half, 1e-4);
        let exp_p = mix(2.7, 2.0, smoothstep(0.55, 0.95, ratio));
        let n = qp / rad;
        outer = pow(pow(n.x, exp_p) + pow(n.y, exp_p), 1.0 / exp_p) * rad;
    } else {
        outer = length(qp);
    }
    return outer + min(max(q.x, q.y), 0.0) - rad;
}

// Selects the quadrant corner radius for p from (TL, TR, BR, BL) = (x, y, z, w).
fn quad_corner_radius(p: vec2<f32>, r: vec4<f32>) -> f32 {
    let pair = select(r.xw, r.yz, p.x > 0.0);
    return max(select(pair.x, pair.y, p.y > 0.0), 0.0);
}

// Jimenez interleaved gradient noise (sub-LSB triangular dither against 8-bit banding).
fn ign_dither(pixel_pos: vec2<f32>) -> f32 {
    let n = fract(52.9829189 * fract(dot(pixel_pos, vec2<f32>(0.06711056, 0.00583715))));
    return (n - 0.5) / 255.0;
}

fn dithered(pixel_pos: vec2<f32>, premul: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(max(premul.rgb + ign_dither(pixel_pos) * premul.a, vec3<f32>(0.0)), premul.a);
}

struct QuadVOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) pt: vec2<f32>,
    @location(1) @interpolate(flat) iid: u32,
    @location(2) @interpolate(flat) fill: vec4<f32>,
    @location(3) @interpolate(flat) second_ink: vec4<f32>,
    // Termy: the box and its border's width on whole pixels.
    @location(4) @interpolate(flat) rect: vec4<f32>,
    @location(5) @interpolate(flat) border: f32,
}

@vertex
fn quad_vs(@builtin(vertex_index) vid: u32, @builtin(instance_index) iid: u32) -> QuadVOut {
    let q = quads[iid];
    let sh = f16x4(q.shadow);
    // Only a plain rect casts a shadow: a glass quad keeps its rim light in the shadow lanes.
    let pad = select(1.5, sh.x * 2.4 + abs(sh.y) + 2.0, q.kind == 0u && sh.x > 0.01 && sh.w > 0.001);
    let rect = on_pixels(q.rect);
    let lo = rect.xy - vec2<f32>(pad);
    let hi = rect.xy + rect.zw + vec2<f32>(pad);
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(lo.x, lo.y), vec2<f32>(hi.x, lo.y), vec2<f32>(lo.x, hi.y),
        vec2<f32>(hi.x, lo.y), vec2<f32>(hi.x, hi.y), vec2<f32>(lo.x, hi.y),
    );
    var out: QuadVOut;
    out.pt = corners[vid];
    out.pos = to_ndc(out.pt);
    out.iid = iid;
    out.fill = ink(q.fill);
    out.second_ink = ink(q.second_ink);
    out.rect = rect;
    out.border = line_width(f16x4(q.border).x);
    return out;
}

@fragment
fn quad_fs(in: QuadVOut) -> @location(0) vec4<f32> {
    let q = quads[in.iid];
    let fill = in.fill;
    let aa = 0.5 / max(u.scale, 1.0);
    var clip_cov = 1.0;
    if ((q.flags & 32u) != 0u) {
        let cslot = q.flags >> 16u;
        if (cslot >= arrayLength(&clips)) { discard; }
        clip_cov = clip_coverage(clips[cslot], in.pt, aa);
        if (clip_cov <= 0.0005) { discard; }
    } else if (clipped(q.clip, in.pt)) {
        discard;
    }
    let half_sz = in.rect.zw * 0.5;
    let p = in.pt - (in.rect.xy + half_sz);
    let r4 = f16x4(q.radii);
    let rad = quad_corner_radius(p, r4);
    let max_rad = max(max(r4.x, r4.y), max(r4.z, r4.w));
    let d = sdf_rrect(p, half_sz, rad, (q.flags & 1u) != 0u);
    // Sharp axis-aligned rectangles (panes, 1px hairlines, scrims) use exact coverage so adjacent
    // opaque panes keep alpha 1.0 with no translucent AA seams.
    var fill_cov = clamp(0.5 - d / (2.0 * aa), 0.0, 1.0);
    if (max_rad <= 0.01) {
        fill_cov = select(0.0, 1.0, abs(p.x) <= half_sz.x && abs(p.y) <= half_sz.y);
    }
    // Vibrancy hole (kind 1): handled via vibrancy_fs + vibrancy_pso; discard zero-cov fallback here.
    if (q.kind == 1u) {
        let vc = fill_cov * clip_cov;
        if (vc <= 0.0005) { discard; }
        return fill * vc;
    }
    // Radial Gaussian glow (kind 4): rect = center/half-extents, fill = peak premul sRGB, shadow.x = sigma.
    if (q.kind == 4u) {
        let ur = p / max(half_sz, vec2<f32>(1e-4));
        let d2 = dot(ur, ur);
        if (d2 >= 1.0) { discard; }
        let s0 = f16x4(q.shadow).x;
        let sigma = select(0.45, s0, s0 > 0.01);
        let k = 0.5 / (sigma * sigma);
        let edge = exp(-k);
        let fall = clamp((exp(-k * d2) - edge) / max(1.0 - edge, 1e-5), 0.0, 1.0) * (1.0 - d2);
        let out_col = fill * (fall * clip_cov);
        if (out_col.a <= 0.0005) { discard; }
        return dithered(in.pos.xy, out_col);
    }
    // Glass (kind 2 a surface, kind 3 a pill), lit as mac/shaders.metal.inc lights it. border: rim width,
    // glow spread, glow strength; shadow: rim sheen, corner catch-light, top-down wash.
    if (q.kind == 2u || q.kind == 3u) {
        if (fill_cov <= 0.0005) { discard; }
        let rim = f16x4(q.border);
        let lit = f16x4(q.shadow);
        let rim_ink = in.second_ink;
        let pill = q.kind == 3u;
        // A C-infinity smooth two-sided outward normal inside the rounded rect (max_rad prevents midline steps on asymmetric radii).
        let k = min(vec2<f32>(max(max_rad * 1.25, 12.0)), max(half_sz * 0.85, vec2<f32>(2.0)));
        let d_pos = max(half_sz - p, vec2<f32>(0.0));
        let d_neg = max(half_sz + p, vec2<f32>(0.0));
        let raw_n = exp(-d_pos / k) - exp(-d_neg / k);
        let n = raw_n / sqrt(dot(raw_n, raw_n) + 0.015);
        let top_light = clamp(-n.y, 0.0, 1.0);
        let bot_bounce = clamp(n.y, 0.0, 1.0);
        let diag_tl = pow(clamp(dot(n, normalize(vec2<f32>(-0.65, -0.76))), 0.0, 1.0), 2.1);
        let diag_br = pow(clamp(dot(n, normalize(vec2<f32>(0.65, 0.76))), 0.0, 1.0), 2.4);
        // The highlight takes the rim's hue at full brightness: white when the rim is neutral.
        var hi = vec3<f32>(1.0);
        if (rim_ink.w > 0.0005) {
            let unpre = clamp(rim_ink.rgb / max(rim_ink.w, 0.0005), vec3<f32>(0.0), vec3<f32>(1.0));
            hi = unpre / max(max(unpre.r, unpre.g), max(unpre.b, 0.001));
        }
        var col = fill * fill_cov;
        if (lit.z > 0.0005) {
            let ny = clamp((in.pt.y - in.rect.y) / max(in.rect.w, 1.0), 0.0, 1.0);
            let sheen = exp(-ny * 5.2) * lit.z * fill_cov;
            col = vec4<f32>(col.rgb + hi * sheen, clamp(col.a + sheen * 0.4, 0.0, 1.0));
        }
        if (rim.z > 0.0005) {
            let fresnel = exp(-max(-d, 0.0) / (max(rim.y, 1.0) * 0.36)) * fill_cov;
            let dir_w = select(0.72 + 0.28 * top_light + 0.14 * bot_bounce + lit.y * (0.25 * diag_tl + 0.18 * diag_br), 0.45 + 0.65 * top_light, pill);
            let g = fresnel * rim.z * dir_w;
            let gc = vec4<f32>(hi * g, clamp(g * 0.82, 0.0, 0.88));
            col = gc + col * (1.0 - gc.a);
        }
        let ring = clamp(fill_cov - clamp(0.5 - (d + max(rim.x, 0.5)) / (2.0 * aa), 0.0, 1.0), 0.0, 1.0);
        if (ring > 0.0005 && rim_ink.w > 0.0005) {
            let rim_w = select(0.45 + 0.55 * top_light + 0.25 * bot_bounce + lit.x * (0.35 * diag_tl + 0.22 * diag_br), 0.30 + 0.85 * top_light, pill);
            var bc = rim_ink * (ring * rim_w);
            if ((q.flags & 16u) == 0u && rim.w > 0.0005) {
                let prism = rim.w * ring * (0.35 + 0.65 * (diag_tl + diag_br));
                let disp = vec3<f32>(clamp(-n.x, 0.0, 1.0), clamp(abs(n.y), 0.0, 1.0) * 0.5, clamp(n.x, 0.0, 1.0));
                bc = vec4<f32>(bc.rgb + disp * (prism * 0.35), bc.a);
            }
            col = bc + col * (1.0 - clamp(bc.a, 0.0, 1.0));
        }
        col = col * clip_cov;
        if (col.a <= 0.0005) { discard; }
        return dithered(in.pos.xy, col);
    }
    // Rounded 2-stop linear gradient (kind 5): fill -> second_ink, shadow.x > 0.5 vertical,
    // border.x + shadow.y optional inner rim.
    if (q.kind == 5u) {
        if (fill_cov <= 0.0005) { discard; }
        let gsh = f16x4(q.shadow);
        let tx = clamp((in.pt.x - in.rect.x) / max(in.rect.z, 1.0), 0.0, 1.0);
        let ty = clamp((in.pt.y - in.rect.y) / max(in.rect.w, 1.0), 0.0, 1.0);
        let t = select(tx, ty, gsh.x > 0.5);
        let grad = mix(fill, in.second_ink, t);
        var ra = 0.0;
        if (in.border > 0.01 && gsh.y > 0.001) {
            let ring = clamp(fill_cov - clamp(0.5 - (d + in.border) / (2.0 * aa), 0.0, 1.0), 0.0, 1.0);
            ra = clamp(gsh.y * ring, 0.0, 1.0);
        }
        let gcol = (vec4<f32>(ra, ra, ra, ra) + grad * max(fill_cov - ra, 0.0)) * clip_cov;
        if (gcol.a <= 0.0005) { discard; }
        return dithered(in.pos.xy, gcol);
    }
    // Termy: shadow, fill and border composite as in Rune. The blur is twice the Gaussian's sigma.
    let shadow = f16x4(q.shadow);
    var under = 0.0;
    if (shadow.x > 0.01 && shadow.w > 0.001) {
        let sp = (p - vec2<f32>(0.0, shadow.y)) * u.scale;
        let radii = min(max(r4, vec4<f32>(0.0)), vec4<f32>(min(half_sz.x, half_sz.y))) * u.scale;
        under = box_shadow(sp, half_sz * u.scale, max(shadow.x * 0.5 * u.scale, 0.01), radii) * shadow.w;
    }
    let bw = in.border;
    let edge = in.second_ink;
    var over = fill * fill_cov;
    if (bw > 0.01 && edge.a > 0.001) {
        // The fill runs under the border to the outer edge, but only halfway under an opaque one on
        // a rounded box, so no fill fringes the soft outer edge.
        let ring = max(fill_cov - clamp(0.5 - (d + bw) / (2.0 * aa), 0.0, 1.0), 0.0);
        let shrink = max_rad > 0.01 && edge.a > 0.999;
        let fill_under = select(fill_cov, clamp(0.5 - (d + bw * 0.5) / (2.0 * aa), 0.0, 1.0), shrink);
        over = edge * ring + fill * (fill_under * (1.0 - edge.a * ring));
    } else if (under == 0.0 && fill.a < 1.0) {
        over = to_bytes(over * clip_cov);
        if (over.a <= 0.0) { discard; }
        return over;
    }
    let out_col = (over + vec4<f32>(0.0, 0.0, 0.0, under * (1.0 - over.a))) * clip_cov;
    if (out_col.a <= 0.0005) { discard; }
    return out_col;
}

// Vibrancy hole punch (kind 1): clears premultiplied RGB and alpha by (1 - fill_cov) under
// vibrancy_pso (Zero, OneMinusSrcAlpha) so whatever lies behind the surface shows through cleanly.
@fragment
fn vibrancy_fs(in: QuadVOut) -> @location(0) vec4<f32> {
    let q = quads[in.iid];
    let aa = 0.5 / max(u.scale, 1.0);
    var clip_cov = 1.0;
    if ((q.flags & 32u) != 0u) {
        let cslot = q.flags >> 16u;
        if (cslot >= arrayLength(&clips)) { discard; }
        clip_cov = clip_coverage(clips[cslot], in.pt, aa);
        if (clip_cov <= 0.0005) { discard; }
    } else if (clipped(q.clip, in.pt)) {
        discard;
    }
    let half_sz = in.rect.zw * 0.5;
    let p = in.pt - (in.rect.xy + half_sz);
    let r4 = f16x4(q.radii);
    let rad = quad_corner_radius(p, r4);
    let max_rad = max(max(r4.x, r4.y), max(r4.z, r4.w));
    let d = sdf_rrect(p, half_sz, rad, (q.flags & 1u) != 0u);
    var fill_cov = clamp(0.5 - d / (2.0 * aa), 0.0, 1.0);
    if (max_rad <= 0.01) {
        fill_cov = select(0.0, 1.0, abs(p.x) <= half_sz.x && abs(p.y) <= half_sz.y);
    }
    fill_cov = fill_cov * clip_cov;
    if (fill_cov <= 0.0005) { discard; }
    return vec4<f32>(0.0, 0.0, 0.0, fill_cov);
}

struct GlyphVOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) pt: vec2<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) clip_ix: u32,
    // The pixel's place in the glyph's bitmap, in texels from its top left.
    @location(4) cell: vec2<f32>,
    // How far right of and below the pixel grid the glyph sits, 0..1 pixels: zero for text at rest.
    @location(5) @interpolate(flat) frac: vec2<f32>,
    @location(6) @interpolate(flat) size: vec2<f32>,
    @location(7) @interpolate(flat) exponent: f32,
    // Termy: how much wider than its bitmap the glyph is drawn, and the bitmap's first texel. Above 1,
    // cell counts texels across and pixels down.
    @location(8) @interpolate(flat) stretch: f32,
    @location(9) @interpolate(flat) first: vec2<i32>,
}

// Corner vid of the two triangles (0,0) (1,0) (0,1) and (1,0) (1,1) (0,1) covering a unit square.
fn unit_quad(vid: u32) -> vec2<f32> {
    return vec2<f32>(f32((0x1Au >> vid) & 1u), f32((0x34u >> vid) & 1u));
}

@vertex
fn glyph_vs(@builtin(vertex_index) vid: u32, @builtin(instance_index) iid: u32) -> GlyphVOut {
    let g = glyphs[iid];
    let o = unit_quad(vid);
    // Text at rest sits on whole pixels, where px0 is g.pos and frac and grow are zero. A run in
    // motion (TextRun.shift) sits between pixels: its quad stays on the grid, a pixel wider and
    // taller, and glyph_fs moves the coverage by frac inside it.
    let px0 = floor(g.pos);
    let frac = g.pos - px0;
    let grow = ceil(frac);
    let sz = unpack2x16float(g.size);
    let uvs = unpack2x16float(g.uv_size);
    var out: GlyphVOut;
    out.cell = o * sz + o * grow;
    out.pt = (px0 + out.cell) / max(u.scale, 1e-4);
    out.pos = to_ndc(out.pt);
    out.uv = unpack2x16float(g.uv_pos) + o * uvs + o * grow * (uvs / max(sz, vec2<f32>(1.0)));
    out.color = ink(g.color);
    out.exponent = text_exponent(out.color);
    out.clip_ix = g.clip_ix;
    out.frac = frac;
    out.size = sz;
    let dims = select(vec2<f32>(textureDimensions(atlas)), vec2<f32>(textureDimensions(color_atlas)), (g.clip_ix >> 30u) == 3u);
    let bitmap = round(uvs * dims);
    out.stretch = sz.x / max(bitmap.x, 1.0);
    out.first = vec2<i32>(round(unpack2x16float(g.uv_pos) * dims));
    if (out.stretch > 1.001) {
        // Half a texel spreads past each side.
        let spill = 0.5 * out.stretch + 1.0;
        let across = mix(-spill, sz.x + spill, o.x);
        out.cell = vec2<f32>(across / out.stretch, o.y * sz.y);
        out.size = bitmap;
        out.pt = (g.pos + vec2<f32>(across, out.cell.y)) / max(u.scale, 1e-4);
        out.pos = to_ndc(out.pt);
    }
    return out;
}

// One texel of a glyph as it is drawn at its own width, nothing outside its bitmap.
fn glyph_texel(in: GlyphVOut, x: i32, y: i32) -> vec4<f32> {
    if (x < 0 || x >= i32(in.size.x) || y < 0 || y >= i32(in.size.y)) { return vec4<f32>(0.0); }
    let at = in.first + vec2<i32>(x, y);
    if ((in.clip_ix >> 30u) == 3u) {
        let c = textureLoad(color_atlas, at, 0);
        return vec4<f32>(c.rgb * c.a, c.a) * in.color.a;
    }
    let cov = textureLoad(atlas, at, 0).r;
    if (cov <= 0.0) { return vec4<f32>(0.0); }
    return in.color * pow(cov, in.exponent);
}

// Rune's text gamma on Linux (coverage_exponent): coverage to a power that falls from 1.02 for black
// text to 0.83 for white, by the luma of the encoded colour.
fn text_exponent(c: vec4<f32>) -> f32 {
    let luma = clamp(dot(c.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) / max(c.a, 1e-6), 0.0, 1.0);
    return mix(1.02, 0.83, luma);
}

@fragment
fn glyph_fs(in: GlyphVOut) -> @location(0) vec4<f32> {
    var coverage_scale = 1.0;
    let pol = in.clip_ix >> 30u;
    let slot = in.clip_ix & 0xFFFFu;
    if (slot < arrayLength(&clips)) {
        let cr = clips[slot];
        let cc = clip_coverage(cr, in.pt, 0.5 / max(u.scale, 1.0));
        if (cc <= 0.0005) { discard; }
        coverage_scale = cc;
        let box = cr.rect;
        let feather = (in.clip_ix >> 16u) & 0x3FFFu;
        if (feather != 0u) {
            let edge = min(in.pt.y - box.y, box.y + box.w - in.pt.y);
            coverage_scale = coverage_scale * clamp(edge * (64.0 / f32(feather)), 0.0, 1.0);
        }
    }
    if (in.stretch > 1.001) {
        // Rune draws the row at its own width and stretches the picture with linear filtering.
        let x = in.cell.x - 0.5;
        let left = i32(floor(x));
        let y = i32(floor(in.cell.y));
        let c = mix(glyph_texel(in, left, y), glyph_texel(in, left + 1, y), fract(x)) * coverage_scale;
        if (c.a <= 0.0005) { discard; }
        return c;
    }
    if (pol == 3u) {
        let c = textureSampleLevel(color_atlas, atlas_samp, in.uv, 0.0);
        let a = c.a * in.color.a * coverage_scale;
        if (a <= 0.002) { discard; }
        return vec4<f32>(c.rgb * a, a);
    }
    var cov = textureSampleLevel(atlas, atlas_samp, in.uv, 0.0).r;
    if (in.frac.x > 0.0 || in.frac.y > 0.0) {
        // The glyph is frac of a pixel right of and below this pixel grid, so each pixel takes its
        // own texel and the ones to the left and above, weighted by frac: the bitmap moved by a
        // fraction of a pixel. A texel outside the glyph's own bitmap counts as empty, whatever
        // the atlas holds there.
        let texel = 1.0 / vec2<f32>(textureDimensions(atlas));
        let here = step(in.cell, in.size);
        let back = step(vec2<f32>(1.0), in.cell);
        let c00 = cov * here.x * here.y;
        let c10 = textureSampleLevel(atlas, atlas_samp, in.uv - vec2<f32>(texel.x, 0.0), 0.0).r * back.x * here.y;
        let c01 = textureSampleLevel(atlas, atlas_samp, in.uv - vec2<f32>(0.0, texel.y), 0.0).r * here.x * back.y;
        let c11 = textureSampleLevel(atlas, atlas_samp, in.uv - texel, 0.0).r * back.x * back.y;
        cov = mix(mix(c00, c10, in.frac.x), mix(c01, c11, in.frac.x), in.frac.y);
    }
    if (cov <= 0.002) { discard; }
    return to_bytes(in.color * (pow(cov, in.exponent) * coverage_scale));
}

struct StrokeVOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) pt: vec2<f32>,
    @location(1) @interpolate(flat) iid: u32,
    @location(2) @interpolate(flat) ink: vec4<f32>,
}

// One stroke instance covers its curve's bounding box plus a point of feather; the fragment shader
// keeps only what lies within half_width of the centre line and inside the arc window.
@vertex
fn stroke_vs(@builtin(vertex_index) vid: u32, @builtin(instance_index) iid: u32) -> StrokeVOut {
    let s = strokes[iid];
    let pad = s.end_w.z + 2.0;
    var lo: vec2<f32>;
    var hi: vec2<f32>;
    if (s.info.w == 2u) {
        let r = s.end_w.x + pad;
        lo = s.ctrl.xy - vec2<f32>(r);
        hi = s.ctrl.xy + vec2<f32>(r);
    } else {
        lo = min(s.ctrl.xy, min(s.ctrl.zw, s.end_w.xy)) - vec2<f32>(pad);
        hi = max(s.ctrl.xy, max(s.ctrl.zw, s.end_w.xy)) + vec2<f32>(pad);
    }
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(lo.x, lo.y), vec2<f32>(hi.x, lo.y), vec2<f32>(lo.x, hi.y),
        vec2<f32>(hi.x, lo.y), vec2<f32>(hi.x, hi.y), vec2<f32>(lo.x, hi.y),
    );
    var out: StrokeVOut;
    out.pt = corners[vid];
    out.pos = to_ndc(out.pt);
    out.iid = iid;
    out.ink = ink(s.ink);
    return out;
}

fn bezier_at(p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>, t: f32) -> vec2<f32> {
    let m = 1.0 - t;
    return m * m * p0 + 2.0 * m * t * p1 + t * t * p2;
}

// The t on a quadratic Bezier nearest p, by five Newton steps from the midpoint.
fn bezier_t(p: vec2<f32>, p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>) -> f32 {
    var t = 0.5;
    for (var i = 0; i < 5; i = i + 1) {
        let m = 1.0 - t;
        let db = 2.0 * m * (p1 - p0) + 2.0 * t * (p2 - p1);
        t = clamp(t - dot(bezier_at(p0, p1, p2, t) - p, db) / (dot(db, db) + 1e-5), 0.0, 1.0);
    }
    return t;
}

// Antiderivative of sqrt(u^2 + d2) for exact quadratic Bezier arc length (factor of 2 cancels).
fn bezier_speed_int(x: f32, d2: f32, eps: f32) -> f32 {
    let r = sqrt(x * x + d2);
    var lt = 0.0;
    if (d2 > eps) {
        lt = d2 * sign(x) * log(max((abs(x) + r) / sqrt(d2), 1.0));
    }
    return 0.5 * (x * r + lt);
}

// Half-arc-length integral int_0^t |a + x*b| dx where a = p1 - p0, b = p0 - 2*p1 + p2.
fn bezier_arc_len(a: vec2<f32>, b: vec2<f32>, t: f32) -> f32 {
    let c2 = dot(a, a);
    let a2 = dot(b, b);
    if (a2 <= 1e-4 * c2) { return t * length(a + (0.5 * t) * b); }
    let sa = sqrt(a2);
    let u0 = dot(a, b) / sa;
    let u1 = u0 + sa * t;
    let d2 = max(c2 - u0 * u0, 0.0);
    let eps = 1e-10 * max(c2, a2);
    return max((bezier_speed_int(u1, d2, eps) - bezier_speed_int(u0, d2, eps)) / sa, 0.0);
}

// Safeguarded Newton inversion of normalized arc length s_norm in (0, 1) to parameter t.
fn bezier_t_for_s(a: vec2<f32>, b: vec2<f32>, total: f32, s_norm: f32) -> f32 {
    if (s_norm <= 0.0 || s_norm >= 1.0 || total <= 1e-6) { return s_norm; }
    let goal = s_norm * total;
    var lo = 0.0;
    var hi = 1.0;
    var t = s_norm;
    for (var i = 0; i < 6; i = i + 1) {
        let err = bezier_arc_len(a, b, t) - goal;
        if (abs(err) <= 1e-5 * total) { return t; }
        if (err < 0.0) { lo = t; } else { hi = t; }
        let spd = length(a + t * b);
        let mid = 0.5 * (lo + hi);
        let cand = select(mid, t - err / spd, spd > 1e-5);
        t = select(mid, cand, cand > lo && cand < hi);
    }
    return t;
}

@fragment
fn stroke_fs(in: StrokeVOut) -> @location(0) vec4<f32> {
    let s = strokes[in.iid];
    // Termy: soft over one pixel, and a line thinner than a pixel is a fainter pixel, as in Rune.
    let aa = 1.0 / max(u.scale, 1.0);
    let hw = max(s.end_w.z, 0.5 * aa);
    let weight = min(2.0 * s.end_w.z / aa, 1.0);
    let len = s.end_w.w;
    var clip_cov = 1.0;
    let cix = s.info.x;
    if (cix != 0xFFFFFFFFu && cix < arrayLength(&clips)) {
        clip_cov = clip_coverage(clips[cix], in.pt, 0.5 / max(u.scale, 1.0));
        if (clip_cov <= 0.0005) { discard; }
    }
    let p = in.pt;
    let arc = f16x4(s.arc);
    let s0 = arc.x;
    let s1 = arc.y;
    let feather = arc.z;
    let period = arc.w;
    let dashed = (s.info.z & 16u) != 0u && period > 0.01;
    let is_arc = s.info.w == 2u;
    let a0 = s.ctrl.z;
    let sweep = s.ctrl.w - a0;
    var d: f32;
    var t: f32;
    if (is_arc) {
        // Where p falls along the swept angle, as a fraction of the sweep. Wrapping forward into
        // [0, 2*pi), or back into (-2*pi, 0] when the sweep runs the other way, keeps a sweep past
        // 180 degrees whole. WGSL's float % truncates like C's fmod.
        let v = p - s.ctrl.xy;
        d = abs(length(v) - s.end_w.x);
        var ang = a0;
        if (dot(v, v) >= 1e-12) { ang = atan2(v.y, v.x); }
        var rel = (ang - a0) % 6.2831853;
        if (sweep >= 0.0) {
            if (rel < 0.0) { rel = rel + 6.2831853; }
        } else if (rel > 0.0) {
            rel = rel - 6.2831853;
        }
        t = select(rel / sweep, 0.0, sweep == 0.0);
    } else {
        t = bezier_t(p, s.ctrl.xy, s.ctrl.zw, s.end_w.xy);
        d = length(p - bezier_at(s.ctrl.xy, s.ctrl.zw, s.end_w.xy, t));
    }
    var use_arc_len = false;
    var ba = vec2<f32>(0.0);
    var bb = vec2<f32>(0.0);
    var bez_total = 0.0;
    let t_raw = t;
    if (!is_arc && (s0 > 0.0 || s1 < 1.0 || feather > 0.01 || dashed)) {
        let p0 = s.ctrl.xy;
        let p1 = s.ctrl.zw;
        let p2 = s.end_w.xy;
        ba = p1 - p0;
        bb = p0 - 2.0 * p1 + p2;
        if (dot(bb, bb) > 1e-4 * dot(ba, ba)) {
            bez_total = bezier_arc_len(ba, bb, 1.0);
            if (bez_total > 1e-6) {
                use_arc_len = true;
                if (t_raw <= 0.0) {
                    t = 0.0;
                } else if (t_raw >= 1.0) {
                    t = 1.0;
                } else {
                    t = clamp(bezier_arc_len(ba, bb, t_raw) / bez_total, 0.0, 1.0);
                }
            }
        }
    }
    // A round cap is a disc of the half width at each end of the visible window, so its distance
    // folds in before the window discards anything, and only the ends the window shows get a cap.
    if ((s.info.z & 1u) != 0u) {
        var e0: vec2<f32>;
        var e1: vec2<f32>;
        if (is_arc) {
            let r = s.end_w.x;
            e0 = s.ctrl.xy + r * vec2<f32>(cos(a0 + sweep * s0), sin(a0 + sweep * s0));
            e1 = s.ctrl.xy + r * vec2<f32>(cos(a0 + sweep * s1), sin(a0 + sweep * s1));
        } else {
            let t0 = select(s0, bezier_t_for_s(ba, bb, bez_total, s0), use_arc_len);
            let t1 = select(s1, bezier_t_for_s(ba, bb, bez_total, s1), use_arc_len);
            e0 = bezier_at(s.ctrl.xy, s.ctrl.zw, s.end_w.xy, t0);
            e1 = bezier_at(s.ctrl.xy, s.ctrl.zw, s.end_w.xy, t1);
        }
        let d0 = length(p - e0);
        let d1 = length(p - e1);
        let cap_d = min(d0, d1);
        if (t < s0 || t > s1) {
            if (cap_d > hw + aa) { discard; }
            d = cap_d;
            t = select(s1, s0, d0 <= d1);
        } else {
            d = min(d, cap_d);
        }
    } else {
        if (t < s0 || t > s1) { discard; }
        if (!is_arc) {
            let p0 = s.ctrl.xy;
            let p1 = s.ctrl.zw;
            let p2 = s.end_w.xy;
            if (s0 <= 0.0 && t_raw <= 0.0) {
                var tg0 = p1 - p0;
                if (dot(tg0, tg0) < 1e-8) { tg0 = p2 - p0; }
                if (dot(p - p0, tg0) < 0.0) { discard; }
            }
            if (s1 >= 1.0 && t_raw >= 1.0) {
                var tg1 = p2 - p1;
                if (dot(tg1, tg1) < 1e-8) { tg1 = p2 - p0; }
                if (dot(p - p2, tg1) > 0.0) { discard; }
            }
        }
    }
    let cov = clamp((hw + 0.5 * aa - d) / aa, 0.0, 1.0) * weight * clip_cov;
    if (cov <= 0.002) { discard; }
    var fade = 1.0;
    if (feather > 0.01) {
        let span = max(len * u.scale, 1e-3);
        fade = clamp((t - s0) * span / feather, 0.0, 1.0);
        fade = fade * fade;
    }
    if (dashed) {
        let duty = f32(s.info.y) / 255.0;
        if (fract(t * len / period) > duty) { discard; }
    }
    let a = in.ink.a * cov * fade;
    if (a <= 0.0005) { discard; }
    var out_col = vec4<f32>(in.ink.rgb * cov * fade, a);
    if (feather > 0.01) {
        out_col = dithered(in.pos.xy, out_col);
    }
    return out_col;
}

struct ImageVOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) pt: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) iid: u32,
    @location(3) @interpolate(flat) tint: vec4<f32>,
}

// One image instance is its rect as two triangles, its texture coordinates spread across it.
@vertex
fn image_vs(@builtin(vertex_index) vid: u32, @builtin(instance_index) iid: u32) -> ImageVOut {
    let m = images[iid];
    let o = unit_quad(vid);
    var out: ImageVOut;
    out.pt = m.rect.xy + o * m.rect.zw;
    out.pos = to_ndc(out.pt);
    out.uv = mix(m.uv.xy, m.uv.zw, o);
    out.iid = iid;
    out.tint = ink(m.tint);
    return out;
}

// The texture holds straight-alpha sRGB. Each texel is premultiplied before filtering, so a clear
// neighbour does not darken an edge.
fn image_texel(t: vec2<i32>) -> vec4<f32> {
    let hi = vec2<i32>(textureDimensions(image_tex)) - vec2<i32>(1);
    let c = textureLoad(image_tex, clamp(t, vec2<i32>(0), hi), 0);
    return vec4<f32>(c.rgb * c.a, c.a);
}

fn image_sample(uv: vec2<f32>) -> vec4<f32> {
    let p = uv * vec2<f32>(textureDimensions(image_tex)) - vec2<f32>(0.5);
    let f = fract(p);
    let t = vec2<i32>(floor(p));
    return mix(mix(image_texel(t), image_texel(t + vec2<i32>(1, 0)), f.x),
               mix(image_texel(t + vec2<i32>(0, 1)), image_texel(t + vec2<i32>(1, 1)), f.x), f.y);
}

@fragment
fn image_fs(in: ImageVOut) -> @location(0) vec4<f32> {
    let m = images[in.iid];
    var clip_cov = 1.0;
    if ((m.flags & 32u) != 0u) {
        let cslot = m.flags >> 16u;
        if (cslot >= arrayLength(&clips)) { discard; }
        clip_cov = clip_coverage(clips[cslot], in.pt, 0.5 / max(u.scale, 1.0));
        if (clip_cov <= 0.0005) { discard; }
    } else if (clipped(m.clip, in.pt)) {
        discard;
    }
    let out_col = image_sample(in.uv) * in.tint * clip_cov;
    if (out_col.a <= 0.0005) { discard; }
    return out_col;
}

// Termy: triangles as Rune's shader draws them. An edge is antialiased unless its TRI_SHARP_*
// flag is set: a sharp edge is shared with a neighbour, and exactly one of the two owns each pixel.
@group(0) @binding(8) var<storage, read> triangles: array<TriInst>;

// Signed distance from p to the edge a->b, positive on the side c lies on.
fn tri_edge(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> f32 {
    let e = b - a;
    let n = vec2<f32>(-e.y, e.x) / max(length(e), 1e-6);
    return dot(p - a, n) * select(-1.0, 1.0, dot(c - a, n) >= 0.0);
}

// Whether p is on c's side of a-b. The endpoints go in a fixed order, so both triangles on the
// edge compute the same number with opposite signs.
fn tri_owns(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> bool {
    let swap = a.x > b.x || (a.x == b.x && a.y > b.y);
    let lo = select(a, b, swap);
    let e = select(b, a, swap) - lo;
    let side = e.x * (c.y - lo.y) - e.y * (c.x - lo.x);
    let v = e.x * (p.y - lo.y) - e.y * (p.x - lo.x);
    if (side > 0.0) { return v >= 0.0; }
    return v < 0.0;
}

// Past its ends the edge cuts hard, so a neighbour's pixels are not shaded through.
fn tri_edge_cov(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, sharp: bool) -> f32 {
    if (sharp) { return select(0.0, 1.0, tri_owns(p, a, b, c)); }
    let d = tri_edge(p, a, b, c);
    let e = b - a;
    let t = dot(p - a, e) / max(dot(e, e), 1e-6);
    if (t < 0.0 || t > 1.0) { return select(0.0, 1.0, d >= 0.0); }
    return clamp(d + 0.5, 0.0, 1.0);
}

struct TriVOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) pt: vec2<f32>,
    @location(1) @interpolate(flat) iid: u32,
    @location(2) @interpolate(flat) ink_a: vec4<f32>,
    @location(3) @interpolate(flat) ink_b: vec4<f32>,
    @location(4) @interpolate(flat) ink_c: vec4<f32>,
}

// The triangle's bounding box and a point and a half around it, for the soft half of each edge.
@vertex
fn tri_vs(@builtin(vertex_index) vid: u32, @builtin(instance_index) iid: u32) -> TriVOut {
    let t = triangles[iid];
    let lo = min(t.a, min(t.b, t.c)) - vec2<f32>(1.5);
    let hi = max(t.a, max(t.b, t.c)) + vec2<f32>(1.5);
    var out: TriVOut;
    out.pt = mix(lo, hi, unit_quad(vid));
    out.pos = to_ndc(out.pt);
    out.iid = iid;
    out.ink_a = ink(t.ink_a);
    out.ink_b = ink(t.ink_b);
    out.ink_c = ink(t.ink_c);
    return out;
}

@fragment
fn tri_fs(in: TriVOut) -> @location(0) vec4<f32> {
    let t = triangles[in.iid];
    var clip_cov = 1.0;
    let slot = t.info.x & 0xffffu;
    if (t.info.x != 0xffffffffu && slot < arrayLength(&clips)) {
        clip_cov = clip_coverage(clips[slot], in.pt, 0.5 / max(u.scale, 1.0));
        if (clip_cov <= 0.0005) { discard; }
    }
    let p = in.pos.xy;
    let a = t.a * u.scale;
    let b = t.b * u.scale;
    let c = t.c * u.scale;
    let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if (abs(area) < 1e-5) { discard; }
    let flags = t.info.y;
    let cov = tri_edge_cov(p, a, b, c, (flags & 8u) != 0u)
        * tri_edge_cov(p, b, c, a, (flags & 16u) != 0u)
        * tri_edge_cov(p, c, a, b, (flags & 32u) != 0u) * clip_cov;
    if (cov <= 0.0005) { discard; }
    // Barycentric weights, held inside the triangle for the soft pixels just outside it.
    let wa = ((c.x - b.x) * (p.y - b.y) - (c.y - b.y) * (p.x - b.x)) / area;
    let wc = ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)) / area;
    var w = max(vec3<f32>(wa, 1.0 - wa - wc, wc), vec3<f32>(0.0));
    w = w / max(w.x + w.y + w.z, 1e-6);
    return (in.ink_a * w.x + in.ink_b * w.y + in.ink_c * w.z) * cov;
}
