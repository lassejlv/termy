// Owned Metal shaders for ui (libs/ui/mac/shaders.metal.inc):
// - Instanced 80-byte QuadInst: continuous squircle corners, crisp 1px borders,
//   Wallace analytical Gaussian box shadows (polynomial erf), rounded clip, Jimenez dither.
// - Instanced 32-byte GlyphInst: CoreText R8 4-subpixel-bin atlas with linear-premultiplied blend,
//   a run in motion moved between pixels by its fractional origin, and BGRA8
//   icon/symbol/emoji atlas (icon_fs, sRGB-premultiplied decoded in-shader) sharing glyph_vs.
// - Instanced 64-byte StrokeInst: quadratic Bézier and circle-arc distance fields, an arc-length
//   window with a feathered tail, dashes, and round caps, so a canvas line is one instance.
// - Glass quads (kind 2 a surface, 3 a pill): a smooth outward normal, a top-down wash, a Fresnel edge
//   glow and an inner specular rim lit from above and at the corners.
// - Instanced 64-byte ImageInst: an uploaded RGBA8 texture or an external texture slot stretched over
//   a rect, clipped and tinted.
// - Frosted backdrop: a 9-tap separable Gaussian ping-pong at half-point resolution, laid inside the
//   rounded rect of each QUAD_FROST overlay quad, bent toward its centre at the rim and lit along it.
// QuadInst, GlyphInst, StrokeInst, ImageInst, FrameUniforms and FrostUniforms, with their layout asserts,
// are ui_types.metal.inc, derived from libs/ui/gpu_abi.blood with the same layouts as ui_types.h.
#ifndef UI_TYPES_METAL
#include "ui_types.metal.inc"
#endif
#pragma METAL fp contract(off)

struct QuadVOut {
    float4 pos       [[position]];
    float2 pt;
    uint   iid       [[flat]];
};

// Dual-source output for quad_fs: index(0) is premultiplied color, index(1).a is the
// destination attenuation factor (out = color + dst * (1 - mask.a)). Regular quads set
// mask.a = color.a (standard premul source-over); QUAD_VIBRANCY sets mask.a = fill_cov
// so it punches a true anti-aliased alpha hole even over opaque background quads.
struct QuadFOut {
    float4 color [[color(0), index(0)]];
    float4 mask  [[color(0), index(1)]];
};

static inline QuadFOut quad_over(float4 c) {
    return QuadFOut { c, float4(0.0f, 0.0f, 0.0f, c.a) };
}

static inline float2 to_ndc_pt(float2 pt, float2 viewport_pt) {
    float2 vp = max(viewport_pt, float2(1.0f));
    return float2((pt.x / vp.x) * 2.0f - 1.0f, 1.0f - (pt.y / vp.y) * 2.0f);
}

// Derive logical point coordinates directly from the rasterized fragment position instead of
// barycentrically interpolated vertex attributes, so every primitive sharing a pixel center
// computes the exact same bit-for-bit `pt` for clipping and sharp rectangle coverage (b1839).
static inline float2 frag_pt(float4 pos, float2 viewport_pt, float2 target_px, float scale) {
    float s = max(scale, 1e-4f);
    float2 vp = max(viewport_pt, float2(1.0f));
    float2 px = max(target_px, float2(1.0f));
    return select((pos.xy * vp) / px, pos.xy / s, px == vp * s);
}

// Slots in the clip table the host uploads (UI_CLIP_CAP in ui_clips.h / MAX_CLIPS in the hosts).
// A clip index at or past this bound is treated as unclipped here, but the hosts drop it first.
// Half-open [x0, x1) x [y0, y1) prevents double-blending or 1px gaps at fractional-scale edges.
static inline bool clip_reject(float4 c, float2 pt) {
    if (!any(c != 0.0f)) return false;
    return !(c.z > 0.0f) || !(c.w > 0.0f) ||
           pt.x < c.x || pt.x >= c.x + c.z ||
           pt.y < c.y || pt.y >= c.y + c.w;
}

// Exact 4-corner CSG intersection clip coverage in [0, 1].
// All-zero rect is unclipped (1.0); max(radii) <= 0.01 keeps the exact AABB fast path (0 or 1).
// Inherited radii are never shrunk to the sub-rect, avoiding bleed on short lines/nested clips
// and eliminating midline discontinuities when r_i > min(w, h) * 0.5.
static inline float clip_coverage(ClipRect cr, float2 pt, float aa) {
    float4 c = cr.rect;
    if (!any(c != 0.0f)) return 1.0f;
    float x0 = c.x, y0 = c.y, x1 = c.x + c.z, y1 = c.y + c.w;
    if (!(c.z > 0.0f && c.w > 0.0f && c.z < 1e9f && c.w < 1e9f) ||
        !(pt.x >= x0 && pt.x <= x1 && pt.y >= y0 && pt.y <= y1)) {
        return 0.0f;
    }
    float tl = (cr.radii.x > 0.01f && cr.radii.x < 1e9f) ? cr.radii.x : 0.0f;
    float tr = (cr.radii.y > 0.01f && cr.radii.y < 1e9f) ? cr.radii.y : 0.0f;
    float br = (cr.radii.z > 0.01f && cr.radii.z < 1e9f) ? cr.radii.z : 0.0f;
    float bl = (cr.radii.w > 0.01f && cr.radii.w < 1e9f) ? cr.radii.w : 0.0f;
    float max_r = max(max(tl, tr), max(br, bl));
    if (max_r <= 0.01f) return (pt.x < x1 && pt.y < y1) ? 1.0f : 0.0f;
    float2 qbox = float2(max(x0 - pt.x, pt.x - x1), max(y0 - pt.y, pt.y - y1));
    float d = length(max(qbox, float2(0.0f))) + min(max(qbox.x, qbox.y), 0.0f);
    if (tl > 0.0f && pt.x < x0 + tl && pt.y < y0 + tl) d = max(d, length(pt - float2(x0 + tl, y0 + tl)) - tl);
    if (tr > 0.0f && pt.x > x1 - tr && pt.y < y0 + tr) d = max(d, length(pt - float2(x1 - tr, y0 + tr)) - tr);
    if (br > 0.0f && pt.x > x1 - br && pt.y > y1 - br) d = max(d, length(pt - float2(x1 - br, y1 - br)) - br);
    if (bl > 0.0f && pt.x < x0 + bl && pt.y > y1 - bl) d = max(d, length(pt - float2(x0 + bl, y1 - bl)) - bl);
    return clamp(0.5f - d / (2.0f * aa), 0.0f, 1.0f);
}

struct GlyphVOut {
    float4 pos       [[position]];
    float2 uv;
    float2 pt;
    // The pixel's place in the glyph's bitmap, in texels from its top left.
    float2 cell;
    half4  color     [[flat]];
    uint   clip_ix   [[flat]];
    // How far right of and below the pixel grid the glyph sits, 0..1 pixels: zero for text at rest.
    float2 frac      [[flat]];
    float2 size      [[flat]];
};


struct StrokeVOut {
    float4 pos      [[position]];
    float2 pt;
    uint   iid      [[flat]];
};

struct ImageVOut {
    float4 pos      [[position]];
    float2 pt;
    float2 uv;
    uint   iid      [[flat]];
};

