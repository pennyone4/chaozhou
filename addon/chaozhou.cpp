// 潮轴的 ReShade 插件：把潮轴写在共享内存里的提词条画进游戏画面，背后做雾面（ADR-012）；
// 潮轴问的时候，把画好的画面里队伍栏那一小块抄给它认人，不问就不抄（ADR-013）。
// 只用 ReShade 官方插件接口。不读写游戏内存、不挂任何函数、不碰输入、不联网、不写文件。
// 那块共享内存是潮轴自己的，不是游戏内存。
// **struct Shared 与 src-tauri/src/plug.rs 一一对应，改一边必须改另一边，并改版本号及共享内存名里的数字。**
#include "reshade/reshade.hpp"
#include "build/vs.h"
#include "build/ps.h"
#include "build/ps_anim.h"
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <unordered_map>
#include <vector>

using namespace reshade::api;

extern "C" __declspec(dllexport) const char *NAME = "ChaoZhou";
extern "C" __declspec(dllexport) const char *DESCRIPTION = "Draws the ChaoZhou rotation strip inside the game frame.";

namespace
{
constexpr uint32_t MAGIC = 0x50535A43;      // "CZSP"
constexpr uint32_t VERSION = 3;
constexpr uint32_t MAX_W = 5120, MAX_H = 1792;
constexpr size_t TEXT_AT = 128;
constexpr size_t MIST_AT = TEXT_AT + size_t(MAX_W) * MAX_H * 4;
constexpr uint32_t PARTY_W = 512, PARTY_H = 1024;
constexpr size_t PARTY_AT = MIST_AT + size_t((MAX_W + 3) / 4) * ((MAX_H + 3) / 4);
constexpr size_t MOVE_AT = PARTY_AT + size_t(PARTY_W) * PARTY_H * 8;
constexpr size_t MIST2_AT = MOVE_AT + 1024;
constexpr size_t SHARED_SIZE = MIST2_AT + size_t((MAX_W + 3) / 4) * ((MAX_H + 3) / 4);
constexpr uint32_t MAX_PIECES = 10;
static_assert(MOVE_AT == 41468032 && MIST2_AT == 41469056 && SHARED_SIZE == 42042496, "v3 offsets must match plug.rs");

struct Piece
{
    uint16_t sx, sy, sw, sh;
    float x0, y0, s0, a0;
    float x1, y1, s1, a1;
    float fade_ms;
    uint32_t pad;
};
struct Move
{
    uint32_t count, pad;
    uint64_t born;
    uint32_t body_top, body_bottom, used_top, used_bottom;
    Piece pieces[MAX_PIECES];
};
static_assert(sizeof(Piece) == 48 && sizeof(Move) == 512 && offsetof(Move, born) == 8 && offsetof(Move, body_top) == 16 && offsetof(Move, pieces) == 32 && offsetof(Piece, x0) == 8 && offsetof(Piece, x1) == 24 && offsetof(Piece, fade_ms) == 40, "move layout must match plug.rs");

struct Look
{
    float opacity, dim, sigma;
    int32_t x, y;
    uint32_t w, h, mw, mh;
};
struct Shared
{
    uint32_t magic, version;
    std::atomic<uint32_t> seq;
    uint32_t image;
    Look look;
    uint32_t pad;
    std::atomic<uint64_t> app_beat, plug_beat;
    std::atomic<uint32_t> plug_w, plug_h;
    std::atomic<uint32_t> want[4];              // 潮轴要哪一块：左 上 宽 高
    std::atomic<uint32_t> ask, got;             // 问到第几次、答的是第几次
    std::atomic<uint32_t> got_w, got_h, got_kind, got_space;
    uint32_t reserved[2];
};
static_assert(sizeof(Shared) == TEXT_AT && offsetof(Shared, look) == 16 && offsetof(Shared, app_beat) == 56 && offsetof(Shared, plug_w) == 72 && offsetof(Shared, want) == 80 && offsetof(Shared, got) == 100 && offsetof(Shared, got_space) == 116, "layout must match plug.rs");

struct Texture
{
    resource res = {0};
    resource_view view = {0};
};
struct Old
{
    uint64_t frame;
    resource res;
    resource_view view;
};
struct StaticConstants
{
    int32_t x, y, space;
    float dim, sigma, opacity;
    int32_t cells_x, cells_y, lo_x, lo_y, hi_x, hi_y;
    uint32_t body_y;
};
struct Constants
{
    int32_t x, y, space;
    float dim, sigma, opacity;
    int32_t cells_x, cells_y, lo_x, lo_y, hi_x, hi_y;
    uint32_t body_y;
    uint32_t n_pieces;
    float mist_mix;
    uint32_t pad0;
    uint32_t pieces[MAX_PIECES * 4];
};
static_assert(sizeof(StaticConstants) / 4 == 13 && sizeof(Constants) / 4 == 56 && sizeof(Constants) / 4 <= 64, "root constants must stay within 64 dwords");

#ifdef CZ_BENCH
constexpr uint32_t BENCH_MAGIC = 0x4E425A43;   // "CZBN"
struct Bench
{
    uint32_t magic;
    uint32_t slow;                  // 慢放倍数，默认 1
    std::atomic<uint64_t> frames;   // 读一次清一次
    std::atomic<uint64_t> cost_sum; // 读一次清一次（QPC 计数）
    std::atomic<uint64_t> cost_max; // 读一次清一次（QPC 计数）
    std::atomic<uint64_t> moved;    // 画动画的帧数（只增不减）
    uint64_t freq;                  // QPC 频率
};
struct BenchScope
{
    Bench *b;
    uint64_t t0;
    bool active = false;
    bool moved = false;
    explicit BenchScope(Bench *bench) : b(bench), t0(0)
    {
        if (b)
        {
            LARGE_INTEGER t;
            QueryPerformanceCounter(&t);
            t0 = static_cast<uint64_t>(t.QuadPart);
        }
    }
    ~BenchScope()
    {
        if (!b || !active)
            return;
        LARGE_INTEGER t1;
        QueryPerformanceCounter(&t1);
        const uint64_t dt = static_cast<uint64_t>(t1.QuadPart) - t0;
        b->frames.fetch_add(1, std::memory_order_relaxed);
        b->cost_sum.fetch_add(dt, std::memory_order_relaxed);
        uint64_t prev = b->cost_max.load(std::memory_order_relaxed);
        while (dt > prev && !b->cost_max.compare_exchange_weak(prev, dt, std::memory_order_relaxed)) {}
        if (moved)
            b->moved.fetch_add(1, std::memory_order_relaxed);
    }
};
#endif

// 队伍栏那一小块：先让显卡抄进回读缓冲，过几帧抄完了再搬进共享内存，一步都不等显卡
struct Party
{
    enum { idle, recorded, queued } stage = idle;
    fence done = {0};
    uint64_t value = 0;
    resource buffer = {0};
    uint64_t size = 0;
    uint32_t ask = 0, w = 0, h = 0, kind = 0, space = 0;
    bool broken = false, discard = false;
};

struct __declspec(uuid("8c6a1f4e-2b0d-4f55-9b0e-53c1e2a7d9a4")) Strip
{
    HANDLE map = nullptr;
    Shared *shm = nullptr;
    uint64_t tried = 0, second = 0, frame = 0;
    pipeline_layout layout = {0}, layout_anim = {0};
    pipeline pipe = {0}, pipe_anim = {0};
    format fmt = format::unknown, view_fmt = format::unknown;
    Texture text, mist, behind, mist2;  // 只增不减
    uint32_t cap_w = 0, cap_h = 0;
    resource upload[3] = {};            // 轮换着用，不等显卡空闲
    uint64_t upload_size[3] = {};
    uint32_t next_upload = 0;
    std::vector<Old> retired;           // 换下来的东西，过几帧再销毁
    resource back[16] = {};
    resource_view rtv[16] = {};
    Look shown = {};                    // 贴图里那张图的设置
    uint32_t image = 0;
    uint32_t body_top = 0, body_bottom = 0;
    Move anim_move = {}, tmp_move = {};
    uint64_t anim_start = 0;
    double anim_dur = 240.0;
    bool anim_active = false;
    bool have = false, ok = false, said = false;
    Party party;
#ifdef CZ_BENCH
    HANDLE bench_map = nullptr;
    Bench *bench = nullptr;
#endif
};

std::mutex space_lock;
std::unordered_map<void *, color_space> spaces;      // 按窗口记，来自交换链

void say(reshade::log::level level, const char *what)
{
    char line[200];
    sprintf_s(line, "ChaoZhou: %s", what);
    reshade::log::message(level, line);
}

void fail(Strip &s, const char *what)
{
    s.ok = false;
    char line[160];
    sprintf_s(line, "not drawing, %s", what);
    say(reshade::log::level::warning, line);
}

uint64_t up(uint64_t v, uint64_t step) { return (v + step - 1) / step * step; }

void shut(Strip &s)
{
    if (s.shm)
        UnmapViewOfFile(s.shm);
    if (s.map)
        CloseHandle(s.map);
    s.shm = nullptr;
    s.map = nullptr;
    s.have = false;
    s.anim_active = false;
    s.party.ask = 0;
    if (s.party.stage != Party::idle)
        s.party.discard = true;
}

// 潮轴那块共享内存。没开时每秒试开一次；潮轴关了（心跳停超过一秒）就松手，下次开它拿到的是新的一块
Shared *shared(Strip &s, uint64_t now)
{
    if (s.shm)
    {
        if (static_cast<int64_t>(now - s.shm->app_beat.load(std::memory_order_acquire)) < static_cast<int64_t>(s.second))
            return s.shm;
        shut(s);
    }
    if (now - s.tried < s.second)
        return nullptr;
    s.tried = now;
    // 以后改 VERSION，名字里的数字一起改。旧插件会在游戏里攥着旧大小的那一块，同名就映射不出更大的一块，而潮轴只在启动时建一次
    s.map = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, FALSE, L"Local\\ChaoZhouStrip3");
    if (!s.map)
        return nullptr;
    s.shm = static_cast<Shared *>(MapViewOfFile(s.map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SHARED_SIZE));
    if (!s.shm || s.shm->magic != MAGIC || s.shm->version != VERSION ||
        static_cast<int64_t>(now - s.shm->app_beat.load(std::memory_order_acquire)) >= static_cast<int64_t>(s.second))
    {
        shut(s);
        return nullptr;
    }
    return s.shm;
}

