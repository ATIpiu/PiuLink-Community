// FP16 scRGB desktop to the two SDR 4:2:0 render-target planes. A viewport
// covers the fitted image. The sampler clamps all chroma taps to that image.
Texture2D<float4> desktop : register(t0);
SamplerState bilinear : register(s0);
cbuffer Conversion : register(b0) {
    float4 y_coeff, u_coeff, v_coeff, ranges;
    float2 sample_offset;
    uint rotation;
    float white_scale;
};
struct Vertex {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
    float4 upper : TEXCOORD1;
    float4 lower : TEXCOORD2;
};
Vertex main_vs(uint id : SV_VertexID) {
    Vertex v;
    float2 uv = id == 0 ? float2(0,1) : (id == 1 ? float2(0,-1) : float2(2,1));
    v.position = float4(2*uv.x-1, 1-2*uv.y, 0, 1);
    if (rotation==1) uv=float2(1-uv.y,uv.x);
    else if (rotation==2) uv=1-uv;
    else if (rotation==3) uv=float2(uv.y,1-uv.x);
    float2 step=(rotation & 1) ? sample_offset.yx : sample_offset;
    v.uv=uv;
    float3 x=uv.x+float3(0.5,-0.5,-1.5)*step.x;
    v.upper=float4(x,uv.y-0.5*step.y);
    v.lower=float4(x,uv.y+0.5*step.y);
    return v;
}
float3 to_sdr(float3 rgb) {
    if (white_scale == 0) return saturate(rgb); // WGC BGRA is already encoded SDR.
    float3 x=saturate(rgb*white_scale);
    return x < 0.0031308 ? 12.92*x : 1.13005*sqrt(x-0.00228)-0.13448*x+0.005719;
}
float luma(Vertex v) : SV_Target {
    float3 rgb=to_sdr(desktop.Sample(bilinear,v.uv).rgb);
    return dot(y_coeff.xyz,rgb)+y_coeff.w;
}
float2 chroma(float3 linear_rgb) {
    float3 rgb=to_sdr(linear_rgb);
    return float2(dot(u_coeff.xyz,rgb)+u_coeff.w,dot(v_coeff.xyz,rgb)+v_coeff.w);
}
float2 chroma_native(Vertex v) : SV_Target {
    // Calculate the left tap in the vertex shader's coordinate system.
    float dx=(rotation & 1) ? sample_offset.y : sample_offset.x;
    return chroma((desktop.Sample(bilinear,v.uv).rgb+desktop.Sample(bilinear,v.uv-float2(dx,0)).rgb)*0.5);
}
float2 chroma_downscaled(Vertex v) : SV_Target {
    float3 sum=desktop.Sample(bilinear,v.upper.yw).rgb+desktop.Sample(bilinear,v.lower.yw).rgb;
    sum*=2;
    sum+=desktop.Sample(bilinear,v.upper.xw).rgb;
    sum+=desktop.Sample(bilinear,v.upper.zw).rgb;
    sum+=desktop.Sample(bilinear,v.lower.xw).rgb;
    sum+=desktop.Sample(bilinear,v.lower.zw).rgb;
    return chroma(sum*0.125);
}
