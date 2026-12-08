// One ellipse: a filled body and an optional stroke, sharing one quad.

VsOut main(VsIn input) {
    float s = sqrt(abs(input.a_m.x * input.a_m.w - input.a_m.y * input.a_m.z));
    float smin = max(min(length(float2(input.a_m.x, input.a_m.y)),
                         length(float2(input.a_m.z, input.a_m.w))), 1e-5);
    // The quad reaches past the stroke and the feather: a pixel centred outside the curve
    // still takes coverage from it.
    float2 reach = input.a_radii + input.a_width * 0.5 + AA / smin;
    float2 local = input.a_centre + (input.a_unit * 2.0 - 1.0) * reach;
    float2 device = float2(
        input.a_m.x * local.x + input.a_m.z * local.y + input.a_t.x,
        input.a_m.y * local.x + input.a_m.w * local.y + input.a_t.y
    );
    VsOut output;
    output.position = float4(device_to_ndc(device), 0.0, 1.0);
    output.v_device = device;
    output.v_local = local - input.a_centre;
    output.v_radii = input.a_radii;
    output.v_width = input.a_width;
    output.v_fill = input.a_fill;
    output.v_stroke = input.a_stroke;
    output.v_scale = s;
    return output;
}