// 读一份前后一致的设置。撞上潮轴正在写就返回 false，这一帧沿用旧的；图号没变时不拷动画表
bool read(const Shared &m, uint32_t cur_image, bool cur_have, Look &look, uint32_t &image, uint32_t &seq, Move &mv, bool &got_move)
{
    got_move = false;
    seq = m.seq.load(std::memory_order_acquire);
    if (seq & 1)
        return false;
    look = m.look;
    image = m.image;
    if (!cur_have || image != cur_image)
    {
        memcpy(&mv, reinterpret_cast<const uint8_t *>(&m) + MOVE_AT, sizeof(Move));
        got_move = true;
    }
    std::atomic_thread_fence(std::memory_order_acquire);
    return m.seq.load(std::memory_order_relaxed) == seq;
}

// 越界就当没有
bool sane(const Look &k)
{
    return k.w > 0 && k.h > 0 && k.w <= MAX_W && k.h <= MAX_H && k.mw == (k.w + 3) / 4 && k.mh == (k.h + 3) / 4 &&
           k.opacity >= 0 && k.opacity <= 1 && k.dim >= 0 && k.dim <= 1 && k.sigma >= 0 && k.sigma <= 100 &&
           k.x >= -32768 && k.x <= 32768 && k.y >= -32768 && k.y <= 32768;
}

