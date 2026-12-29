// 雾面提词条：把背后那一小块画面柔化、压暗，再叠文字。文字是 sRGB、不预乘透明度。
// 混色在“普通屏的亮度曲线”上做，和网页定稿一致；直接在 HDR10 的曲线上混会重一倍（第一版样品就错在这）。
// 贴图只增不减，可能比这张图大：图多大、雾多大一律看传进来的数，不看贴图尺寸。
cbuffer C : register(b0)
{
    int2 at;        // 图的左上角在画面的哪里（可以是负数）
    int space;      // 1 普通屏 2 scRGB 3 HDR10
    float dim;      // 压暗
    float sigma;    // 柔化的高斯标准差（像素）
    float opacity;  // 整条的不透明度
    int2 cells;     // 雾图大小，长宽各是图的四分之一
    int2 lo;        // 图里落在画面内的那一块：[lo, hi)
    int2 hi;
    uint body_y;    // 低 16 位 body_top，高 16 位 body_bottom（静止时只画正文行）
    uint n_pieces;  // 活跃小图数量（0 = 静止路径）
    float mist_mix; // 雾的插值进度（0 起点雾，1 终点雾）
    uint pad0;
    uint4 pieces[10]; // 小图压包：x=src_xy, y=src_wh, z=dst_xy(定点), w=inv_s|alpha(定点)
}
Texture2D<float4> text : register(t0);
Texture2D<float> mist : register(t1);
Texture2D<float4> behind : register(t2);      // 背后画面的副本，和 text 一样的坐标
Texture2D<float> mist2 : register(t3);        // 起点那张雾（动画时线性过渡到 mist）

float4 vs(uint i : SV_VertexID) : SV_Position { return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0, 1); }

static const float3x3 WIDE = {.6274039, .3292830, .0433131, .0690973, .9195404, .0113623, .0163914, .0880133, .8955953};   // 普通色域到 HDR10 色域
float3 curve(float3 l) { return l <= .0031308 ? l * 12.92 : 1.055 * pow(max(l, 1e-6), 1 / 2.4) - .055; }                    // 1 = 白字的亮度，可以超过 1
float3 uncurve(float3 c) { return c <= .04045 ? c / 12.92 : pow(max(c + .055, 0) / 1.055, 2.4); }
float3 pq(float3 n) { float3 y = pow(saturate(n / 10000), .1593017578125); return pow((.8359375 + 18.8515625 * y) / (1 + 18.6875 * y), 78.84375); }
float3 unpq(float3 v) { float3 e = pow(saturate(v), 1 / 78.84375); return 10000 * pow(max(e - .8359375, 0) / (18.8515625 - 18.6875 * e), 1 / .1593017578125); }
float3 enter(float3 c) { return space == 3 ? curve(unpq(c) / 203) : space == 2 ? curve(max(c, 0) * 80 / 203) : c; }
float3 leave(float3 c) { return space == 3 ? pq(uncurve(c) * 203) : space == 2 ? uncurve(c) * 203 / 80 : c; }

// 雾是四分之一大小，双线性放大
float fog1(int2 q)
{
    float2 p = (q + .5) / 4 - .5;
    int2 i = int2(floor(p));
    float2 f = p - i;
    float c00 = mist.Load(int3(clamp(i, 0, cells - 1), 0));
    float c10 = mist.Load(int3(clamp(i + int2(1, 0), 0, cells - 1), 0));
    float c01 = mist.Load(int3(clamp(i + int2(0, 1), 0, cells - 1), 0));
    float c11 = mist.Load(int3(clamp(i + int2(1, 1), 0, cells - 1), 0));
    return lerp(lerp(c00, c10, f.x), lerp(c01, c11, f.x), f.y);
}

float fog2(int2 q)
{
    float2 p = (q + .5) / 4 - .5;
    int2 i = int2(floor(p));
    float2 f = p - i;
    float c00 = mist2.Load(int3(clamp(i, 0, cells - 1), 0));
    float c10 = mist2.Load(int3(clamp(i + int2(1, 0), 0, cells - 1), 0));
    float c01 = mist2.Load(int3(clamp(i + int2(0, 1), 0, cells - 1), 0));
    float c11 = mist2.Load(int3(clamp(i + int2(1, 1), 0, cells - 1), 0));
    return lerp(lerp(c00, c10, f.x), lerp(c01, c11, f.x), f.y);
}