// Abramowitz & Stegun 7.1.26 polynomial erf (max error < 1.5e-7) for Wallace analytical box shadows.
static inline float poly_erf(float x) {
    float s = sign(x);
    float a = abs(x);
    float t = 1.0f / (1.0f + 0.3275911f * a);
    float y = 1.0f - (((((1.061405429f * t - 1.453152027f) * t) + 1.421413741f) * t - 0.284496736f) * t + 0.254829592f) * t * exp(-a * a);
    return s * y;
}

// Analytical Gaussian-convolved rounded box shadow. Straight edges stay flush with the box
// (half-plane erf at signed distance d); rounded corners add a 3-point tangential Gauss-Hermite
// curvature correction for the corner arc, smoothed into the straight-edge segments.
static inline float shadow_rounded_box(float2 p, float2 half_size, float r, float sigma, bool sharp) {
    float s = max(sigma * 0.5f, 0.5f);
    float inv_s = 1.0f / (1.41421356f * s);
    float2 qa = abs(p);
    // Sharp rectangle: exact separable Wallace convolution across the entire quad.
    if (sharp) {
        float gx = 0.5f * (poly_erf((half_size.x - qa.x) * inv_s) + poly_erf((half_size.x + qa.x) * inv_s));
        float gy = 0.5f * (poly_erf((half_size.y - qa.y) * inv_s) + poly_erf((half_size.y + qa.y) * inv_s));
        return clamp(gx * gy, 0.0f, 1.0f);
    }
    float rad = clamp(r, 0.0f, min(half_size.x, half_size.y));
    float2 q = qa - (half_size - float2(rad));
    float2 qp = max(q, float2(0.0f));
    float d = length(qp) + min(max(q.x, q.y), 0.0f) - rad;
    float base = 0.5f * (1.0f - poly_erf(d * inv_s));
    float delta = 3.0f * s * s / (2.0f * max(rad, 1e-3f));
    float arc = 0.6666667f * base + 0.3333333f * (0.5f * (1.0f - poly_erf((d + delta) * inv_s)));
    float corner_w = 0.0f;
    if (q.x > 0.0f && q.y > 0.0f) {
        corner_w = 1.0f;
    } else if (q.y > 0.0f) {
        corner_w = clamp(0.5f + q.x * (0.5f / s), 0.0f, 1.0f);
    } else if (q.x > 0.0f) {
        corner_w = clamp(0.5f + q.y * (0.5f / s), 0.0f, 1.0f);
    }
    return clamp(mix(base, arc, corner_w), 0.0f, 1.0f);
}

// Continuous Apple-style squircle SDF: gentle p=2.7 superellipse for cards/panes, blending
// smoothly to a true circular arc (p=2.0) by rad >= 0.95 * min_half so pills/switches stay round.
static inline float sdf_rrect(float2 p, float2 half_size, float r, bool squircle) {
    float min_half = min(half_size.x, half_size.y);
    float rad = min(r, min_half);
    float2 q = abs(p) - (half_size - float2(rad));
    float2 qp = max(q, float2(0.0f));
    float outer;
    if (squircle && rad > 1.5f && rad < min_half * 0.95f && qp.x > 0.0f && qp.y > 0.0f) {
        float ratio = rad / max(min_half, 1e-4f);
        float exp_p = mix(2.7f, 2.0f, smoothstep(0.55f, 0.95f, ratio));
        float2 u = qp / rad;
        outer = pow(pow(u.x, exp_p) + pow(u.y, exp_p), 1.0f / exp_p) * rad;
    } else {
        outer = length(qp);
    }
    return outer + min(max(q.x, q.y), 0.0f) - rad;
}

// Selects the quadrant corner radius for p from (TL, TR, BR, BL) = (x, y, z, w).
static inline float quad_corner_radius(float2 p, half4 radii) {
    half2 pair = (p.x > 0.0f) ? radii.yz : radii.xw;
    return max(float((p.y > 0.0f) ? pair.y : pair.x), 0.0f);
}

// Smoothly interpolates corner radii across the Gaussian blur scale so asymmetric shadows
// remain C1-continuous across sp.x == 0 and sp.y == 0 (exact r when all four corners match).
static inline float shadow_corner_radius(float2 sp, half4 radii, float sigma) {
    float s = max(sigma * 0.5f, 0.5f);
    float tx = smoothstep(-s, s, sp.x);
    float ty = smoothstep(-s, s, sp.y);
    float top_r = mix(max(float(radii.x), 0.0f), max(float(radii.y), 0.0f), tx);
    float bot_r = mix(max(float(radii.w), 0.0f), max(float(radii.z), 0.0f), tx);
    return mix(top_r, bot_r, ty);
}

// Jimenez interleaved gradient noise against 8-bit banding on color ramps.
static inline float ign_dither(float2 pixel_pos) {
    float n = fract(52.9829189f * fract(dot(pixel_pos, float2(0.06711056f, 0.00583715f))));
    return (n - 0.5f) / 255.0f;
}

// Scale linear-space IGN dither by the local inverse sRGB OETF derivative (dL/dE) so noise
// stays within +-0.5 sRGB LSB across the ramp instead of amplifying by 12.92x near black.
static inline float3 ign_dither_srgb(float2 pixel_pos, float4 premul) {
    float d = ign_dither(pixel_pos);
    float3 unpre = premul.rgb / max(premul.a, 1e-6f);
    float3 slope = clamp(2.27488f * pow(max(unpre, float3(0.0031308f)), float3(7.0f / 12.0f)),
                         float3(1.0f / 12.92f), float3(1.0f));
    return max(premul.rgb + d * slope * premul.a, float3(0.0f));
}

vertex QuadVOut quad_vs(
    uint vid [[vertex_id]],
    uint iid [[instance_id]],
    device const QuadInst *quads [[buffer(0)]],
    constant FrameUniforms &u    [[buffer(1)]]
) {
    device const QuadInst &q = quads[iid];
    float blur = float(q.shadow.x);
    float dy   = float(q.shadow.y);
    // Only a plain rect casts a shadow: a glass quad keeps its rim light in the shadow lanes.
    float pad  = (q.kind == 0u && blur > 0.01f && float(q.shadow.w) > 0.001f) ? (blur * 2.4f + abs(dy) + 2.0f) : 1.5f;

    float x0 = q.rect.x - pad;
    float y0 = q.rect.y - pad;
    float x1 = q.rect.x + q.rect.z + pad;
    float y1 = q.rect.y + q.rect.w + pad;

    float2 corners[6] = {
        float2(x0, y0), float2(x1, y0), float2(x0, y1),
        float2(x1, y0), float2(x1, y1), float2(x0, y1)
    };
    float2 pt = corners[vid];
    float2 ndc = to_ndc_pt(pt, u.viewport_pt);
    QuadVOut out;
    out.pos = float4(ndc, 0.0f, 1.0f);
    out.pt = pt;
    out.iid = iid;
    return out;
}