// 动画表逐项查范围，任何一项越界就当没有动画、直接画终点
void sane_move(Move &mv, const Look &k)
{
    if (!(mv.used_top <= mv.body_top && mv.body_top < mv.body_bottom && mv.body_bottom <= mv.used_bottom && mv.used_bottom <= k.h))
    {
        mv.count = 0;
        mv.body_top = 0;
        mv.body_bottom = k.h;
        mv.used_top = 0;
        mv.used_bottom = k.h;
        return;
    }
    if (mv.count == 0)
        return;
    if (mv.count > MAX_PIECES || mv.born == 0)
    {
        mv.count = 0;
        return;
    }
    for (uint32_t i = 0; i < mv.count; ++i)
    {
        const Piece &pc = mv.pieces[i];
        const bool ok_box = pc.sw > 0 && pc.sh > 0 && uint32_t(pc.sx) + pc.sw <= k.w &&
                            uint32_t(pc.sy) >= mv.used_top && uint32_t(pc.sy) + pc.sh <= mv.used_bottom;
        const bool ok_fin = std::isfinite(pc.x0) && std::isfinite(pc.y0) && std::isfinite(pc.s0) && std::isfinite(pc.a0) &&
                            std::isfinite(pc.x1) && std::isfinite(pc.y1) && std::isfinite(pc.s1) && std::isfinite(pc.a1) &&
                            std::isfinite(pc.fade_ms);
        const bool ok_val = pc.x0 >= -512.f && pc.x0 <= 5632.f && pc.x1 >= -512.f && pc.x1 <= 5632.f &&
                            pc.y0 >= -512.f && pc.y0 <= 2304.f && pc.y1 >= -512.f && pc.y1 <= 2304.f &&
                            pc.s0 >= 0.25f && pc.s0 <= 4.0f && pc.s1 >= 0.25f && pc.s1 <= 4.0f &&
                            pc.a0 >= 0.0f && pc.a0 <= 3.9f && pc.a1 >= 0.0f && pc.a1 <= 3.9f &&
                            pc.fade_ms >= 0.0f && pc.fade_ms <= 5000.0f;
        if (!ok_box || !ok_fin || !ok_val)
        {
            mv.count = 0;
            return;
        }
    }
}

// cubic-bezier(0.22, 0.8, 0.24, 1.0)
double ease_bezier(double t)
{
    if (t <= 0.0)
        return 0.0;
    if (t >= 1.0)
        return 1.0;
    constexpr double x1 = 0.22, y1 = 0.8, x2 = 0.24, y2 = 1.0;
    constexpr double cx = 3.0 * x1, bx = 3.0 * (x2 - x1) - cx, ax = 1.0 - cx - bx;
    constexpr double cy = 3.0 * y1, by = 3.0 * (y2 - y1) - cy, ay = 1.0 - cy - by;
    auto sx = [&](double u) { return ((ax * u + bx) * u + cx) * u; };
    auto sdx = [&](double u) { return (3.0 * ax * u + 2.0 * bx) * u + cx; };
    auto sy = [&](double u) { return ((ay * u + by) * u + cy) * u; };
    double u = t;
    for (int i = 0; i < 6; ++i)
    {
        const double err = sx(u) - t, d = sdx(u);
        if (std::fabs(err) < 1e-6 || std::fabs(d) < 1e-6)
            break;
        u -= err / d;
    }
    if (u < 0.0 || u > 1.0 || std::fabs(sx(u) - t) > 1e-5)
    {
        double lo = 0.0, hi = 1.0;
        u = t;
        for (int i = 0; i < 20; ++i)
        {
            const double x = sx(u);
            if (std::fabs(x - t) < 1e-6)
                break;
            if (x < t) lo = u; else hi = u;
            u = 0.5 * (lo + hi);
        }
    }
    return sy(u);
}

uint32_t clamp_u16(double v)
{
    if (v <= 0.0) return 0;
    if (v >= 65535.0) return 65535;
    return static_cast<uint32_t>(std::llround(v));
}

bool pack_piece(const Piece &pc, double p, double elapsed_ms, uint32_t out[4])
{
    const double pf = pc.fade_ms > 0.0f ? std::clamp(elapsed_ms / double(pc.fade_ms), 0.0, 1.0) : 1.0;
    const double cx = double(pc.x0) + (double(pc.x1) - double(pc.x0)) * p;
    const double cy = double(pc.y0) + (double(pc.y1) - double(pc.y0)) * p;
    const double cs = double(pc.s0) + (double(pc.s1) - double(pc.s0)) * p;
    const double ca = double(pc.a0) + (double(pc.a1) - double(pc.a0)) * pf;
    if (ca <= 0.001 || cs <= 0.01)
        return false;
    out[0] = uint32_t(pc.sx) | (uint32_t(pc.sy) << 16);
    out[1] = uint32_t(pc.sw) | (uint32_t(pc.sh) << 16);
    const uint32_t px = clamp_u16((cx + 512.0) * 8.0);
    const uint32_t py = clamp_u16((cy + 512.0) * 16.0);
    out[2] = px | (py << 16);
    const uint32_t inv_s = std::max<uint32_t>(1, clamp_u16((1.0 / cs) * 16384.0));
    const uint32_t al = clamp_u16(ca * 16384.0);
    out[3] = inv_s | (al << 16);
    return true;
}

