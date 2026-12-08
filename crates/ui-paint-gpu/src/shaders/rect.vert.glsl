
precision highp float;
in vec2 a_unit;
in vec4 a_rect;      // x, y, w, h in device pixels, y down
in vec4 a_radius;    // tl, tr, br, bl
in vec4 a_fill;
in vec4 a_border;    // straight rgb + alpha
in vec4 a_border2;   // the stroke gradient's far stop
in float a_border_g; // 1 = the stroke carries a gradient
in float a_border_w; // border width in device pixels
in float a_shape;    // superellipse exponent 2^k
in vec4 a_fill2;     // gradient's far stop
in vec2 a_grad;      // x: 0 = vertical, 1 = horizontal; y: 1 = enabled
in vec4 a_stops;     // fill near/far, border near/far, as gradient-space u
in vec2 a_extent;    // fill and border gradient lengths in device px; 0 = the box's own
in vec4 a_ranges;    // notch x/y, then the fill and border gradient flips
in vec4 a_m;         // affine: m11, m12, m21, m22
in vec2 a_t;         // affine translation
uniform vec2 u_viewport;
out vec2 v_local;
out vec2 v_half;
out vec4 v_radius;
out vec4 v_fill;
out vec4 v_border;
out vec4 v_border2;
out float v_border_g;
out float v_border_w;
out float v_shape;
out vec2 v_device;
out vec4 v_fill2;
out vec2 v_grad;
out vec4 v_stops;
out vec2 v_extent;
out vec2 v_notch;
out vec2 v_flip;
out float v_scale;
vec2 place(vec2 local) {
    return vec2(
        a_m.x * local.x + a_m.z * local.y + a_t.x,
        a_m.y * local.x + a_m.w * local.y + a_t.y
    );
}
void main() {
    float s = sqrt(abs(a_m.x * a_m.w - a_m.y * a_m.z));
    float smin = max(min(length(vec2(a_m.x, a_m.y)), length(vec2(a_m.z, a_m.w))), 1e-5);
    // Reaches `AA` past the box, so a pixel centred just outside it still gets a fragment.
    float pad = AA / smin;
    vec2 local = a_rect.xy - pad + a_unit * (a_rect.zw + 2.0 * pad);
    vec2 device = place(local);
    // No y inversion: GL row 0 and a dma-buf row 0 are the same memory row, and
    // the compositor reads that row as the top of the image.
    vec2 ndc = vec2(
        device.x / u_viewport.x * 2.0 - 1.0,
        device.y / u_viewport.y * 2.0 - 1.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_local = local - (a_rect.xy + a_rect.zw * 0.5);
    v_half = a_rect.zw * 0.5;
    v_radius = a_radius;
    v_fill = a_fill;
    v_border = a_border;
    v_border2 = a_border2;
    v_border_g = a_border_g;
    v_border_w = a_border_w;
    v_shape = a_shape;
    v_device = device;
    v_fill2 = a_fill2;
    v_grad = a_grad;
    v_stops = a_stops;
    v_extent = a_extent;
    v_notch = a_ranges.xy;
    v_flip = a_ranges.zw;
    v_scale = s;
}
