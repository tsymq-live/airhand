// Anti-aliased BT.709 limited-range BGRA -> NV12 converter for desktop text fidelity.
// Pass 1 (ps_y) writes luma (R8_UNORM at W x H).
// Pass 2 (ps_uv) writes interleaved MPEG-2 left-sited chroma (R8G8_UNORM at W/2 x H/2)
// using a [0.25, 0.5, 0.25] x [0.5, 0.5] kernel with equal even/odd horizontal column weights
// to cancel Windows ClearType RGB subpixel fringes without 1-pixel phase color cast.
Texture2D<float4> src : register(t0);
SamplerState lin : register(s0);

cbuffer Params : register(b0) {
    float2 origin;
    float2 stepX;
    float2 stepY;
    float2 ySub;
};

float3 sampleAt(float2 p) {
    return src.SampleLevel(lin, origin + p.x * stepX + p.y * stepY, 0).rgb;
}

float4 vs_main(uint id : SV_VertexID) : SV_Position {
    // One clockwise triangle covers the viewport, with no vertex buffer.
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}

float ps_y(float4 pos : SV_Position) : SV_Target {
    float3 rgb;
    if (ySub.x > 0.0 || ySub.y > 0.0) {
        rgb = 0.25 * (
            sampleAt(pos.xy + float2(-ySub.x, -ySub.y)) +
            sampleAt(pos.xy + float2( ySub.x, -ySub.y)) +
            sampleAt(pos.xy + float2(-ySub.x,  ySub.y)) +
            sampleAt(pos.xy + float2( ySub.x,  ySub.y))
        );
    } else {
        rgb = sampleAt(pos.xy);
    }
    float y = (16.0 + 219.0 * dot(rgb, float3(0.2126, 0.7152, 0.0722))) / 255.0;
    return saturate(y);
}

float2 ps_uv(float4 pos : SV_Position) : SV_Target {
    float2 b = pos.xy * 2.0; // (2*cx + 1.0, 2*cy + 1.0)
    float xL = b.x - 1.5;    // 2*cx - 0.5
    float xC = b.x - 0.5;    // 2*cx + 0.5
    float xR = b.x + 0.5;    // 2*cx + 1.5
    float y0 = b.y - 0.5;    // 2*cy + 0.5
    float y1 = b.y + 0.5;    // 2*cy + 1.5
    float3 rgb =
        0.125 * sampleAt(float2(xL, y0)) +
        0.250 * sampleAt(float2(xC, y0)) +
        0.125 * sampleAt(float2(xR, y0)) +
        0.125 * sampleAt(float2(xL, y1)) +
        0.250 * sampleAt(float2(xC, y1)) +
        0.125 * sampleAt(float2(xR, y1));
    float cb = (128.0 + 224.0 * dot(rgb, float3(-0.1145721, -0.3854279, 0.5))) / 255.0;
    float cr = (128.0 + 224.0 * dot(rgb, float3(0.5, -0.4541529, -0.0458471))) / 255.0;
    return saturate(float2(cb, cr));
}