bool make_texture(device *dev, uint32_t w, uint32_t h, format fmt, format view, Texture &t)
{
    const auto sr = resource_usage::shader_resource;
    if (!dev->create_resource(resource_desc(w, h, 1, 1, fmt, 1, memory_heap::default_, sr | resource_usage::copy_dest), nullptr, sr, &t.res))
        return false;
    return dev->create_resource_view(t.res, sr, resource_view_desc(view), &t.view);
}

void drop(Strip &s, resource res, resource_view view)
{
    if (res.handle || view.handle)
        s.retired.push_back({s.frame, res, view});
}

void collect(device *dev, Strip &s, bool all)
{
    size_t n = 0;
    for (const Old &o : s.retired)
    {
        if (!all && o.frame + 8 > s.frame)
            break;
        if (o.view.handle) dev->destroy_resource_view(o.view);
        if (o.res.handle) dev->destroy_resource(o.res);
        ++n;
    }
    s.retired.erase(s.retired.begin(), s.retired.begin() + n);
}

// 贴图够装 w*h 吗，不够就换大的
bool fit(device *dev, Strip &s, uint32_t w, uint32_t h)
{
    if (w <= s.cap_w && h <= s.cap_h)
        return true;
    const uint32_t cw = w > s.cap_w ? static_cast<uint32_t>(up(w, 256)) : s.cap_w;
    const uint32_t ch = h > s.cap_h ? static_cast<uint32_t>(up(h, 64)) : s.cap_h;
    Texture text, mist, behind, mist2;
    if (!make_texture(dev, cw, ch, format::r8g8b8a8_unorm, format::r8g8b8a8_unorm, text) ||
        !make_texture(dev, (cw + 3) / 4, (ch + 3) / 4, format::r8_unorm, format::r8_unorm, mist) ||
        !make_texture(dev, cw, ch, s.fmt, s.view_fmt, behind) ||
        !make_texture(dev, (cw + 3) / 4, (ch + 3) / 4, format::r8_unorm, format::r8_unorm, mist2))
    {
        for (const Texture &t : {text, mist, behind, mist2})
            drop(s, t.res, t.view);
        return false;
    }
    for (const Texture &t : {s.text, s.mist, s.behind, s.mist2})
        drop(s, t.res, t.view);
    s.text = text;
    s.mist = mist;
    s.behind = behind;
    s.mist2 = mist2;
    s.cap_w = cw;
    s.cap_h = ch;
    s.have = false;
    s.anim_active = false;
    return true;
}

// 把新图经上传缓冲拷进贴图，记在当帧的命令里，不等显卡。只拷 used 行；有动画时一并拷起点雾
bool upload(device *dev, command_list *cmd, Strip &s, const Shared &m, const Look &k, const Move &mv, uint32_t seq)
{
    if (!fit(dev, s, k.w, k.h))
    {
        fail(s, "texture");
        return false;
    }
    const uint32_t i = s.next_upload;
    const uint32_t used_h = mv.used_bottom - mv.used_top;
    const bool has_mist2 = mv.count > 0;
    const uint64_t text_pitch = up(k.w * 4ull, 256), mist_pitch = up(k.mw, 256);
    const uint64_t mist_at = up(text_pitch * used_h, 512);
    const uint64_t mist2_at = up(mist_at + mist_pitch * k.mh, 512);
    const uint64_t need = has_mist2 ? (mist2_at + mist_pitch * k.mh) : (mist_at + mist_pitch * k.mh);
    if (need > s.upload_size[i])
    {
        drop(s, s.upload[i], {0});
        s.upload[i] = {0};
        s.upload_size[i] = 0;
        if (!dev->create_resource(resource_desc(need, memory_heap::upload, resource_usage::copy_source), nullptr, resource_usage::cpu_access, &s.upload[i]))
        {
            fail(s, "upload buffer");
            return false;
        }
        s.upload_size[i] = need;
    }
    void *mapped = nullptr;
    if (!dev->map_buffer_region(s.upload[i], 0, need, map_access::write_only, &mapped))
    {
        fail(s, "map");
        return false;
    }
    uint8_t *to = static_cast<uint8_t *>(mapped);
    const uint8_t *from = reinterpret_cast<const uint8_t *>(&m);
    for (uint32_t y = 0; y < used_h; ++y)
        memcpy(to + y * text_pitch, from + TEXT_AT + size_t(mv.used_top + y) * k.w * 4, k.w * 4ull);
    for (uint32_t y = 0; y < k.mh; ++y)
        memcpy(to + mist_at + y * mist_pitch, from + MIST_AT + size_t(y) * k.mw, k.mw);
    if (has_mist2)
        for (uint32_t y = 0; y < k.mh; ++y)
            memcpy(to + mist2_at + y * mist_pitch, from + MIST2_AT + size_t(y) * k.mw, k.mw);
    dev->unmap_buffer_region(s.upload[i]);
    std::atomic_thread_fence(std::memory_order_acquire);
    if (m.seq.load(std::memory_order_relaxed) != seq)
        return false;

    const subresource_box text_box = {0, mv.used_top, 0, k.w, mv.used_bottom, 1}, mist_box = {0, 0, 0, k.mw, k.mh, 1};
    if (has_mist2)
    {
        const resource all[] = {s.text.res, s.mist.res, s.mist2.res};
        const resource_usage rest[] = {resource_usage::shader_resource, resource_usage::shader_resource, resource_usage::shader_resource};
        const resource_usage copy[] = {resource_usage::copy_dest, resource_usage::copy_dest, resource_usage::copy_dest};
        cmd->barrier(3, all, rest, copy);
        cmd->copy_buffer_to_texture(s.upload[i], 0, static_cast<uint32_t>(text_pitch / 4), used_h, s.text.res, 0, &text_box);
        cmd->copy_buffer_to_texture(s.upload[i], mist_at, static_cast<uint32_t>(mist_pitch), k.mh, s.mist.res, 0, &mist_box);
        cmd->copy_buffer_to_texture(s.upload[i], mist2_at, static_cast<uint32_t>(mist_pitch), k.mh, s.mist2.res, 0, &mist_box);
        cmd->barrier(3, all, copy, rest);
    }
    else
    {
        const resource both[] = {s.text.res, s.mist.res};
        const resource_usage rest[] = {resource_usage::shader_resource, resource_usage::shader_resource};
        const resource_usage copy[] = {resource_usage::copy_dest, resource_usage::copy_dest};
        cmd->barrier(2, both, rest, copy);
        cmd->copy_buffer_to_texture(s.upload[i], 0, static_cast<uint32_t>(text_pitch / 4), used_h, s.text.res, 0, &text_box);
        cmd->copy_buffer_to_texture(s.upload[i], mist_at, static_cast<uint32_t>(mist_pitch), k.mh, s.mist.res, 0, &mist_box);
        cmd->barrier(2, both, copy, rest);
    }
    s.next_upload = (i + 1) % 3;
    return true;
}