fragment QuadFOut quad_fs(
    QuadVOut in                    [[stage_in]],
    device const QuadInst *quads   [[buffer(0)]],
    constant FrameUniforms &u      [[buffer(1)]],
    device const ClipRect *clips   [[buffer(2)]],
    constant float2 &target_px     [[buffer(4)]]
) {
    device const QuadInst &q = quads[in.iid];
    float2 pt = frag_pt(in.pos, u.viewport_pt, target_px, u.scale);
    float aa = 0.5f / max(u.scale, 1.0f);
    // Per-instance clip: bit 5 (UI_FLAG_CLIP_INDEX) selects clips[flags >> 16] (rounded);
    // otherwise q.clip is an inline AABB where all-zero is none and zero-area hides the quad.
    float clip_cov = 1.0f;
    if ((q.flags & 32u) != 0u) {
        uint cslot = q.flags >> 16u;
        if (cslot >= 16384u) discard_fragment();
        clip_cov = clip_coverage(clips[cslot], pt, aa);
        if (clip_cov <= 0.0005f) discard_fragment();
    } else if (clip_reject(q.clip, pt)) {
        discard_fragment();
    }

    float2 center = q.rect.xy + q.rect.zw * 0.5f;
    float2 half_sz = q.rect.zw * 0.5f;
    float2 p = pt - center;
    float rad = quad_corner_radius(p, q.radii);
    float max_rad = max(max(float(q.radii.x), float(q.radii.y)), max(float(q.radii.z), float(q.radii.w)));
    bool squircle = (q.flags & 1u) != 0u;

    float d = sdf_rrect(p, half_sz, rad, squircle);
    // Sharp axis-aligned rectangles (panes, 1px hairlines, scrims) use direct half-open corner
    // bounds against `pt` (avoiding `center +/- half_sz` rounding drift) so adjacent quads share
    // an exact boundary with zero 1px gaps or double-blended seams.
    float fill_cov = (max_rad <= 0.01f)
        ? ((pt.x >= q.rect.x && pt.x < q.rect.x + q.rect.z &&
            pt.y >= q.rect.y && pt.y < q.rect.y + q.rect.w) ? 1.0f : 0.0f)
        : clamp(0.5f - d / (2.0f * aa), 0.0f, 1.0f);

    // Vibrancy hole: punch alpha (or replace with optional translucent tint) via dual-source
    // mask = fill_cov so NSVisualEffectView shines through even over earlier opaque quads.
    if (q.kind == 1u) {
        float vc = fill_cov * clip_cov;
        if (vc <= 0.0005f) discard_fragment();
        return QuadFOut { float4(q.fill) * vc, float4(0.0f, 0.0f, 0.0f, vc) };
    }

    // Radial Gaussian glow (kind 4): rect = center/half-extents, fill = peak premul linear sRGB, shadow.x = sigma.
    if (q.kind == 4u) {
        float2 ur = p / max(half_sz, float2(1e-4f));
        float d2 = dot(ur, ur);
        if (d2 >= 1.0f) discard_fragment();
        float s0 = float(q.shadow.x);
        float sigma = (s0 > 0.01f) ? s0 : 0.45f;
        float k = 0.5f / (sigma * sigma);
        float edge = exp(-k);
        float fall = clamp((exp(-k * d2) - edge) / max(1.0f - edge, 1e-5f), 0.0f, 1.0f) * (1.0f - d2);
        float4 out_col = float4(q.fill) * (fall * clip_cov);
        if (out_col.a <= 0.0005f) discard_fragment();
        out_col.rgb = ign_dither_srgb(in.pos.xy, out_col);
        return quad_over(out_col);
    }

    // Glass (kind 2 a surface, kind 3 a pill). border: rim width, glow spread, glow strength;
    // shadow: rim sheen, corner catch-light, top-down wash; second_ink: the rim's light.
    if (q.kind == 2u || q.kind == 3u) {
        if (fill_cov <= 0.0005f) discard_fragment();
        float inset = max(-d, 0.0f);
        float bw = max(float(q.border.x), 0.5f);
        float glow_spread = max(float(q.border.y), 1.0f);
        float glow_str = float(q.border.z);
        float top_sheen = float(q.shadow.x);
        float corner_boost = float(q.shadow.y);
        float wash = float(q.shadow.z);

        // A C-infinity smooth two-sided outward normal inside the rounded rect (max_rad prevents midline steps on asymmetric radii).
        float2 k = min(float2(max(max_rad * 1.25f, 12.0f)), max(half_sz * 0.85f, float2(2.0f)));
        float2 d_pos = max(half_sz - p, float2(0.0f));
        float2 d_neg = max(half_sz + p, float2(0.0f));
        float2 raw_n = exp(-d_pos / k) - exp(-d_neg / k);
        float2 n = raw_n / sqrt(dot(raw_n, raw_n) + 0.015f);
        float top_light = clamp(-n.y, 0.0f, 1.0f);
        float bot_bounce = clamp(n.y, 0.0f, 1.0f);
        float diag_tl = pow(clamp(dot(n, normalize(float2(-0.65f, -0.76f))), 0.0f, 1.0f), 2.1f);
        float diag_br = pow(clamp(dot(n, normalize(float2(0.65f, 0.76f))), 0.0f, 1.0f), 2.4f);

        // The highlight takes the rim's hue at full brightness: white when the rim is neutral.
        float3 hi_tint = float3(1.0f);
        if (float(q.second_ink.w) > 0.0005f) {
            float3 unpre = clamp(float3(q.second_ink.rgb) / max(float(q.second_ink.w), 0.0005f), float3(0.0f), float3(1.0f));
            float mx = max(max(unpre.r, unpre.g), max(unpre.b, 0.001f));
            hi_tint = unpre / mx;
        }

        float ny = clamp((pt.y - q.rect.y) / max(q.rect.w, 1.0f), 0.0f, 1.0f);
        float4 out_col = float4(q.fill) * fill_cov;
        if (wash > 0.0005f) {
            float sheen = exp(-ny * 5.2f) * wash * fill_cov;
            out_col.rgb += hi_tint * sheen;
            out_col.a = clamp(out_col.a + sheen * 0.4f, 0.0f, 1.0f);
        }
        if (glow_str > 0.0005f) {
            float fresnel = exp(-inset / (glow_spread * 0.36f)) * fill_cov;
            float dir_w = (q.kind == 3u)
                ? (0.45f + 0.65f * top_light)
                : (0.72f + 0.28f * top_light + 0.14f * bot_bounce + corner_boost * (0.25f * diag_tl + 0.18f * diag_br));
            float g_amt = fresnel * glow_str * dir_w;
            float4 gc = float4(hi_tint * g_amt, clamp(g_amt * 0.82f, 0.0f, 0.88f));
            out_col = gc + out_col * (1.0f - gc.a);
        }
        float inner_cov = clamp(0.5f - (d + bw) / (2.0f * aa), 0.0f, 1.0f);
        float ring = clamp(fill_cov - inner_cov, 0.0f, 1.0f);
        if (ring > 0.0005f && float(q.second_ink.w) > 0.0005f) {
            float rim_w = (q.kind == 3u)
                ? (0.30f + 0.85f * top_light)
                : (0.45f + 0.55f * top_light + 0.25f * bot_bounce + top_sheen * (0.35f * diag_tl + 0.22f * diag_br));
            float4 bc = float4(q.second_ink) * (ring * rim_w);
            // Optional chromatic prism dispersion packed in border.w when QUAD_FROST (bit 4) is unset.
            if ((q.flags & 16u) == 0u && float(q.border.w) > 0.0005f) {
                float prism = float(q.border.w) * ring * (0.35f + 0.65f * (diag_tl + diag_br));
                float3 disp = float3(clamp(-n.x, 0.0f, 1.0f), clamp(abs(n.y), 0.0f, 1.0f) * 0.5f, clamp(n.x, 0.0f, 1.0f));
                bc.rgb += disp * (prism * 0.35f);
            }
            out_col = bc + out_col * (1.0f - clamp(bc.a, 0.0f, 1.0f));
        }
        out_col *= clip_cov;
        if (out_col.a <= 0.0005f) discard_fragment();
        out_col.rgb = ign_dither_srgb(in.pos.xy, out_col);
        return quad_over(out_col);
    }

    // Rounded 2-stop linear gradient (kind 5): fill -> second_ink, shadow.x > 0.5 vertical,
    // border.x + shadow.y optional inner rim.
    if (q.kind == 5u) {
        if (fill_cov <= 0.0005f) discard_fragment();
        float t = (float(q.shadow.x) > 0.5f)
            ? clamp((pt.y - q.rect.y) / max(q.rect.w, 1.0f), 0.0f, 1.0f)
            : clamp((pt.x - q.rect.x) / max(q.rect.z, 1.0f), 0.0f, 1.0f);
        float4 grad = mix(float4(q.fill), float4(q.second_ink), t);
        float bw = float(q.border.x);
        float rim_a = float(q.shadow.y);
        float ra = 0.0f;
        if (bw > 0.01f && rim_a > 0.001f) {
            float inner_cov = clamp(0.5f - (d + bw) / (2.0f * aa), 0.0f, 1.0f);
            float ring = clamp(fill_cov - inner_cov, 0.0f, 1.0f);
            ra = clamp(rim_a * ring, 0.0f, 1.0f);
        }
        float4 out_col = float4(ra, ra, ra, ra) + grad * max(fill_cov - ra, 0.0f);
        out_col *= clip_cov;
        if (out_col.a <= 0.0005f) discard_fragment();
        out_col.rgb = ign_dither_srgb(in.pos.xy, out_col);
        return quad_over(out_col);
    }

    // 1. Wallace analytical Gaussian box shadow (drawn outside/behind box).
    float4 out_col = float4(0.0f);
    float blur = float(q.shadow.x);
    float sh_alpha = float(q.shadow.w);
    bool has_shadow = blur > 0.01f && sh_alpha > 0.001f;
    if (has_shadow) {
        float2 sp = p - float2(0.0f, float(q.shadow.y));
        float sh = shadow_rounded_box(sp, half_sz, shadow_corner_radius(sp, q.radii, blur), blur, max_rad <= 0.01f) * sh_alpha;
        // Premultiplied black shadow.
        out_col = float4(0.0f, 0.0f, 0.0f, sh);
    }

    // 2. Partition the shared outer SDF coverage between inner border ring and interior fill
    //    so outer AA is never double-counted, then composite once over the shadow.
    float4 bc = float4(0.0f);
    float bw = float(q.border.x);
    if (bw > 0.01f && float(q.second_ink.w) > 0.001f) {
        float inner_d = d + bw;
        float inner_cov = clamp(0.5f - inner_d / (2.0f * aa), 0.0f, 1.0f);
        float ring = clamp(fill_cov - inner_cov, 0.0f, 1.0f);
        bc = float4(q.second_ink) * ring;
    }
    float4 quad_col = bc + float4(q.fill) * max(fill_cov - bc.a, 0.0f);
    out_col = quad_col + out_col * (1.0f - clamp(quad_col.a, 0.0f, 1.0f));

    out_col *= clip_cov;
    if (out_col.a <= 0.0005f) discard_fragment();
    // A constant fill has no ramp to band; dither only where the shadow ramp is visible.
    if (has_shadow && quad_col.a < 1.0f) {
        out_col.rgb = ign_dither_srgb(in.pos.xy, out_col);
    }
    return quad_over(out_col);
}