// 逐小图判断命中后再双线性取样：先乘透明度再插值免得字边发黑，按先后叠好
float4 sample_anim(int2 q)
{
    float3 acc_rgb = 0;
    float acc_a = 0;
    float2 qp = float2(q) + .5;
    [loop] for (uint i = 0; i < n_pieces; i++)
    {
        uint4 d = pieces[i];
        float2 src0 = float2(d.x & 0xFFFFu, d.x >> 16);
        float2 srcS = float2(d.y & 0xFFFFu, d.y >> 16);
        float2 dst0 = float2(float(d.z & 0xFFFFu) * .125 - 512.0, float(d.z >> 16) * .0625 - 512.0);
        float inv_s = float(d.w & 0xFFFFu) * (1.0 / 16384.0);
        float alpha = float(d.w >> 16) * (1.0 / 16384.0);
        float2 uv = (qp - dst0) * inv_s;
        if (uv.x >= 0.0 && uv.y >= 0.0 && uv.x < srcS.x && uv.y < srcS.y)
        {
            float2 sp = src0 + uv - .5;
            int2 i0 = int2(floor(sp));
            float2 f = sp - i0;
            int2 s_lo = int2(src0);
            int2 s_hi = int2(src0 + srcS) - 1;
            float4 c00 = text.Load(int3(clamp(i0, s_lo, s_hi), 0));
            float4 c10 = text.Load(int3(clamp(i0 + int2(1, 0), s_lo, s_hi), 0));
            float4 c01 = text.Load(int3(clamp(i0 + int2(0, 1), s_lo, s_hi), 0));
            float4 c11 = text.Load(int3(clamp(i0 + int2(1, 1), s_lo, s_hi), 0));
            float4 p00 = float4(c00.rgb * c00.a, c00.a);
            float4 p10 = float4(c10.rgb * c10.a, c10.a);
            float4 p01 = float4(c01.rgb * c01.a, c01.a);
            float4 p11 = float4(c11.rgb * c11.a, c11.a);
            float4 pm = lerp(lerp(p00, p10, f.x), lerp(p01, p11, f.x), f.y);
            if (pm.a > 1e-5)
            {
                float a_eff = saturate(pm.a * alpha);
                float3 col = pm.rgb / pm.a;
                acc_rgb = col * a_eff + acc_rgb * (1.0 - a_eff);
                acc_a = a_eff + acc_a * (1.0 - a_eff);
            }
        }
    }
    return acc_a > 1e-5 ? float4(acc_rgb / acc_a, acc_a) : float4(0, 0, 0, 0);
}

float4 blend_fog(int2 q, float4 t, float m)
{
    clip(max(m, t.a) - .002);                 // 雾外面原样不动
    float3 sharp = enter(behind.Load(int3(q, 0)).rgb);
    float3 back = sharp;
    if (m > 0)
    {
        float3 sum = 0;
        float all = 0;
        [loop] for (int i = 0; i < 40; i++)   // 向日葵式取样，近似高斯
        {
            float r = sqrt((i + .5) / 40) * 2.2, a = i * 2.39996323, w = exp(-.5 * r * r);
            int2 s = clamp(q + int2(round(r * sigma * float2(cos(a), sin(a)))), lo, hi - 1);
            sum += behind.Load(int3(s, 0)).rgb * w;
            all += w;
        }
        back = lerp(sharp, enter(sum / all), pow(saturate(m), .6)) * (1 - dim * m);
    }
    float3 ink = space == 3 ? curve(mul(WIDE, uncurve(t.rgb))) : t.rgb;
    return float4(leave(lerp(sharp, lerp(back, ink, t.a), opacity)), 1);
}

// 静止路径：与改前完全独立的轻量着色器，不占动画分支寄存器，只在 body 范围内取文字
float4 ps(float4 p : SV_Position) : SV_Target
{
    int2 q = int2(p.xy) - at;
    int b_top = int(body_y & 0xFFFFu);
    int b_bot = int(body_y >> 16);
    float4 t = (q.y >= b_top && q.y < b_bot) ? text.Load(int3(q, 0)) : float4(0, 0, 0, 0);
    return blend_fog(q, t, fog1(q));
}

// 动画路径：按小图逐像素反算双线性采样，并把起点雾线性过渡到终点雾
float4 ps_anim(float4 p : SV_Position) : SV_Target
{
    int2 q = int2(p.xy) - at;
    float4 t = sample_anim(q);
    float m = mist_mix < 1.0 ? lerp(fog2(q), fog1(q), mist_mix) : fog1(q);
    return blend_fog(q, t, m);
}