void on_init(effect_runtime *rt)
{
    device *dev = rt->get_device();
    Strip &s = *rt->create_private_data<Strip>();
    if (dev->get_api() != device_api::d3d12)      // 鸣潮用 D3D12，别的接口不管
        return fail(s, "not D3D12");
    if (rt->get_back_buffer_count() == 0)
        return fail(s, "no back buffer");
    s.fmt = dev->get_resource_desc(rt->get_back_buffer(0)).texture.format;
    s.view_fmt = format_to_default_typed(s.fmt, 0);
    LARGE_INTEGER f;
    QueryPerformanceFrequency(&f);
    s.second = static_cast<uint64_t>(f.QuadPart);

    descriptor_range range;
    range.count = 3;
    range.visibility = shader_stage::pixel;
    range.type = descriptor_type::texture_shader_resource_view;
    constant_range constants;
    constants.count = sizeof(StaticConstants) / 4;
    constants.visibility = shader_stage::pixel;
    const pipeline_layout_param params[] = {constants, range};
    if (!dev->create_pipeline_layout(2, params, &s.layout))
        return fail(s, "pipeline layout");

    descriptor_range range_anim = range;
    range_anim.count = 4;
    constant_range constants_anim = constants;
    constants_anim.count = sizeof(Constants) / 4;
    const pipeline_layout_param params_anim[] = {constants_anim, range_anim};
    if (!dev->create_pipeline_layout(2, params_anim, &s.layout_anim))
        return fail(s, "pipeline layout anim");

    shader_desc vs;
    vs.code = g_vs;
    vs.code_size = sizeof(g_vs);
    shader_desc ps;
    ps.code = g_ps;
    ps.code_size = sizeof(g_ps);
    blend_desc blend;
    blend.render_target_write_mask[0] = 0x7;      // 混色在着色器里算好了，透明度不动
    rasterizer_desc raster;
    raster.cull_mode = cull_mode::none;
    raster.scissor_enable = true;
    depth_stencil_desc depth;
    depth.depth_enable = false;
    depth.depth_write_mask = false;
    primitive_topology topo = primitive_topology::triangle_list;
    const pipeline_subobject parts[] = {
        {pipeline_subobject_type::vertex_shader, 1, &vs}, {pipeline_subobject_type::pixel_shader, 1, &ps},
        {pipeline_subobject_type::blend_state, 1, &blend}, {pipeline_subobject_type::rasterizer_state, 1, &raster},
        {pipeline_subobject_type::depth_stencil_state, 1, &depth}, {pipeline_subobject_type::primitive_topology, 1, &topo},
        {pipeline_subobject_type::render_target_formats, 1, &s.view_fmt}};
    if (!dev->create_pipeline(s.layout, 7, parts, &s.pipe))
        return fail(s, "pipeline");
    shader_desc ps_anim;
    ps_anim.code = g_ps_anim;
    ps_anim.code_size = sizeof(g_ps_anim);
    const pipeline_subobject parts_anim[] = {
        {pipeline_subobject_type::vertex_shader, 1, &vs}, {pipeline_subobject_type::pixel_shader, 1, &ps_anim},
        {pipeline_subobject_type::blend_state, 1, &blend}, {pipeline_subobject_type::rasterizer_state, 1, &raster},
        {pipeline_subobject_type::depth_stencil_state, 1, &depth}, {pipeline_subobject_type::primitive_topology, 1, &topo},
        {pipeline_subobject_type::render_target_formats, 1, &s.view_fmt}};
    if (!dev->create_pipeline(s.layout_anim, 7, parts_anim, &s.pipe_anim))
        return fail(s, "pipeline anim");
    if (!fit(dev, s, 1280, 448))
        return fail(s, "texture");
#ifdef CZ_BENCH
    s.bench_map = CreateFileMappingW(INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE, 0, sizeof(Bench), L"Local\\ChaoZhouBench");
    if (s.bench_map)
    {
        s.bench = static_cast<Bench *>(MapViewOfFile(s.bench_map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, sizeof(Bench)));
        if (s.bench)
        {
            if (s.bench->magic != BENCH_MAGIC)
            {
                memset(s.bench, 0, sizeof(Bench));
                s.bench->slow = 1;
                s.bench->freq = s.second;
                s.bench->magic = BENCH_MAGIC;
            }
            else
            {
                s.bench->freq = s.second;
                if (s.bench->slow == 0)
                    s.bench->slow = 1;
            }
        }
    }
#endif
    s.ok = true;
}

