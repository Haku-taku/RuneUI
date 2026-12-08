precision highp float;
in vec2 a_unit;
in vec4 a_rect;      // the *shadowed* shape, device pixels, y down
in vec4 a_radius;
in vec4 a_colour;    // rgb + peak alpha
in float a_blur;     // falloff width
in vec2 a_offset;    // dx, dy
in float a_shape;
in float a_ring;     // casting band depth; 0 shadows the whole shape
in vec4 a_cut;       // the surface edge that stops the cast; empty casts freely
in vec4 a_cut_radius;
in float a_inset;    // 1: inside that edge; 0: outside it
in vec4 a_m;         // affine: m11, m12, m21, m22
in vec2 a_t;         // affine translation
uniform vec2 u_viewport;
out vec2 v_local;
out vec2 v_half;
out vec4 v_radius;
out vec4 v_colour;
out float v_blur;
out float v_shape;
out float v_ring;
out vec2 v_cut_local;
out vec2 v_cut_half;
out vec4 v_cut_radius;
out float v_inset;
out vec2 v_device;
out float v_scale;
void main() {
    float s = sqrt(abs(a_m.x * a_m.w - a_m.y * a_m.z));
    float smin = max(min(length(vec2(a_m.x, a_m.y)), length(vec2(a_m.z, a_m.w))), 1e-5);
    // Grow by the casting band, three sigma of the Gaussian, and the offset: the whole
    // gradient fits.
    vec2 pad = vec2(a_ring * 0.5 + a_blur * 1.5 + max(abs(a_offset.x), abs(a_offset.y)));
    // An inset cast runs from the caster boundary out to the surface edge, so the quad has
    // to cover both; an outer one is gone three sigma past its own caster anyway.
    vec4 area = a_rect;
    bool has_cut = a_cut.z > 0.0 && a_cut.w > 0.0;
    if (has_cut) {
        vec2 lo = min(a_rect.xy, a_cut.xy);
        vec2 hi = max(a_rect.xy + a_rect.zw, a_cut.xy + a_cut.zw);
        area = vec4(lo, hi - lo);
    }
    vec2 origin = area.xy - pad;
    vec2 size = area.zw + 2.0 * pad;
    // Reaches `AA` past the falloff so the outermost covered pixel is still rasterised.
    float pad_aa = AA / smin;
    vec2 local = origin - pad_aa + a_unit * (size + 2.0 * pad_aa);
    vec2 device = vec2(
        a_m.x * local.x + a_m.z * local.y + a_t.x,
        a_m.y * local.x + a_m.w * local.y + a_t.y
    );
    vec2 ndc = vec2(
        device.x / u_viewport.x * 2.0 - 1.0,
        device.y / u_viewport.y * 2.0 - 1.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    // Evaluate the SDF in the caster's own space, with the caster moved by `(dx, dy)`: the
    // offset has to reach the distance, not just the quad.
    v_local = local - (a_rect.xy + a_rect.zw * 0.5 + a_offset);
    v_half = a_rect.zw * 0.5;
    v_radius = a_radius;
    v_colour = a_colour;
    v_blur = a_blur;
    v_shape = a_shape;
    v_ring = a_ring;
    // The surface stays put; only the cast it bounds moves with the offset.
    v_cut_local = local - (a_cut.xy + a_cut.zw * 0.5);
    v_cut_half = a_cut.zw * 0.5;
    v_cut_radius = a_cut_radius;
    v_inset = a_inset;
    v_device = device;
    v_scale = s;
}
