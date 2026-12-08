
precision highp float;
in vec2 a_unit;
in vec2 a_centre;   // device pixels
in vec2 a_radii;    // semi-axes, device pixels
in float a_width;   // stroke width, device pixels; 0 strokes nothing
in vec4 a_fill;     // straight rgb + alpha
in vec4 a_stroke;   // straight rgb + alpha
in vec4 a_m;        // affine: m11, m12, m21, m22
in vec2 a_t;        // affine translation
uniform vec2 u_viewport;
out vec2 v_device;
out vec2 v_local;
out vec2 v_radii;
out float v_width;
out vec4 v_fill;
out vec4 v_stroke;
out float v_scale;
void main() {
    float s = sqrt(abs(a_m.x * a_m.w - a_m.y * a_m.z));
    float smin = max(min(length(vec2(a_m.x, a_m.y)), length(vec2(a_m.z, a_m.w))), 1e-5);
    // The quad reaches past the stroke and the feather: a pixel centred outside the curve
    // still takes coverage from it.
    vec2 reach = a_radii + a_width * 0.5 + AA / smin;
    vec2 local = a_centre + (a_unit * 2.0 - 1.0) * reach;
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
    v_radii = a_radii;
    v_width = a_width;
    v_fill = a_fill;
    v_stroke = a_stroke;
    v_scale = s;
}
