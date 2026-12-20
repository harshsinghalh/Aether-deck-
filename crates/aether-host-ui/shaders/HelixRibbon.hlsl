#include "GlassGeometry.hlsli"
float4 main(float4 position : SV_Position) : SV_Target {
    float2 uv = position.xy/max(Size,1.0);
    float wave = uv.x*10.0-Phase;
    float y = (uv.y-0.5)*Size.y;
    float z = 0.5+0.5*cos(wave);
    float dy = sin(wave)*Size.y*(0.18+0.15*saturate(Level));
    float2 offset = float2(y-dy,y+dy)/max(0.7,Size.y*0.060);
    float2 strands = exp(-offset*offset);
    float a = strands.x*(0.35+0.65*z);
    float b = strands.y*(1.0-0.65*z)*(1.0-a);
    float3 col = a*float3(0.36,0.765,0.616)+b*float3(0.07,0.56,1.0);
    return float4(col,a+b)*smoothstep(0.0,0.1,min(uv.x,1.0-uv.x));
}
