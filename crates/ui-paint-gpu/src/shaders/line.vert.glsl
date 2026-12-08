precision highp float;
in vec2 a_unit;
in vec2 a_from;     // device pixels
in vec2 a_to;       // device pixels
in float a_width;   // stroke width, device pixels
in vec4 a_fill;     // straight rgb + alpha
in vec4 a_m;        // affine: m11, m12, m21, m22
in vec2 a_t;        // affine translation
uniform vec2 u_viewport;
out vec2 v_device;
out vec2 v_from;
out vec2 v_to;
out float v_width;
out vec4 v_fill;
void main() {
    float s = sqrt(abs(a_m.x * a_m.w - a_m.y * a_m.z));
    vec2 from = vec2(
        a_m.x * a_from.x + a_m.z * a_from.y + a_t.x,
        a_m.y * a_from.x + a_m.w * a_from.y + a_t.y
    );
    vec2 to = vec2(
        a_m.x * a_to.x + a_m.z * a_to.y + a_t.x,
        a_m.y * a_to.x + a_m.w * a_to.y + a_t.y
    );
    float width = a_width * s;
    // The quad is the segment's bounding box plus the stroke and the feather.
    float reach = width * 0.5 + AA;
    vec2 lo = min(from, to) - reach;
    vec2 hi = max(from, to) + reach;
    vec2 device = mix(lo, hi, a_unit);
    vec2 ndc = vec2(
        device.x / u_viewport.x * 2.0 - 1.0,
        device.y / u_viewport.y * 2.0 - 1.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_device = device;
    v_from = from;
    v_to = to;
    v_width = width;
    v_fill = a_fill;
}
