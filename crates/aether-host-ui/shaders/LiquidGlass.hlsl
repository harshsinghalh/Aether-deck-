#include "GlassGeometry.hlsli"
Texture2D<float4> Backdrop : register(t0);
SamplerState LinearClamp : register(s0);
float4 main(float4 position : SV_Position) : SV_Target {
    float2 size = max(Size,1.0);
    float r = min(Radius,0.5*min(size.x,size.y));
    float2 n;
    float d = superellipse(position.xy-0.5*size,r,n);
    float edge = exp(min(d,0.0)*5.0/max(r,1.0));
    float2 bend = n * edge * min(8.0,r*0.20);
    float2 uv = (position.xy-bend)/size;
    float2 split = 0.12*bend/size;
    float3 sampleColor = float3(Backdrop.Sample(LinearClamp,uv+split).r,
                                Backdrop.Sample(LinearClamp,uv).g,
                                Backdrop.Sample(LinearClamp,uv-split).b);
    float raw = dot(sampleColor,float3(0.2126,0.7152,0.0722));
    float3 base = sampleColor/(1.0+1.65*raw)+float3(0.025,0.049,0.058);
    float side = dot(normalize(float2(-0.59,-0.81)+0.30*Deflection),n);
    float fresnel = edge*edge*(0.025+0.15*max(0.0,side));
    float rim = 1.0-smoothstep(0.55,1.55,abs(d+0.9));
    float lathe = 1.0-smoothstep(0.15,1.0,abs(d+5.0));
    float3 color = base*(1.0-0.30*Press)+fresnel+rim*(0.24+0.21*side)+lathe*0.065;
    color += Press*float3(0.02,0.14,0.26)*edge;
    float alpha = (1.0-smoothstep(-1.0,0.0,d))*saturate(0.59+0.18*edge+rim*0.20);
    return float4(saturate(color)*alpha,alpha);
}