static inline float cross2(float2 a, float2 b) { return a.x * b.y - a.y * b.x; }

static inline float tri_edge_cov(float d, float2 e, float sgn, float aa, bool sharp) {
    if (!sharp) return clamp(0.5f + d / (2.0f * aa), 0.0f, 1.0f);
    float2 dir = e * sgn;
    bool tl = (dir.y < 0.0f) || (dir.y == 0.0f && dir.x > 0.0f);
    return (d > 0.0f || (d == 0.0f && tl)) ? 1.0f : 0.0f;
}

// One 64-byte Gouraud-shaded triangle over its padded bounding quad for analytical edge AA.
vertex QuadVOut tri_vs(
    uint vid [[vertex_id]], uint iid [[instance_id]],
    device const TriInst *tris [[buffer(0)]], constant FrameUniforms &u [[buffer(1)]]
) {
    device const TriInst &t = tris[iid];
    float2 lo = min(t.a, min(t.b, t.c)) - 1.5f, hi = max(t.a, max(t.b, t.c)) + 1.5f;
    float2 c[6] = { { lo.x, lo.y }, { hi.x, lo.y }, { lo.x, hi.y }, { hi.x, lo.y }, { hi.x, hi.y }, { lo.x, hi.y } };
    float2 pt = c[vid];
    float2 ndc = to_ndc_pt(pt, u.viewport_pt);
    return QuadVOut { float4(ndc, 0.0f, 1.0f), pt, iid };
}

fragment float4 tri_fs(
    QuadVOut in                  [[stage_in]],
    device const TriInst *tris   [[buffer(0)]],
    constant FrameUniforms &u    [[buffer(1)]],
    device const ClipRect *clips [[buffer(2)]],
    constant float2 &target_px   [[buffer(4)]]
) {
    device const TriInst &t = tris[in.iid];
    float2 pt = frag_pt(in.pos, u.viewport_pt, target_px, u.scale);
    float aa = 0.5f / max(u.scale, 1.0f);
    float clip_cov = 1.0f;
    uint cix = t.meta.x;
    if (cix != 0xFFFFFFFFu && cix < 16384u) {
        clip_cov = clip_coverage(clips[cix], pt, aa);
        if (clip_cov <= 0.0005f) discard_fragment();
    }
    float2 e0 = t.b - t.a, e1 = t.c - t.b, e2 = t.a - t.c;
    float area2 = cross2(e0, t.c - t.a);
    if (abs(area2) < 1e-5f) discard_fragment();
    float sgn = area2 >= 0.0f ? 1.0f : -1.0f;
    uint fl = t.meta.y;
    float c0 = tri_edge_cov(sgn * cross2(e0, pt - t.a) / max(length(e0), 1e-5f), e0, sgn, aa, (fl & 8u) != 0u);
    float c1 = tri_edge_cov(sgn * cross2(e1, pt - t.b) / max(length(e1), 1e-5f), e1, sgn, aa, (fl & 16u) != 0u);
    float c2 = tri_edge_cov(sgn * cross2(e2, pt - t.c) / max(length(e2), 1e-5f), e2, sgn, aa, (fl & 32u) != 0u);
    float cov = min(c0, min(c1, c2)) * clip_cov;
    if (cov <= 0.0005f) discard_fragment();
    float wa = cross2(e1, pt - t.b) / area2;
    float wc = cross2(e0, pt - t.a) / area2;
    float3 w = max(float3(wa, 1.0f - wa - wc, wc), float3(0.0f));
    w /= max(w.x + w.y + w.z, 1e-6f);
    float4 col = (float4(t.ink_a) * w.x + float4(t.ink_b) * w.y + float4(t.ink_c) * w.z) * cov;
    if (col.a <= 0.0005f) discard_fragment();
    if (!(all(t.ink_a == t.ink_b) && all(t.ink_a == t.ink_c))) {
        col.rgb = ign_dither_srgb(in.pos.xy, col);
    }
    return col;
}

