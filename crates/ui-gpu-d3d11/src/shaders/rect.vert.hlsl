// One filling quad: a rounded box with its fill and its stroke, both possibly gradients.

VsOut main(VsIn input) {
    float s = sqrt(abs(input.a_m.x * input.a_m.w - input.a_m.y * input.a_m.z));
    float smin = max(min(length(float2(input.a_m.x, input.a_m.y)),
                         length(float2(input.a_m.z, input.a_m.w))), 1e-5);
    // Reaches `AA` past the box, so a pixel centred just outside it still gets a fragment.
    float pad = AA / smin;
    float2 local = input.a_rect.xy - pad + input.a_unit * (input.a_rect.zw + 2.0 * pad);
    float2 device = float2(
        input.a_m.x * local.x + input.a_m.z * local.y + input.a_t.x,
        input.a_m.y * local.x + input.a_m.w * local.y + input.a_t.y
    );
    VsOut output;
    output.position = float4(device_to_ndc(device), 0.0, 1.0);
    output.v_local = local - (input.a_rect.xy + input.a_rect.zw * 0.5);
    output.v_half = input.a_rect.zw * 0.5;
    output.v_radius = input.a_radius;
    output.v_fill = input.a_fill;
    output.v_border = input.a_border;
    output.v_border2 = input.a_border2;
    output.v_border_g = input.a_border_g;
    output.v_border_w = input.a_border_w;
    output.v_shape = input.a_shape;
    output.v_device = device;
    output.v_fill2 = input.a_fill2;
    output.v_grad = input.a_grad;
    output.v_stops = input.a_stops;
    output.v_extent = input.a_extent;
    output.v_notch = input.a_ranges.xy;
    output.v_flip = input.a_ranges.zw;
    output.v_scale = s;
    return output;
}
