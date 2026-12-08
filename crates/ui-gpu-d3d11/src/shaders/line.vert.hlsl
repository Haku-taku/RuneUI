// One straight stroke: its quad is the segment's bounding box plus the stroke and feather.

VsOut main(VsIn input) {
    float s = sqrt(abs(input.a_m.x * input.a_m.w - input.a_m.y * input.a_m.z));
    float2 from = float2(
        input.a_m.x * input.a_from.x + input.a_m.z * input.a_from.y + input.a_t.x,
        input.a_m.y * input.a_from.x + input.a_m.w * input.a_from.y + input.a_t.y
    );
    float2 to = float2(
        input.a_m.x * input.a_to.x + input.a_m.z * input.a_to.y + input.a_t.x,
        input.a_m.y * input.a_to.x + input.a_m.w * input.a_to.y + input.a_t.y
    );
    float width = input.a_width * s;
    float reach = width * 0.5 + AA;
    float2 lo = min(from, to) - reach;
    float2 hi = max(from, to) + reach;
    float2 device = lerp(lo, hi, input.a_unit);
    VsOut output;
    output.position = float4(device_to_ndc(device), 0.0, 1.0);
    output.v_device = device;
    output.v_from = from;
    output.v_to = to;
    output.v_width = width;
    output.v_fill = input.a_fill;
    return output;
}
