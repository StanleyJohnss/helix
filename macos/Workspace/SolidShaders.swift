/// Compiled on the device when the first model opens, so a build needs no Metal toolchain.
let helixSolidShaders = """
#include <metal_stdlib>
using namespace metal;

struct Frame {
    float4x4 matrix;
    float4 eye;
    float4 right, up, back;
    float4 plane;      // Keeps points with dot(plane, p) >= 0.
    float4 ink, accent, paper;
    float2 size;       // Pixels.
    float ground, radius;
    float4 middle;
    float dark, line;
    uint cut, pad;
};
struct Part {
    float4x4 pose;
    float4 color;
    float metallic, roughness, alpha, bend;
    float top;         // Of the heat scale.
    int face;          // Chosen face, or -1.
    uint paint;        // 0 material, 1 print marks, 2 heat, 3 flat.
    uint chosen, id, pad0, pad1, pad2;
};
struct Vertex { packed_float3 position; packed_float3 normal; uint source; };
struct Edge { packed_float3 a, b; };

struct Out {
    float4 position [[position]];
    float clip [[clip_distance]] [1];
    float3 at [[user(at)]];
    float3 normal [[user(normal)]];
    float heat [[user(heat)]];
};
struct In {
    float4 position [[position]];
    float3 at [[user(at)]];
    float3 normal [[user(normal)]];
    float heat [[user(heat)]];
};

vertex Out solid_vertex(uint id [[vertex_id]], constant Frame &frame [[buffer(0)]], constant Part &part [[buffer(1)]],
                        const device Vertex *vertices [[buffer(2)]], const device packed_float4 *extras [[buffer(3)]]) {
    float3 p = float3(vertices[id].position);
    Out out;
    out.heat = 0;
    if (part.paint == 2) {
        float4 extra = float4(extras[id]);
        p += extra.yzw * part.bend;
        out.heat = extra.x;
    }
    float4 world = part.pose * float4(p, 1);
    out.position = frame.matrix * world;
    out.clip[0] = frame.cut ? dot(frame.plane, world) : 1;
    out.at = world.xyz;
    out.normal = (part.pose * float4(float3(vertices[id].normal), 0)).xyz;
    return out;
}

static float3 linear(float3 c) { return pow(max(c, 0), 2.2); }
static float3 screen(float3 c) {
    c = max(c, 0);
    c = c * (1 + c * 0.12) / (1 + c * 0.55) * 1.3;
    return pow(saturate(c), 1 / 2.2);
}

static float3 ramp(float t) {
    const float3 stops[5] = { float3(0.17, 0.28, 0.72), float3(0.12, 0.63, 0.75), float3(0.35, 0.75, 0.35),
                              float3(0.98, 0.8, 0.2), float3(0.85, 0.15, 0.13) };
    t = saturate(t) * 4;
    int i = min(int(t), 3);
    return mix(stops[i], stops[i + 1], t - i);
}

static float3 light(float3 n, float3 v, float3 l, float3 power, float3 base, float3 f0, float rough) {
    float nl = saturate(dot(n, l));
    if (nl <= 0) return 0;
    float3 h = normalize(l + v);
    float nv = max(dot(n, v), 1e-3), nh = saturate(dot(n, h)), vh = saturate(dot(v, h));
    float a = rough * rough, a2 = a * a;
    float d = nh * nh * (a2 - 1) + 1;
    float k = (rough + 1) * (rough + 1) / 8;
    float g = nl / (nl * (1 - k) + k) * nv / (nv * (1 - k) + k);
    float3 f = f0 + (1 - f0) * pow(1 - vh, 5);
    float3 specular = a2 / (M_PI_F * d * d) * g * f / (4 * nl * nv + 1e-4);
    return ((1 - f) * base / M_PI_F + specular) * power * nl;
}

/// A studio: bright above, a soft box behind the viewer's shoulder, dim floor.
static float3 room(float3 d, constant Frame &frame, float rough) {
    float3 sky = mix(float3(0.34, 0.35, 0.38), float3(0.95, 0.97, 1.0), smoothstep(-0.35, 0.9, d.z));
    float3 box = normalize(frame.back.xyz + frame.up.xyz * 1.1 - frame.right.xyz * 0.8);
    float soft = mix(0.05, 0.6, rough);
    return sky * 0.75 + smoothstep(0.86 - soft, 0.94, dot(d, box)) * 1.1 * (1 - rough * 0.6);
}

fragment float4 solid_fragment(In in [[stage_in]], bool front [[front_facing]], uint triangle [[primitive_id]],
                               constant Frame &frame [[buffer(0)]], constant Part &part [[buffer(1)]],
                               const device uint *faces [[buffer(2)]], const device uchar *marks [[buffer(3)]]) {
    if (part.paint == 3) return part.color;
    float3 n = normalize(in.normal);
    float3 v = normalize(frame.eye.xyz - in.at);
    if (dot(n, v) < 0 && !front) n = -n;
    float3 color = part.color.rgb;
    float metal = part.metallic, rough = clamp(part.roughness, 0.12, 1.0);
    if (part.paint == 1) {
        uchar mark = marks[triangle];
        color = mark == 1 ? float3(0.93, 0.35, 0.18) : mark == 2 ? float3(0.98, 0.74, 0.16) : float3(0.66, 0.69, 0.72);
        metal = 0; rough = 0.7;
    } else if (part.paint == 2) {
        color = ramp(in.heat / max(part.top, 1e-6));
        metal = 0; rough = 0.75;
    }
    if (part.chosen) color = mix(color, frame.accent.rgb, faces[triangle] == uint(part.face) ? 0.72 : 0.26);
    float3 base = linear(color);
    float3 f0 = mix(float3(0.04), base, metal);
    float3 matte = base * (1 - metal);
    float3 r = frame.right.xyz, u = frame.up.xyz, b = frame.back.xyz;
    float3 sum = light(n, v, normalize(b + u * 1.1 - r * 0.8), float3(2.5, 2.45, 2.35), matte, f0, rough);
    sum += light(n, v, normalize(b * 0.5 + u * 0.25 + r), float3(0.85, 0.92, 1.05), matte, f0, rough);
    sum += light(n, v, normalize(-b * 0.8 + u), float3(1.0), matte, f0, rough);
    float nv = saturate(dot(n, v));
    float3 f = f0 + (max(float3(1 - rough), f0) - f0) * pow(1 - nv, 5);
    sum += matte * mix(0.26, 0.52, n.z * 0.5 + 0.5);
    sum += room(reflect(-v, n), frame, rough) * f * mix(0.85, 0.45, rough);
    float alpha = part.alpha;
    if (alpha < 1) alpha = mix(alpha, 0.75, pow(1 - nv, 2.5));
    return float4(screen(sum), alpha);
}

struct LineOut {
    float4 position [[position]];
    float clip [[clip_distance]] [1];
};

/// Each edge is a quad `line` pixels wide, a little nearer than its surface.
vertex LineOut edge_vertex(uint id [[vertex_id]], constant Frame &frame [[buffer(0)]], constant Part &part [[buffer(1)]],
                           const device Edge *edges [[buffer(2)]]) {
    const float2 corner[6] = { float2(0, -1), float2(1, -1), float2(1, 1), float2(0, -1), float2(1, 1), float2(0, 1) };
    Edge edge = edges[id / 6];
    float4 wa = part.pose * float4(float3(edge.a), 1), wb = part.pose * float4(float3(edge.b), 1);
    float4 a = frame.matrix * wa, b = frame.matrix * wb;
    float near = 1e-4 * frame.radius;
    LineOut out;
    out.clip[0] = -1;
    if (a.w < near && b.w < near) { out.position = float4(0, 0, 2, 1); return out; }
    if (a.w < near) { float t = (near - a.w) / (b.w - a.w); a = mix(a, b, t); wa = mix(wa, wb, t); }
    if (b.w < near) { float t = (near - b.w) / (a.w - b.w); b = mix(b, a, t); wb = mix(wb, wa, t); }
    float2 way = (b.xy / b.w - a.xy / a.w) * frame.size;
    float length2 = dot(way, way);
    way = length2 > 1e-8 ? way / sqrt(length2) : float2(1, 0);
    float2 c = corner[id % 6];
    float4 p = c.x < 0.5 ? a : b;
    float2 side = float2(-way.y, way.x) * c.y + way * (c.x * 2 - 1) * 0.4;
    p.xy += side * frame.line / frame.size * p.w;
    p.z -= 6e-5 * p.w;
    out.position = p;
    out.clip[0] = frame.cut ? dot(frame.plane, c.x < 0.5 ? wa : wb) + 1e-4 * frame.radius : 1;
    return out;
}
fragment float4 edge_fragment(constant float4 &color [[buffer(4)]]) { return color; }

struct FlatOut { float4 position [[position]]; float3 at; };

/// The cut itself, drawn where the stencil says the part is solid.
vertex FlatOut cap_vertex(uint id [[vertex_id]], constant Frame &frame [[buffer(0)]]) {
    float3 n = frame.plane.xyz;
    float3 a = normalize(abs(n.z) < 0.9 ? cross(n, float3(0, 0, 1)) : cross(n, float3(1, 0, 0))), b = cross(n, a);
    float2 c = float2(id & 1 ? 1 : -1, id & 2 ? 1 : -1) * frame.radius * 4;
    float3 middle = frame.middle.xyz - n * (dot(n, frame.middle.xyz) + frame.plane.w);
    FlatOut out;
    out.at = middle + a * c.x + b * c.y;
    out.position = frame.matrix * float4(out.at, 1);
    return out;
}
fragment float4 cap_fragment(FlatOut in [[stage_in]], constant Frame &frame [[buffer(0)]], constant Part &part [[buffer(1)]]) {
    float stripe = fract((in.position.x + in.position.y) / 14.0);
    float hatch = smoothstep(0.0, 0.08, stripe) * smoothstep(0.24, 0.16, stripe);
    float3 color = mix(part.color.rgb, frame.accent.rgb, part.chosen ? 0.4 : 0.0);
    color = mix(color, float3(1), 0.18) * (1 - 0.16 * hatch);
    return float4(color, 1);
}

vertex FlatOut ground_vertex(uint id [[vertex_id]], constant Frame &frame [[buffer(0)]]) {
    float2 c = float2(id & 1 ? 1 : -1, id & 2 ? 1 : -1) * frame.radius * 6;
    FlatOut out;
    out.at = float3(frame.middle.xy + c, frame.ground - frame.radius * 6e-4);
    out.position = frame.matrix * float4(out.at, 1);
    return out;
}

static float lines(float2 p, float step, float2 wide) {
    float2 d = abs(fract(p / step - 0.5) - 0.5) * step;
    float2 a = 1 - smoothstep(wide * 0.5, wide * 1.5, d);
    // Lines closer than a few pixels would only be noise.
    return max(a.x, a.y) * smoothstep(4.0, 12.0, step / max(wide.x, wide.y));
}

fragment float4 ground_fragment(FlatOut in [[stage_in]], constant Frame &frame [[buffer(0)]],
                                texture2d<float> shadow [[texture(0)]]) {
    constexpr sampler smooth(filter::linear, address::clamp_to_zero);
    float2 p = in.at.xy;
    float2 wide = max(fwidth(p), 1e-6);
    float far = length(p - frame.middle.xy) / frame.radius;
    float fade = 1 - smoothstep(1.6, 5.5, far);
    float grid = max(max(lines(p, 1, wide) * 0.10, lines(p, 10, wide) * 0.20), lines(p, 100, wide) * 0.34);
    bool above = frame.eye.z > frame.ground;
    float2 uv = (p - frame.middle.xy) / (frame.radius * 4) + 0.5;
    float dim = above ? shadow.sample(smooth, float2(uv.x, 1 - uv.y)).r * mix(0.34, 0.6, frame.dark) : 0;
    grid *= fade * (above ? 1 : 0.5);
    float alpha = dim + grid * (1 - dim);
    float3 color = frame.ink.rgb * grid * (1 - dim);
    return float4(color, alpha);
}

struct ShadeOut { float4 position [[position]]; float clip [[clip_distance]] [1]; float height [[user(height)]]; };
struct ShadeIn { float4 position [[position]]; float height [[user(height)]]; };
vertex ShadeOut shade_vertex(uint id [[vertex_id]], constant Frame &frame [[buffer(0)]], constant Part &part [[buffer(1)]],
                             const device Vertex *vertices [[buffer(2)]]) {
    float3 p = (part.pose * float4(float3(vertices[id].position), 1)).xyz;
    ShadeOut out;
    out.position = float4((p.xy - frame.middle.xy) / (frame.radius * 2), 0.5, 1);
    out.height = (p.z - frame.ground) / frame.radius;
    out.clip[0] = frame.cut ? dot(frame.plane, float4(p, 1)) : 1;
    return out;
}
fragment float4 shade_fragment(ShadeIn in [[stage_in]]) { return float4(exp(-max(in.height, 0.0) * 3.5)); }

fragment uint2 pick_fragment(In in [[stage_in]], uint triangle [[primitive_id]], constant Part &part [[buffer(1)]]) {
    return uint2(part.id + 1, triangle);
}
fragment uint2 pick_cap_fragment(constant Part &part [[buffer(1)]]) { return uint2(part.id + 1, 0xffffffff); }
"""