vertex GlyphVOut glyph_vs(
    uint vid [[vertex_id]],
    uint iid [[instance_id]],
    device const GlyphInst *glyphs [[buffer(0)]],
    constant FrameUniforms &u      [[buffer(1)]]
) {
    device const GlyphInst &g = glyphs[iid];
    // Text at rest and every icon sit on whole pixels, where px0 is g.pos and frac and grow are
    // zero. A run in motion (TextRun.shift) sits between pixels: its quad stays on the grid, a
    // pixel wider and taller, and glyph_fs moves the coverage by frac inside it.
    float2 px0 = floor(g.pos);
    float2 frac = g.pos - px0;
    float2 grow = ceil(frac);
    float2 sz  = float2(g.size);
    float2 uv0 = float2(g.uv_pos);
    float2 uvs = float2(g.uv_size);

    float2 offs[6] = {
        float2(0.0f, 0.0f), float2(1.0f, 0.0f), float2(0.0f, 1.0f),
        float2(1.0f, 0.0f), float2(1.0f, 1.0f), float2(0.0f, 1.0f)
    };
    float2 o = offs[vid];
    float2 px = px0 + o * sz + o * grow;
    float2 pt = px / max(u.scale, 1e-4f);
    float2 ndc = to_ndc_pt(pt, u.viewport_pt);
    GlyphVOut out;
    out.pos = float4(ndc, 0.0f, 1.0f);
    out.uv = uv0 + o * uvs + o * grow * (uvs / max(sz, float2(1.0f)));
    out.pt = pt;
    out.cell = o * sz + o * grow;
    out.color = g.color;
    out.clip_ix = g.clip_ix;
    out.frac = frac;
    out.size = sz;
    return out;
}

static inline float txb_srgb_encode(float l) {
    return (l <= 0.0031308f) ? (l * 12.92f) : (1.055f * pow(max(l, 0.0031308f), 1.0f / 2.4f) - 0.055f);
}

static inline float txb_srgb_decode(float c) {
    return (c <= 0.04045f) ? (c / 12.92f) : pow(max(c + 0.055f, 0.09545f) / 1.055f, 2.4f);
}

static inline float txb_srgb_cov(float a, float ink_lin, float ink_srgb, float bg_srgb) {
    float bg_lin = txb_srgb_decode(bg_srgb);
    float denom = ink_lin - bg_lin;
    if (abs(denom) < 0.02f) return a;
    float target_lin = txb_srgb_decode(mix(bg_srgb, ink_srgb, a));
    return saturate((target_lin - bg_lin) / denom);
}

// Linear-light *_sRGB coverage transfer: analytically solves (1 - b) * bg_lin + b * ink_lin =
// srgb_decode(mix(bg_srgb, ink_srgb, a)) so hardware linear blending matches CoreGraphics sRGB
// stem weight on both light backdrops (pol == 1, bg_srgb = 0.94) and dark backdrops (pol == 2,
// bg_srgb = 0.06), including shared mid-luminance inks (#73787F) and theme accents.
static inline float txb_text_coverage(float cov, float luminance, uint pol) {
    float a = saturate(cov);
    float ink_lin = saturate(luminance);
    float ink_srgb = txb_srgb_encode(ink_lin);
    if (pol == 1u) return txb_srgb_cov(a, ink_lin, ink_srgb, 0.94f);
    if (pol == 2u) return txb_srgb_cov(a, ink_lin, ink_srgb, 0.06f);
    float t = smoothstep(0.35f, 0.65f, ink_srgb);
    return mix(txb_srgb_cov(a, ink_lin, ink_srgb, 0.94f), txb_srgb_cov(a, ink_lin, ink_srgb, 0.06f), t);
}

fragment float4 glyph_fs(
    GlyphVOut in                  [[stage_in]],
    constant FrameUniforms &u     [[buffer(1)]],
    texture2d<float> atlas        [[texture(0)]],
    device const ClipRect *clips  [[buffer(2)]],
    constant float2 &target_px    [[buffer(4)]]
) {
    float coverage_scale = 1.0f;
    // Bits 0..15 select one of MAX_CLIPS (0xFFFF = none); bits 16..29 carry a 14-bit vertical
    // edge feather in 1/64 pt; bits 30..31 carry backdrop polarity (0/3 auto, 1 light, 2 dark).
    uint pol = in.clip_ix >> 30;
    uint slot = in.clip_ix & 0xFFFFu;
    if (slot < 16384u) {
        float2 pt = frag_pt(in.pos, u.viewport_pt, target_px, u.scale);
        ClipRect cr = clips[slot];
        float aa = 0.5f / max(u.scale, 1.0f);
        float cc = clip_coverage(cr, pt, aa);
        if (cc <= 0.0005f) discard_fragment();
        coverage_scale = cc;
        float4 box = cr.rect;
        uint feather = (in.clip_ix >> 16) & 0x3FFFu;
        if (feather != 0u) {
            float edge = min(pt.y - box.y, box.y + box.w - pt.y);
            coverage_scale *= saturate(edge * (64.0f / float(feather)));
        }
    }
    constexpr sampler s(mag_filter::nearest, min_filter::nearest, address::clamp_to_edge);
    float cov = atlas.sample(s, in.uv).r;
    if (in.frac.x > 0.0f || in.frac.y > 0.0f) {
        // The glyph is frac of a pixel right of and below this pixel grid, so each pixel takes its
        // own texel and the ones to the left and above, weighted by frac: the bitmap moved by a
        // fraction of a pixel. A texel outside the glyph's own bitmap counts as empty, whatever
        // the atlas holds there.
        float2 texel = 1.0f / float2(atlas.get_width(), atlas.get_height());
        float2 here = step(in.cell, in.size);
        float2 back = step(float2(1.0f), in.cell);
        float c00 = cov * here.x * here.y;
        float c10 = atlas.sample(s, in.uv - float2(texel.x, 0.0f)).r * back.x * here.y;
        float c01 = atlas.sample(s, in.uv - float2(0.0f, texel.y)).r * here.x * back.y;
        float c11 = atlas.sample(s, in.uv - texel).r * back.x * back.y;
        cov = mix(mix(c00, c10, in.frac.x), mix(c01, c11, in.frac.x), in.frac.y);
    }
    if (cov <= 0.002f) discard_fragment();
    // Unpremultiply the linear run colour to judge polarity, then apply polarity-aware coverage.
    float4 lin = float4(in.color);
    float alpha = max(lin.a, 1e-6f);
    float luminance = saturate(dot(lin.rgb / alpha, float3(0.2126f, 0.7152f, 0.0722f)));
    float boosted = txb_text_coverage(cov, luminance, pol) * coverage_scale;
    if (boosted <= 0.002f) discard_fragment();
    return lin * boosted;
}