void on_destroy(effect_runtime *rt)
{
    Strip *s = rt->get_private_data<Strip>();
    if (!s)
        return;
    device *dev = rt->get_device();
    rt->get_command_queue()->wait_idle();
    for (resource_view v : s->rtv)
        if (v.handle) dev->destroy_resource_view(v);
    for (const Texture &t : {s->text, s->mist, s->behind, s->mist2})
        drop(*s, t.res, t.view);
    for (resource r : s->upload)
        drop(*s, r, {0});
    collect(dev, *s, true);
    if (s->party.buffer.handle) dev->destroy_resource(s->party.buffer);
    if (s->party.done.handle) dev->destroy_fence(s->party.done);
    if (s->pipe_anim.handle) dev->destroy_pipeline(s->pipe_anim);
    if (s->pipe.handle) dev->destroy_pipeline(s->pipe);
    if (s->layout_anim.handle) dev->destroy_pipeline_layout(s->layout_anim);
    if (s->layout.handle) dev->destroy_pipeline_layout(s->layout);
    shut(*s);
#ifdef CZ_BENCH
    if (s->bench)
        UnmapViewOfFile(s->bench);
    if (s->bench_map)
        CloseHandle(s->bench_map);
    s->bench = nullptr;
    s->bench_map = nullptr;
#endif
    rt->destroy_private_data<Strip>();
}

void on_present(command_queue *, swapchain *sc, const rect *, const rect *, uint32_t, const rect *)
{
    const std::lock_guard<std::mutex> hold(space_lock);
    spaces[sc->get_hwnd()] = sc->get_color_space();
}

int space_of(effect_runtime *rt, format fmt)
{
    color_space cs = color_space::unknown;
    {
        const std::lock_guard<std::mutex> hold(space_lock);
        const auto found = spaces.find(rt->get_hwnd());
        if (found != spaces.end())
            cs = found->second;
    }
    if (cs == color_space::hdr10_pq)
        return 3;
    if (cs == color_space::scrgb || (cs == color_space::unknown && fmt == format::r16g16b16a16_float))
        return 2;
    return 1;
}

// 像素怎么存，和 plug.rs 里的四个数一一对应；不认识的是 0
uint32_t kind_of(format fmt)
{
    switch (format_to_default_typed(fmt, 0))
    {
    case format::r10g10b10a2_unorm: return 1;
    case format::r8g8b8a8_unorm: return 2;
    case format::b8g8r8a8_unorm:
    case format::b8g8r8x8_unorm: return 3;
    case format::r16g16b16a16_float: return 4;
    default: return 0;
    }
}

// 队伍栏一问一答。要在画提词条之前调用，免得把自己的字抄进去。这条路出错不影响画提词条
void answer(effect_runtime *rt, Strip &s, Shared &m, resource back, const resource_desc &desc)
{
    Party &p = s.party;
    device *dev = rt->get_device();
    if (p.broken)
        return;
    // 抄写的命令上一帧已经跟着画面交给显卡了，这时排的栅栏一定在它后面
    if (p.stage == Party::recorded)
    {
        if (rt->get_command_queue()->signal(p.done, ++p.value))
            p.stage = Party::queued;
        return;
    }
    const uint32_t bytes = p.kind == 4 ? 8 : 4;
    if (p.stage == Party::queued)
    {
        if (dev->get_completed_fence_value(p.done) < p.value)
            return;
        p.stage = Party::idle;
        if (p.discard)
        {
            p.discard = false;
            return;
        }
        const uint64_t pitch = up(uint64_t(p.w) * bytes, 256);
        void *mapped = nullptr;
        if (!dev->map_buffer_region(p.buffer, 0, pitch * p.h, map_access::read_only, &mapped))
            return;
        uint8_t *to = reinterpret_cast<uint8_t *>(&m) + PARTY_AT;
        for (uint32_t y = 0; y < p.h; ++y)
            memcpy(to + size_t(y) * p.w * bytes, static_cast<const uint8_t *>(mapped) + y * pitch, size_t(p.w) * bytes);
        dev->unmap_buffer_region(p.buffer);
        m.got_w.store(p.w, std::memory_order_relaxed);
        m.got_h.store(p.h, std::memory_order_relaxed);
        m.got_kind.store(p.kind, std::memory_order_relaxed);
        m.got_space.store(p.space, std::memory_order_relaxed);
        m.got.store(p.ask, std::memory_order_release);
        return;
    }

    const uint32_t ask = m.ask.load(std::memory_order_acquire);
    if (ask == p.ask || ask == m.got.load(std::memory_order_relaxed))
        return;
    p.ask = ask;
    const uint32_t x = m.want[0].load(std::memory_order_relaxed), y = m.want[1].load(std::memory_order_relaxed);
    p.w = m.want[2].load(std::memory_order_relaxed);
    p.h = m.want[3].load(std::memory_order_relaxed);
    p.kind = kind_of(s.fmt);
    p.space = static_cast<uint32_t>(space_of(rt, s.fmt));
    const uint32_t width = desc.texture.width, height = static_cast<uint32_t>(desc.texture.height);
    if (!p.kind || !p.w || !p.h || p.w > PARTY_W || p.h > PARTY_H || p.w > width || p.h > height || x > width - p.w || y > height - p.h || desc.texture.samples > 1)
        return;
    if (!p.done.handle && !dev->create_fence(0, fence_flags::none, &p.done))
    {
        p.broken = true;
        return say(reshade::log::level::warning, "no party bar, fence");
    }
    const uint32_t size = p.kind == 4 ? 8 : 4;
    const uint64_t pitch = up(uint64_t(p.w) * size, 256), need = pitch * p.h;
    if (need > p.size)
    {
        if (p.buffer.handle)
            dev->destroy_resource(p.buffer);      // 走到这里说明上一次早就抄完了
        p.buffer = {0};
        p.size = 0;
        if (!dev->create_resource(resource_desc(need, memory_heap::readback, resource_usage::copy_dest), nullptr, resource_usage::copy_dest, &p.buffer))
        {
            p.broken = true;
            return say(reshade::log::level::warning, "no party bar, readback buffer");
        }
        p.size = need;
    }
    command_list *cmd = rt->get_command_queue()->get_immediate_command_list();
    const subresource_box box = {x, y, 0, x + p.w, y + p.h, 1};
    cmd->barrier(back, resource_usage::present, resource_usage::copy_source);
    cmd->copy_texture_to_buffer(back, 0, &box, p.buffer, 0, static_cast<uint32_t>(pitch / size), p.h);
    cmd->barrier(back, resource_usage::copy_source, resource_usage::present);
    p.stage = Party::recorded;
}

