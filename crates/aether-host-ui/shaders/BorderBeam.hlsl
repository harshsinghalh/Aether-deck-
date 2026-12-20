#include "GlassGeometry.hlsli"
float4 main(float4 position : SV_Position) : SV_Target {
    float2 pos = position.xy-0.5*Size;
    float2 n;
    float d = superellipse(pos,min(Radius,0.5*min(Size.x,Size.y)),n)+1.5;
    float2 s = pos/max(0.5*Size,1.0);
    float2 dir = s/max(length(s),0.0001);
    float hot = exp(-22.0*max(0.0,1.0-dot(dir,float2(cos(Phase),sin(Phase)))));
    float a = (0.26+0.70*hot)*exp(-d*d*0.61);
    float3 col = lerp(float3(0.071,0.408,0.784),float3(0.36,0.765,0.616),hot);
    return float4(col*a,a);
}