// One icon instance from the BGRA8 icon atlas (sRGB-premultiplied, sampled unorm so bilinear
// filtering never applies sRGB decode to c_srgb * alpha), positioned by glyph_vs: positive color.a
// tints an alpha-mask symbol with linear-premultiplied color; negative color.a scales a full-color
// icon's opacity by -color.a; zero draws the decoded linear-premultiplied texel at full opacity.
fragment float4 icon_fs(
    GlyphVOut in                  [[stage_in]],
    constant FrameUniforms &u     [[buffer(1)]],
    texture2d<float> icon_atlas   [[texture(0)]],
    device const ClipRect *clips  [[buffer(2)]],
    constant float2 &target_px    [[buffer(4)]]
) {
    float clip_cov = 1.0f;
    if (in.clip_ix != 0xFFFFFFFFu && in.clip_ix < 16384u) {
        float aa = 0.5f / max(u.scale, 1.0f);
        clip_cov = clip_coverage(clips[in.clip_ix], frag_pt(in.pos, u.viewport_pt, target_px, u.scale), aa);
        if (clip_cov <= 0.0005f) discard_fragment();
    }
    constexpr sampler s(mag_filter::linear, min_filter::linear, address::clamp_to_edge);
    float4 tex = icon_atlas.sample(s, in.uv);
    if (tex.a <= 0.002f) discard_fragment();
    float4 tint = float4(in.color);
    if (tint.a > 0.001f) {
        return tint * (tex.a * clip_cov);
    }
    float op = tint.a < -0.001f ? -tint.a : 1.0f;
    float3 sr = clamp(tex.rgb / tex.a, float3(0.0f), float3(1.0f));
    float3 lin = float3(txb_srgb_decode(sr.r), txb_srgb_decode(sr.g), txb_srgb_decode(sr.b)) * tex.a;
    return float4(lin, tex.a) * (op * clip_cov);
}

// One stroke instance covers its curve's bounding box plus a point of feather; the fragment shader
// keeps only what lies within half_width of the centre line and inside the arc window.
vertex StrokeVOut stroke_vs(
    uint vid [[vertex_id]],
    uint iid [[instance_id]],
    device const StrokeInst *strokes [[buffer(0)]],
    constant FrameUniforms &u      [[buffer(1)]]
) {
    device const StrokeInst &s = strokes[iid];
    float pad = float(s.end_w.z) + 2.0f;
    float2 lo;
    float2 hi;
    if (s.meta.w == 2u) {
        float2 c = s.ctrl.xy;
        float r = float(s.end_w.x) + pad;
        lo = c - r;
        hi = c + r;
    } else {
        float2 p0 = s.ctrl.xy;
        float2 p1 = s.ctrl.zw;
        float2 p2 = s.end_w.xy;
        lo = min(p0, min(p1, p2)) - pad;
        hi = max(p0, max(p1, p2)) + pad;
    }
    float2 corners[6] = {
        float2(lo.x, lo.y), float2(hi.x, lo.y), float2(lo.x, hi.y),
        float2(hi.x, lo.y), float2(hi.x, hi.y), float2(lo.x, hi.y)
    };
    float2 pt = corners[vid];
    float2 ndc = to_ndc_pt(pt, u.viewport_pt);
    StrokeVOut out;
    out.pos = float4(ndc, 0.0f, 1.0f);
    out.pt = pt;
    out.iid = iid;
    return out;
}

static inline float2 bezier_at(float2 p0, float2 p1, float2 p2, float t) {
    float m = 1.0f - t;
    return m * m * p0 + 2.0f * m * t * p1 + t * t * p2;
}

// The t on a quadratic Bézier nearest p, by five Newton steps from the midpoint.
static inline float bezier_t(float2 p, float2 p0, float2 p1, float2 p2) {
    float t = 0.5f;
    for (int i = 0; i < 5; i++) {
        float u = 1.0f - t;
        float2 b = bezier_at(p0, p1, p2, t);
        float2 db = 2.0f * u * (p1 - p0) + 2.0f * t * (p2 - p1);
        t = clamp(t - dot(b - p, db) / (dot(db, db) + 1e-5f), 0.0f, 1.0f);
    }
    return t;
}

// Antiderivative of sqrt(u^2 + d2) for exact quadratic Bézier arc length (factor of 2 cancels).
static inline float bezier_speed_int(float u, float d2, float eps) {
    float r = sqrt(u * u + d2);
    float lt = (d2 > eps) ? (d2 * sign(u) * log(max((abs(u) + r) / sqrt(d2), 1.0f))) : 0.0f;
    return 0.5f * (u * r + lt);
}

// Half-arc-length integral int_0^t |a + x*b| dx where a = p1 - p0, b = p0 - 2*p1 + p2.
static inline float bezier_arc_len(float2 a, float2 b, float t) {
    float c2 = dot(a, a);
    float a2 = dot(b, b);
    if (a2 <= 1e-4f * c2) return t * length(a + (0.5f * t) * b);
    float sa = sqrt(a2);
    float u0 = dot(a, b) / sa;
    float u1 = u0 + sa * t;
    float d2 = max(c2 - u0 * u0, 0.0f);
    float eps = 1e-10f * max(c2, a2);
    return max((bezier_speed_int(u1, d2, eps) - bezier_speed_int(u0, d2, eps)) / sa, 0.0f);
}

// Safeguarded Newton inversion of normalized arc length target in (0, 1) to parameter t.
static inline float bezier_t_for_s(float2 a, float2 b, float total, float target) {
    if (target <= 0.0f || target >= 1.0f || total <= 1e-6f) return target;
    float goal = target * total;
    float lo = 0.0f;
    float hi = 1.0f;
    float t = target;
    for (int i = 0; i < 6; i++) {
        float err = bezier_arc_len(a, b, t) - goal;
        if (abs(err) <= 1e-5f * total) return t;
        if (err < 0.0f) { lo = t; } else { hi = t; }
        float spd = length(a + t * b);
        float cand = (spd > 1e-5f) ? (t - err / spd) : (0.5f * (lo + hi));
        t = (cand > lo && cand < hi) ? cand : (0.5f * (lo + hi));
    }
    return t;
}

