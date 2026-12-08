
precision highp float;
in vec2 a_unit;
in vec2 a_centre;   // device pixels
in vec4 a_geom;     // outer radius, inner radius, start turns, sweep turns
in vec4 a_fill;     // straight rgb + alpha
in float a_caps;    // 1 = round caps at both ends
in vec4 a_m;        // affine: m11, m12, m21, m22
in vec2 a_t;        // affine translation
uniform vec2 u_viewport;
out vec2 v_device;
out vec2 v_local;
out vec4 v_geom;
out vec4 v_fill;
out float v_caps;
out float v_scale;
void main() {
    float s = sqrt(abs(a_m.x * a_m.w - a_m.y * a_m.z));
    float smin = max(min(length(vec2(a_m.x, a_m.y)), length(vec2(a_m.z, a_m.w))), 1e-5);
    // Reaches `AA` past the outer radius: the feather also covers pixels centred outside it.
    vec2 local = a_centre + (a_unit * 2.0 - 1.0) * (a_geom.x + AA / smin);
    vec2 device = vec2(
        a_m.x * local.x + a_m.z * local.y + a_t.x,
        a_m.y * local.x + a_m.w * local.y + a_t.y
    );
    vec2 ndc = vec2(
        device.x / u_viewport.x * 2.0 - 1.0,
        device.y / u_viewport.y * 2.0 - 1.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_device = device;
    v_local = local - a_centre;
    v_geom = a_geom;
    v_fill = a_fill;
    v_caps = a_caps;
    v_scale = s;
}