// ReShade 的效果和界面都画完之后、交给系统之前
void on_draw(effect_runtime *rt)
{
    Strip *p = rt->get_private_data<Strip>();
    if (!p || !p->ok)
        return;
    Strip &s = *p;
#ifdef CZ_BENCH
    BenchScope bench_scope(s.bench);
#endif
    device *dev = rt->get_device();
    ++s.frame;
    collect(dev, s, false);
    LARGE_INTEGER now;
    QueryPerformanceCounter(&now);
    Shared *m = shared(s, static_cast<uint64_t>(now.QuadPart));
    if (!m)
        return;
#ifdef CZ_BENCH
    bench_scope.active = true;
#endif
    const uint32_t i = rt->get_current_back_buffer_index();
    if (i >= 16)
        return;
    const resource back = rt->get_back_buffer(i);
    const resource_desc desc = dev->get_resource_desc(back);
    // 走到这里说明接口、管线、贴图都建好了，真能画：打心跳
    m->plug_w.store(desc.texture.width, std::memory_order_relaxed);
    m->plug_h.store(desc.texture.height, std::memory_order_relaxed);
    m->plug_beat.store(static_cast<uint64_t>(now.QuadPart), std::memory_order_release);

    answer(rt, s, *m, back, desc);
    command_list *cmd = rt->get_command_queue()->get_immediate_command_list();
    const uint64_t now_ticks = static_cast<uint64_t>(now.QuadPart);
    Look look;
    uint32_t image, seq;
    bool got_move = false;
    if (read(*m, s.image, s.have, look, image, seq, s.tmp_move, got_move))
    {
        if (!sane(look))
        {
            s.have = false;
            s.anim_active = false;
        }
        else if (s.have && image == s.image)
            s.shown.opacity = look.opacity;
        else
        {
            if (!got_move)
                memset(&s.tmp_move, 0, sizeof(s.tmp_move));
            sane_move(s.tmp_move, look);
            if (upload(dev, cmd, s, *m, look, s.tmp_move, seq))
            {
                s.shown = look;
                s.image = image;
                s.body_top = s.tmp_move.body_top;
                s.body_bottom = s.tmp_move.body_bottom;
                s.have = true;
                const uint64_t age = now_ticks >= s.tmp_move.born ? (now_ticks - s.tmp_move.born) : (s.tmp_move.born - now_ticks);
                if (s.tmp_move.count > 0 && age < s.second)
                {
                    s.anim_move = s.tmp_move;
                    s.anim_start = now_ticks;
                    double dur = 240.0;
                    for (uint32_t idx = 0; idx < s.tmp_move.count; ++idx)
                        if (double(s.tmp_move.pieces[idx].fade_ms) > dur)
                            dur = double(s.tmp_move.pieces[idx].fade_ms);
                    s.anim_dur = dur;
                    s.anim_active = true;
                }
                else
                    s.anim_active = false;
            }
        }
    }
    if (!s.ok || !s.have || s.shown.opacity <= 0)
        return;

    // 超出画面的部分裁掉
    const Look &k = s.shown;
    const int32_t width = static_cast<int32_t>(desc.texture.width), height = static_cast<int32_t>(desc.texture.height);
    const int32_t x0 = k.x > 0 ? k.x : 0, y0 = k.y > 0 ? k.y : 0;
    const int32_t x1 = k.x + static_cast<int32_t>(k.w) < width ? k.x + static_cast<int32_t>(k.w) : width;
    const int32_t y1 = k.y + static_cast<int32_t>(k.h) < height ? k.y + static_cast<int32_t>(k.h) : height;
    if (x0 >= x1 || y0 >= y1)
        return;

    if (s.back[i].handle != back.handle)
    {
        drop(s, {0}, s.rtv[i]);
        s.rtv[i] = {0};
        s.back[i] = back;
        if (!dev->create_resource_view(back, resource_usage::render_target, resource_view_desc(s.view_fmt), &s.rtv[i]))
            return fail(s, "render target view");
    }

    const int cs = space_of(rt, s.fmt);
    const uint32_t body_y = (s.body_top & 0xFFFFu) | ((s.body_bottom & 0xFFFFu) << 16);
    bool use_anim = false;
    Constants anim_c;
    uint32_t anim_dwords = 16;
    if (s.anim_active)
    {
        double elapsed_ms = now_ticks >= s.anim_start ? double(now_ticks - s.anim_start) * 1000.0 / double(s.second) : 0.0;
#ifdef CZ_BENCH
        if (s.bench && s.bench->slow > 1)
            elapsed_ms /= double(s.bench->slow);
#endif
        if (elapsed_ms >= s.anim_dur)
            s.anim_active = false;
        else
        {
#ifdef CZ_BENCH
            bench_scope.moved = true;
#endif
            const double prog = ease_bezier(elapsed_ms / 240.0);
            uint32_t active = 0;
            for (uint32_t idx = 0; idx < s.anim_move.count; ++idx)
                if (pack_piece(s.anim_move.pieces[idx], prog, elapsed_ms, &anim_c.pieces[active * 4]))
                    ++active;
            if (active == 0)
                return;
            anim_c.x = k.x;
            anim_c.y = k.y;
            anim_c.space = cs;
            anim_c.dim = k.dim;
            anim_c.sigma = k.sigma;
            anim_c.opacity = k.opacity;
            anim_c.cells_x = static_cast<int32_t>(k.mw);
            anim_c.cells_y = static_cast<int32_t>(k.mh);
            anim_c.lo_x = x0 - k.x;
            anim_c.lo_y = y0 - k.y;
            anim_c.hi_x = x1 - k.x;
            anim_c.hi_y = y1 - k.y;
            anim_c.body_y = body_y;
            anim_c.n_pieces = active;
            anim_c.mist_mix = static_cast<float>(std::clamp(elapsed_ms / 240.0, 0.0, 1.0));
            anim_c.pad0 = 0;
            anim_dwords = 16 + active * 4;
            use_anim = true;
        }
    }

    // 先把背后那一小块复制出来，才能柔化
    const resource both[] = {back, s.behind.res};
    const resource_usage rest[] = {resource_usage::present, resource_usage::shader_resource}, copy[] = {resource_usage::copy_source, resource_usage::copy_dest}, draw[] = {resource_usage::render_target, resource_usage::shader_resource};
    const subresource_box from = {static_cast<uint32_t>(x0), static_cast<uint32_t>(y0), 0, static_cast<uint32_t>(x1), static_cast<uint32_t>(y1), 1};
    const subresource_box to = {static_cast<uint32_t>(x0 - k.x), static_cast<uint32_t>(y0 - k.y), 0, static_cast<uint32_t>(x1 - k.x), static_cast<uint32_t>(y1 - k.y), 1};
    cmd->barrier(2, both, rest, copy);
    cmd->copy_texture_region(back, 0, &from, s.behind.res, 0, &to);
    cmd->barrier(2, both, copy, draw);
    cmd->bind_render_targets_and_depth_stencil(1, &s.rtv[i]);
    const viewport view = {0, 0, static_cast<float>(width), static_cast<float>(height), 0, 1};
    const rect scissor = {x0, y0, x1, y1};
    cmd->bind_viewports(0, 1, &view);
    cmd->bind_scissor_rects(0, 1, &scissor);
    if (use_anim)
    {
        cmd->bind_pipeline(pipeline_stage::all_graphics, s.pipe_anim);
        cmd->push_constants(shader_stage::pixel, s.layout_anim, 0, 0, anim_dwords, &anim_c);
        const resource_view srvs[] = {s.text.view, s.mist.view, s.behind.view, s.mist2.view};
        descriptor_table_update table;
        table.count = 4;
        table.type = descriptor_type::texture_shader_resource_view;
        table.descriptors = srvs;
        cmd->push_descriptors(shader_stage::pixel, s.layout_anim, 1, table);
    }
    else
    {
        const StaticConstants sc = {k.x, k.y, cs, k.dim, k.sigma, k.opacity,
            static_cast<int32_t>(k.mw), static_cast<int32_t>(k.mh), x0 - k.x, y0 - k.y, x1 - k.x, y1 - k.y, body_y};
        cmd->bind_pipeline(pipeline_stage::all_graphics, s.pipe);
        cmd->push_constants(shader_stage::pixel, s.layout, 0, 0, sizeof(StaticConstants) / 4, &sc);
        const resource_view srvs[] = {s.text.view, s.mist.view, s.behind.view};
        descriptor_table_update table;
        table.count = 3;
        table.type = descriptor_type::texture_shader_resource_view;
        table.descriptors = srvs;
        cmd->push_descriptors(shader_stage::pixel, s.layout, 1, table);
    }
    cmd->draw(3, 1, 0, 0);
    cmd->barrier(back, resource_usage::render_target, resource_usage::present);

    if (!s.said)
    {
        s.said = true;
        char line[160];
        sprintf_s(line, "drawing %ux%u at %d,%d on %dx%d, format %u, color space %d", k.w, k.h, k.x, k.y, width, height, static_cast<uint32_t>(s.fmt), cs);
        say(reshade::log::level::info, line);
    }
}
}

BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID)
{
    if (reason == DLL_PROCESS_ATTACH)
    {
        if (!reshade::register_addon(module))
            return FALSE;
        reshade::register_event<reshade::addon_event::init_effect_runtime>(on_init);
        reshade::register_event<reshade::addon_event::destroy_effect_runtime>(on_destroy);
        reshade::register_event<reshade::addon_event::present>(on_present);
        reshade::register_event<reshade::addon_event::reshade_present>(on_draw);
    }
    else if (reason == DLL_PROCESS_DETACH)
        reshade::unregister_addon(module);
    return TRUE;
}