fragment float4 stroke_fs(
    StrokeVOut in                    [[stage_in]],
    device const StrokeInst *strokes [[buffer(0)]],
    constant FrameUniforms &u        [[buffer(1)]],
    device const ClipRect *clips     [[buffer(2)]],
    constant float2 &target_px       [[buffer(4)]]
) {
    device const StrokeInst &s = strokes[in.iid];
    float aa = 0.75f / max(u.scale, 1.0f);
    float clip_cov = 1.0f;
    uint cix = s.meta.x;
    float2 pt = frag_pt(in.pos, u.viewport_pt, target_px, u.scale);
    if (cix != 0xFFFFFFFFu && cix < 16384u) {
        clip_cov = clip_coverage(clips[cix], pt, 0.5f / max(u.scale, 1.0f));
        if (clip_cov <= 0.0005f) discard_fragment();
    }
    float hw = float(s.end_w.z);
    float len = float(s.end_w.w);
    float2 p = pt;
    float s0 = float(s.arc.x);
    float s1 = float(s.arc.y);
    float feather = float(s.arc.z);
    float period = float(s.arc.w);
    bool dashed = (s.meta.z & 16u) != 0u && period > 0.01f;
    bool is_arc = (s.meta.w == 2u);
    float d;
    float t;
    if (is_arc) {
        // Where p falls along the swept angle, as a fraction of the sweep. Wrapping forward into
        // [0, 2*pi), or back into (-2*pi, 0] when the sweep runs the other way, keeps a sweep past
        // 180 degrees whole: rounding to the nearest full turn folds anything wider than a half
        // circle back on itself and cuts its far side off.
        float2 c = s.ctrl.xy;
        float2 v = p - c;
        d = abs(length(v) - float(s.end_w.x));
        float a0 = s.ctrl.z;
        float sweep = s.ctrl.w - a0;
        float ang = (dot(v, v) < 1e-12f) ? a0 : atan2(v.y, v.x);
        float rel = fmod(ang - a0, 6.2831853f);
        if (sweep >= 0.0f) {
            if (rel < 0.0f) rel += 6.2831853f;
        } else if (rel > 0.0f) {
            rel -= 6.2831853f;
        }
        t = (sweep == 0.0f) ? 0.0f : rel / sweep;
    } else {
        float2 p0 = s.ctrl.xy;
        float2 p1 = s.ctrl.zw;
        float2 p2 = s.end_w.xy;
        t = bezier_t(p, p0, p1, p2);
        d = length(p - bezier_at(p0, p1, p2, t));
    }
    bool use_arc_len = false;
    float2 ba = float2(0.0f);
    float2 bb = float2(0.0f);
    float bez_total = 0.0f;
    float t_raw = t;
    if (!is_arc && (s0 > 0.0f || s1 < 1.0f || feather > 0.01f || dashed)) {
        float2 p0 = s.ctrl.xy;
        float2 p1 = s.ctrl.zw;
        float2 p2 = s.end_w.xy;
        ba = p1 - p0;
        bb = p0 - 2.0f * p1 + p2;
        if (dot(bb, bb) > 1e-4f * dot(ba, ba)) {
            bez_total = bezier_arc_len(ba, bb, 1.0f);
            if (bez_total > 1e-6f) {
                use_arc_len = true;
                t = (t_raw <= 0.0f) ? 0.0f : ((t_raw >= 1.0f) ? 1.0f : clamp(bezier_arc_len(ba, bb, t_raw) / bez_total, 0.0f, 1.0f));
            }
        }
    }
    // A round cap is a disc of the half width at each end of the visible window, so its distance
    // folds in before the window discards anything: a sliced line and a ring alike keep a clean
    // round end instead of a butt cut, and only the ends the window actually shows get a cap.
    if ((s.meta.z & 1u) != 0u) {
        float2 e0;
        float2 e1;
        if (is_arc) {
            float2 c = s.ctrl.xy;
            float r = float(s.end_w.x);
            float a0 = s.ctrl.z;
            float sweep = s.ctrl.w - a0;
            e0 = c + r * float2(cos(a0 + sweep * s0), sin(a0 + sweep * s0));
            e1 = c + r * float2(cos(a0 + sweep * s1), sin(a0 + sweep * s1));
        } else {
            float2 p0 = s.ctrl.xy;
            float2 p1 = s.ctrl.zw;
            float2 p2 = s.end_w.xy;
            float t0 = use_arc_len ? bezier_t_for_s(ba, bb, bez_total, s0) : s0;
            float t1 = use_arc_len ? bezier_t_for_s(ba, bb, bez_total, s1) : s1;
            e0 = bezier_at(p0, p1, p2, t0);
            e1 = bezier_at(p0, p1, p2, t1);
        }
        float d0 = length(p - e0);
        float d1 = length(p - e1);
        float cap_d = min(d0, d1);
        if (t < s0 || t > s1) {
            if (cap_d > hw + aa) discard_fragment();
            d = cap_d;
            t = (d0 <= d1) ? s0 : s1;
        } else {
            d = min(d, cap_d);
        }
    } else {
        if (t < s0 || t > s1) discard_fragment();
        if (!is_arc) {
            float2 p0 = s.ctrl.xy;
            float2 p1 = s.ctrl.zw;
            float2 p2 = s.end_w.xy;
            if (s0 <= 0.0f && t_raw <= 0.0f) {
                float2 tg0 = p1 - p0;
                if (dot(tg0, tg0) < 1e-8f) tg0 = p2 - p0;
                if (dot(p - p0, tg0) < 0.0f) discard_fragment();
            }
            if (s1 >= 1.0f && t_raw >= 1.0f) {
                float2 tg1 = p2 - p1;
                if (dot(tg1, tg1) < 1e-8f) tg1 = p2 - p0;
                if (dot(p - p2, tg1) > 0.0f) discard_fragment();
            }
        }
    }
    float cov = clamp((hw + 0.5f * aa - d) / max(aa, 1e-4f), 0.0f, 1.0f) * clip_cov;
    if (cov <= 0.002f) discard_fragment();
    float fade = 1.0f;
    if (feather > 0.01f) {
        float span = max(len * u.scale, 1e-3f);
        fade = clamp((t - s0) * span / feather, 0.0f, 1.0f);
        fade = fade * fade;
    }
    if (dashed) {
        float duty = float(s.meta.y) / 255.0f;
        if (fract(t * len / period) > duty) discard_fragment();
    }
    float4 ink = float4(s.ink);
    float a = ink.a * cov * fade;
    if (a <= 0.0005f) discard_fragment();
    float4 out_col = float4(ink.rgb * cov * fade, a);
    if (feather > 0.01f) {
        out_col.rgb = ign_dither_srgb(in.pos.xy, out_col);
    }
    return out_col;
}

// One image instance is its rect as two triangles, its texture coordinates spread across it.
vertex ImageVOut image_vs(
    uint vid [[vertex_id]],
    uint iid [[instance_id]],
    device const ImageInst *images [[buffer(0)]],
    constant FrameUniforms &u      [[buffer(1)]]
) {
    device const ImageInst &m = images[iid];
    float2 offs[6] = {
        float2(0.0f, 0.0f), float2(1.0f, 0.0f), float2(0.0f, 1.0f),
        float2(1.0f, 0.0f), float2(1.0f, 1.0f), float2(0.0f, 1.0f)
    };
    float2 o = offs[vid];
    float2 pt = m.rect.xy + o * m.rect.zw;
    float2 ndc = to_ndc_pt(pt, u.viewport_pt);
    ImageVOut out;
    out.pos = float4(ndc, 0.0f, 1.0f);
    out.pt = pt;
    out.uv = mix(m.uv.xy, m.uv.zw, o);
    out.iid = iid;
    return out;
}

