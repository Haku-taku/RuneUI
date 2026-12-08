// One cast shadow: a Gaussian falloff of the caster's silhouette, optionally cut at a surface.

VsOut main(VsIn input) {
    float s = sqrt(abs(input.a_m.x * input.a_m.w - input.a_m.y * input.a_m.z));
    float smin = max(min(length(float2(input.a_m.x, input.a_m.y)),
                         length(float2(input.a_m.z, input.a_m.w))), 1e-5);
    // Grow by the casting band, three sigma of the Gaussian, and the offset: the whole
    // gradient fits.
    float pad = input.a_ring * 0.5 + input.a_blur * 1.5
        + max(abs(input.a_offset.x), abs(input.a_offset.y));
    // An inset cast runs from the caster boundary out to the surface edge, so the quad has
    // to cover both; an outer one is gone three sigma past its own caster anyway.
    float4 area = input.a_rect;
    bool has_cut = input.a_cut.z > 0.0 && input.a_cut.w > 0.0;
    if (has_cut) {
        float2 lo = min(input.a_rect.xy, input.a_cut.xy);
        float2 hi = max(input.a_rect.xy + input.a_rect.zw, input.a_cut.xy + input.a_cut.zw);
        area = float4(lo, hi - lo);
    }
    float2 origin = area.xy - pad;
    float2 size = area.zw + 2.0 * pad;
    // Reaches `AA` past the falloff so the outermost covered pixel is still rasterised.
    float pad_aa = AA / smin;
    float2 local = origin - pad_aa + input.a_unit * (size + 2.0 * pad_aa);
    float2 device = float2(
        input.a_m.x * local.x + input.a_m.z * local.y + input.a_t.x,
        input.a_m.y * local.x + input.a_m.w * local.y + input.a_t.y
    );
    VsOut output;
    output.position = float4(device_to_ndc(device), 0.0, 1.0);
    // Evaluate the SDF in the caster's own space, from the real device position, with the
    // caster moved by `(dx, dy)`: the offset has to reach the distance, not just the quad.
    output.v_local = local - (input.a_rect.xy + input.a_rect.zw * 0.5
                              + input.a_offset);
    output.v_half = input.a_rect.zw * 0.5;
    output.v_radius = input.a_radius;
    output.v_colour = input.a_colour;
    output.v_blur = input.a_blur;
    output.v_shape = input.a_shape;
    output.v_ring = input.a_ring;
    // The surface stays put; only the cast it bounds moves with the offset.
    output.v_cut_local = local - (input.a_cut.xy + input.a_cut.zw * 0.5);
    output.v_cut_half = input.a_cut.zw * 0.5;
    output.v_cut_radius = input.a_cut_radius;
    output.v_inset = input.a_inset;
    output.v_device = device;
    output.v_scale = s;
    return output;
}
