// One ring sector: an annulus clipped to an angular sweep, with optional round caps.

VsOut main(VsIn input) {
    float s = sqrt(abs(input.a_m.x * input.a_m.w - input.a_m.y * input.a_m.z));
    float smin = max(min(length(float2(input.a_m.x, input.a_m.y)),
                         length(float2(input.a_m.z, input.a_m.w))), 1e-5);
    // Reaches `AA` past the outer radius: the feather also covers pixels centred outside it.
    float2 local = input.a_centre
        + (input.a_unit * 2.0 - 1.0) * (input.a_geom.x + AA / smin);
    float2 device = float2(
        input.a_m.x * local.x + input.a_m.z * local.y + input.a_t.x,
        input.a_m.y * local.x + input.a_m.w * local.y + input.a_t.y
    );
    VsOut output;
    output.position = float4(device_to_ndc(device), 0.0, 1.0);
    output.v_device = device;
    output.v_local = local - input.a_centre;
    output.v_geom = input.a_geom;
    output.v_fill = input.a_fill;
    output.v_caps = input.a_caps;
    output.v_scale = s;
    return output;
}