// The texture holds sRGB texels the sampler reads back linear, straight alpha unless bit 0 of
// `texels` says an external texture's are premultiplied already: premultiply, then tint.
fragment float4 image_fs(
    ImageVOut in                   [[stage_in]],
    device const ImageInst *images [[buffer(0)]],
    constant uint &texels          [[buffer(1)]],
    device const ClipRect *clips   [[buffer(2)]],
    constant FrameUniforms &u      [[buffer(3)]],
    constant float2 &target_px     [[buffer(4)]],
    texture2d<float> tex           [[texture(0)]]
) {
    device const ImageInst &m = images[in.iid];
    float clip_cov = 1.0f;
    float2 pt = frag_pt(in.pos, u.viewport_pt, target_px, u.scale);
    if ((m.flags & 32u) != 0u) {
        uint cslot = m.flags >> 16u;
        if (cslot >= 16384u) discard_fragment();
        clip_cov = clip_coverage(clips[cslot], pt, 0.5f / max(u.scale, 1.0f));
        if (clip_cov <= 0.0005f) discard_fragment();
    } else if (clip_reject(m.clip, pt)) {
        discard_fragment();
    }
    constexpr sampler s(mag_filter::linear, min_filter::linear, address::clamp_to_edge);
    float4 c = tex.sample(s, in.uv);
    float4 pm = (texels & 1u) != 0u ? c : float4(c.rgb * c.a, c.a);
    float4 out_col = pm * float4(m.tint) * clip_cov;
    if (out_col.a <= 0.0005f) discard_fragment();
    return out_col;
}

// Frosted backdrop. vs_fullscreen covers the target with one triangle; fs_blur is one direction of a
// 9-tap separable Gaussian whose taps are texel_step apart, so six ping-pong passes at three spacings
// (horizontal then vertical each) on half-point (quarter-Retina) targets give a wide, smooth blur. The
// source is linear-premultiplied, so the blur is too.
struct FullscreenVOut {
    float4 pos [[position]];
    float2 uv;
};

constant float BLUR_WEIGHTS[5] = { 0.2270270270f, 0.1945945946f, 0.1216216216f, 0.0540540541f, 0.0162162162f };

vertex FullscreenVOut vs_fullscreen(uint vid [[vertex_id]]) {
    float2 p = float2(float((vid << 1u) & 2u), float(vid & 2u));
    FullscreenVOut out;
    out.pos = float4(p * 2.0f - 1.0f, 0.0f, 1.0f);
    out.uv = float2(p.x, 1.0f - p.y);
    return out;
}

fragment float4 fs_blur(
    FullscreenVOut in            [[stage_in]],
    texture2d<float> src         [[texture(0)]],
    constant float2 &texel_step  [[buffer(0)]]
) {
    constexpr sampler s(mag_filter::linear, min_filter::linear, address::clamp_to_edge);
    float4 acc = src.sample(s, in.uv) * BLUR_WEIGHTS[0];
    for (uint i = 1u; i < 5u; i++) {
        float2 o = texel_step * float(i);
        acc += (src.sample(s, in.uv + o) + src.sample(s, in.uv - o)) * BLUR_WEIGHTS[i];
    }
    return acc;
}

struct FrostedVOut {
    float4 pos [[position]];
    float2 pt;
};

// Dual-source output: color(0) index(0) is the frosted color at coverage k, index(1) carries the
// blurred alpha so the alpha channel blends to mix(dst.a, blurred.a, k) instead of saturating to opaque.
struct FrostedFOut {
    float4 color  [[color(0), index(0)]];
    float4 source [[color(0), index(1)]];
};

vertex FrostedVOut vs_frosted(
    uint vid [[vertex_id]],
    constant FrostUniforms &f [[buffer(0)]]
) {
    float2 lo = f.rect.xy - 1.0f;
    float2 hi = f.rect.xy + f.rect.zw + 1.0f;
    float2 corners[6] = {
        float2(lo.x, lo.y), float2(hi.x, lo.y), float2(lo.x, hi.y),
        float2(hi.x, lo.y), float2(hi.x, hi.y), float2(lo.x, hi.y)
    };
    float2 pt = corners[vid];
    FrostedVOut out;
    out.pos = float4(to_ndc_pt(pt, f.viewport_pt), 0.0f, 1.0f);
    out.pt = pt;
    return out;
}

// The blur under the panel, bent toward its centre within a few points of the rim the way a thick
// pane refracts, its chroma scattered a little, with a soft frost lift toward the top and a thin
// specular rim lit from above.
fragment FrostedFOut fs_frosted(
    FrostedVOut in               [[stage_in]],
    constant FrostUniforms &f    [[buffer(0)]],
    device const QuadInst *quads [[buffer(1)]],
    device const ClipRect *clips [[buffer(2)]],
    constant uint &quad_ix       [[buffer(3)]],
    constant float2 &target_px   [[buffer(4)]],
    texture2d<float> blurred     [[texture(0)]]
) {
    device const QuadInst &q = quads[quad_ix];
    float2 pt = frag_pt(in.pos, f.viewport_pt, target_px, f.scale);
    float aa = 0.5f / max(f.scale, 1.0f);
    float clip_cov = 1.0f;
    if ((q.flags & 32u) != 0u) {
        uint cslot = q.flags >> 16u;
        if (cslot >= 16384u) discard_fragment();
        clip_cov = clip_coverage(clips[cslot], pt, aa);
        if (clip_cov <= 0.0005f) discard_fragment();
    } else if (clip_reject(q.clip, pt)) {
        discard_fragment();
    }
    float2 half_sz = f.rect.zw * 0.5f;
    float2 p = pt - (f.rect.xy + half_sz);
    float rad = quad_corner_radius(p, q.radii);
    float max_rad = max(max(float(q.radii.x), float(q.radii.y)), max(float(q.radii.z), float(q.radii.w)));
    float d = sdf_rrect(p, half_sz, rad, f.squircle != 0u);
    float cov = (max_rad <= 0.01f)
        ? ((pt.x >= f.rect.x && pt.x < f.rect.x + f.rect.z &&
            pt.y >= f.rect.y && pt.y < f.rect.y + f.rect.w) ? 1.0f : 0.0f)
        : clamp(0.5f - d / (2.0f * aa), 0.0f, 1.0f);
    float k = cov * clip_cov * clamp(f.alpha, 0.0f, 1.0f);
    if (k <= 0.0005f) discard_fragment();
    float edge = exp(-max(-d, 0.0f) / 5.0f);
    float2 across = p / max(half_sz, float2(1.0f));
    float2 bent = pt - across * (edge * 3.0f);
    constexpr sampler s(mag_filter::linear, min_filter::linear, address::clamp_to_edge);
    float4 b = blurred.sample(s, bent / max(f.viewport_pt, float2(1.0f)));
    // Linear sRGB / ITU-R BT.709 luminance weights (matches kCGColorSpaceSRGB render target).
    float lum = dot(b.rgb, float3(0.2126390f, 0.7151687f, 0.0721923f));
    float3 scattered = mix(b.rgb, float3(lum), 0.28f);
    float top_t = clamp(1.0f - (pt.y - f.rect.y) / max(f.rect.w, 1.0f), 0.0f, 1.0f);
    float frost_lift = (0.008f + 0.012f * top_t * top_t) * b.a;
    float spec = edge * edge * (0.25f + 0.75f * clamp(-across.y, 0.0f, 1.0f)) * 0.06f;
    float3 frosted = scattered + float3(frost_lift + spec);
    FrostedFOut out;
    out.color = float4(frosted * k, k);
    out.source = float4(0.0f, 0.0f, 0.0f, b.a);
    return out;
}
