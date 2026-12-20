// Backdrop and render target share local pixel coordinates, origin at (0,0).
// b0 packs exactly two 16-byte registers. Return premultiplied RGBA.
cbuffer Material : register(b0) {
    float2 Size;
    float Radius;
    float Phase;
    float2 Deflection;
    float Press;
    float Level;
};

float superellipse(float2 pos, float radius, out float2 normal) {
    float2 q = abs(pos) - 0.5 * Size + radius;
    float2 v = max(q,0.0);
    float2 square = v*v;
    float2 grad = v*square;
    normal = sign(pos) * grad / max(length(grad),0.001);
    return sqrt(sqrt(dot(square,square))) + min(max(q.x,q.y),0.0) - radius;
}
