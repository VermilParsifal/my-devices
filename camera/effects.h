#pragma once
#include "output.h"
#include "detail_avx2.h"
#include <array>
#include <cmath>
#include <vector>

// Shared wire format. The service never opens a LUT path from a user profile.
namespace kiyo
{
constexpr int cubeBytes = 17 * 17 * 17 * 3;
enum Field
{
    Gamma,
    Warmth,
    Tint,
    Saturation,
    Vibrance,
    Shadows,
    Lights,
    Black,
    Red,
    Green,
    Blue,
    Lut,
    Sharp,
    Spatial,
    Temporal,
    Skin,
    Contrast,
    Lens,
    AutoLight,
    Zoom,
    Pan,
    Tilt,
    Left,
    Right,
    Top,
    Bottom,
    Rotation,
    Aspect,
    Flip,
    Matte,
    Bypass,
    Count
};

struct Config
{
    DWORD version = 1, enabled = 0;
    int values[Count]{};
    BYTE cube[cubeBytes]{};
    char name[128]{};
    // Formerly reserved. Zero enables the improvements for existing presets.
    enum Noise : BYTE { Light = 1, Motion = 2, Chroma = 4, Protect = 8 };
    BYTE noiseDisabled = 0;
    int operator[](Field i) const
    {
        return (enabled & (1u << i)) ? values[i] : 0;
    }
    bool valid() const
    {
        if (version != 1 || enabled >> Count || name[127] || noiseDisabled > 15)
            return false;
        for (int i = 0; i < Count; ++i)
        {
            const int min = (i <= Blue || i == Lens || i == Pan || i == Tilt) ? -100 : 0;
            const int max = i == Zoom                  ? 300
                            : i >= Left && i <= Bottom ? 45
                            : i == Rotation            ? 3
                            : i == Aspect              ? 4
                            : i == Matte               ? 0xffffff
                            : i == Flip || i == Bypass ? 1
                                                       : 100;
            if (values[i] < min || values[i] > max)
                return false;
        }
        return !(*this)[Lut] || name[0];
    }
    bool active() const
    {
        if ((*this)[Bypass])
            return false;
        for (int i = 0; i < Bypass; ++i)
            if ((*this)[Field(i)])
                return true;
        return false;
    }
};

inline bool load(Config &cfg)
{
    DWORD size = sizeof(Config);
    return RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, L"EffectsV1",
                        RRF_RT_REG_BINARY | RRF_SUBKEY_WOW6464KEY, nullptr, &cfg,
                        &size) == ERROR_SUCCESS &&
           size == sizeof(Config) && cfg.valid();
}
inline HRESULT save(const Config &cfg)
{
    if (!cfg.valid())
        return E_INVALIDARG;
    return HRESULT_FROM_WIN32(
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, outputKey, L"EffectsV1", REG_BINARY, &cfg, sizeof(cfg)));
}

inline BYTE clip(int v)
{
    return BYTE(std::clamp(v, 0, 255));
}
struct YUV
{
    int y, u, v;
};
inline YUV rgb(int r, int g, int b)
{
    return {16 + ((66 * r + 129 * g + 25 * b + 128) >> 8),
            128 + ((-38 * r - 74 * g + 112 * b + 128) >> 8),
            128 + ((112 * r - 94 * g - 18 * b + 128) >> 8)};
}
struct NoiseMask
{
    const float *pixels = nullptr;
    int width = 0, height = 0;
};
struct Processor
{
    bool useAvx2 = IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE) != FALSE;
    Config c;
    bool dirty = true, tone = false, color = false, geometry = false, details = false, graded = false;
    int w = 0, h = 0;
    float exposure = 1;
    BYTE curve[256]{};
    std::vector<BYTE> scratch, previous;
    std::vector<int> map;
    std::vector<unsigned short> colors;

    // Precompute the combined RGB gains and LUT in YUV. Lanes are 20 bits
    // apart so interpolation with weights totalling 512 cannot overflow.
    using Packed = unsigned long long;
    std::vector<Packed> grid;
    void prepareGrade()
    {
        grid.resize(33 * 33 * 33);
        int i = 0;
        for (int v = 0; v <= 256; v += 8)
            for (int u = 0; u <= 256; u += 8)
                for (int y = 0; y <= 256; y += 8)
                {
                    auto a = grade(y, u - 128, v - 128);
                    grid[i++] = Packed(a.y) + (Packed(a.u) << 20) + (Packed(a.v) << 40);
                }
    }
    static Packed lerp8(Packed lo, Packed hi, unsigned weight)
    {
        // Unsigned modulo arithmetic preserves the packed result even for hi < lo.
        return (lo << 3) + (hi - lo) * weight;
    }
    template <bool toneOn, bool colorOn> void applyGrade(BYTE *p)
    {
        // Fold the two lookup passes into grading. Each NV12 block shares UV.
        for (int y = 0; y < h; y += 2)
            for (int x = 0; x < w; x += 2)
            {
                const int i = y * w + x, uv = w * h + y / 2 * w + x;
                unsigned pair = p[uv] + 256u * p[uv + 1];
                if constexpr (colorOn)
                    pair = colors[pair];
                unsigned u = pair & 255, v = pair >> 8;
                auto base = grid.data() + 33 * ((u >> 3) + 33 * (v >> 3));
                unsigned b = u & 7, d = v & 7;
                auto pixel = [&](int j) {
                    unsigned value = toneOn ? curve[p[j]] : p[j];
                    auto q = base + (value >> 3);
                    auto row = [&](int k) { return lerp8(q[k], q[k + 1], value & 7); };
                    auto plane = [&](int k) { return lerp8(row(k), row(k + 33), b); };
                    Packed r = lerp8(plane(0), plane(1089), d);
                    p[j] = BYTE((r + 256) >> 9);
                    return r & ~Packed(0xfffff);
                };
                Packed sum = pixel(i) + pixel(i + 1) + pixel(i + w) + pixel(i + w + 1);
                p[uv] = BYTE(((sum >> 20) + 1024) >> 11);
                p[uv + 1] = BYTE(((sum >> 40) + 1024) >> 11);
            }
    }
    void configure(const Config &next)
    {
        if (memcmp(&c, &next, sizeof(c)) == 0)
            return;
        c = next;
        dirty = true;
        previous.clear();
        exposure = 1;
    }
    void prepareTone()
    {
        float gamma = std::exp2(-c[Gamma] / 100.f);
        for (int i = 0; i < 256; i++)
        {
            float y = std::clamp((i - 16) / 219.f, 0.f, 1.f);
            float p = std::pow(y, gamma) * exposure;
            p += c[Black] * 0.0015f * (1 - y) + c[Shadows] * 0.009f * y * (1 - y) * (1 - y) +
                 c[Lights] * 0.003f * y * y;
            curve[i] = clip(int(16.5f + p * 219));
        }
    }
    void prepare(int width, int height)
    {
        if (!dirty && width == w && height == h)
            return;
        if (w != width || h != height)
        {
            previous.clear();
            exposure = 1;
        }
        w = width;
        h = height;
        tone = c[Gamma] || c[Black] || c[Shadows] || c[Lights] || c[AutoLight];
        color = c[Warmth] || c[Tint] || c[Saturation] || c[Vibrance];
        details = c[Spatial] || c[Sharp] || c[Skin] || c[Contrast];
        graded = c[Lut] || c[Red] || c[Green] || c[Blue];
        geometry = c[Zoom] || c[Pan] || c[Tilt] || c[Left] || c[Right] || c[Top] || c[Bottom] ||
                   c[Rotation] || c[Aspect] || c[Flip] || c[Lens];
        if (graded)
            prepareGrade();
        if (tone)
            prepareTone();
        if (color)
        {
            colors.resize(65536);
            for (int u = 0; u < 256; u++)
                for (int v = 0; v < 256; v++)
                {
                    float sat = 1 + c[Saturation] * .01f;
                    sat *= 1 + c[Vibrance] * .01f *
                                   std::max(0.f, 1 - std::hypot(u - 128.f, v - 128.f) / 110.f);
                    BYTE a = clip(int(128.5f + (u - 128) * sat - c[Warmth] * .32f + c[Tint] * .18f));
                    BYTE b = clip(int(128.5f + (v - 128) * sat + c[Warmth] * .32f + c[Tint] * .23f));
                    colors[u + 256 * v] = a + 256 * b;
                }
        }
        if (geometry)
            prepareMap();
        if (details || geometry)
            scratch.resize(w * h * 3 / 2);
        dirty = false;
    }
    void prepareMap()
    {
        // Preserve the negotiated output size. Fit the chosen aspect in it, then crop the source.
        const float ratios[] = {float(w) / h, 4.f / 3, 1.f, 9.f / 16, 21.f / 9};
        float ratio = ratios[c[Aspect]];
        const int rot = c[Rotation];
        float sw = (rot % 2 ? h : w), sh = (rot % 2 ? w : h);
        float x0 = sw * c[Left] / 100, y0 = sh * c[Top] / 100;
        float aw = sw * (100 - c[Left] - c[Right]) / 100, ah = sh * (100 - c[Top] - c[Bottom]) / 100;
        float zoom = 1 + c[Zoom] * .01f;
        float cw = std::min(aw, ah * ratio) / zoom, ch = cw / ratio;
        float cx = x0 + aw * .5f + (aw - cw) * c[Pan] / 200,
              cy = y0 + ah * .5f + (ah - ch) * c[Tilt] / 200;
        float dw = std::min(float(w), h * ratio), dh = dw / ratio;
        map.resize(w * h * 5 / 4);
        for (int step : {1, 2})
        {
            int *out = map.data() + (step == 1 ? 0 : w * h);
            for (int y = 0; y < h; y += step)
                for (int x = 0; x < w; x += step)
                {
                    float a = (x + step * .5f - w * .5f) / dw, b = (y + step * .5f - h * .5f) / dh;
                    if (std::abs(a) > .5f || std::abs(b) > .5f)
                    {
                        *out++ = -1;
                        continue;
                    }
                    float k = 1 + c[Lens] * .006f * (a * a + b * b);
                    float u = cx + a * cw * k, v = cy + (c[Flip] ? -b : b) * ch * k;
                    float sx = rot == 0 ? u : rot == 1 ? v : rot == 2 ? w - u : w - v;
                    float sy = rot == 0 ? v : rot == 1 ? h - u : rot == 2 ? h - v : u;
                    *out++ = sx >= 0 && sx < w && sy >= 0 && sy < h
                                 ? int(sy) / step * w + int(sx) / step * step
                                 : -1;
                }
        }
    }
    void remap(BYTE *p)
    {
        const int n = w * h, bg = c[Matte];
        auto fill = rgb(bg >> 16, (bg >> 8) & 255, bg & 255);
        memcpy(scratch.data(), p, n * 3 / 2);
        for (int i = 0; i < n; i++)
            p[i] = map[i] < 0 ? BYTE(fill.y) : scratch[map[i]];
        for (int i = 0; i < n / 4; i++)
        {
            int j = map[n + i];
            p[n + 2 * i] = j < 0 ? BYTE(fill.u) : scratch[n + j];
            p[n + 2 * i + 1] = j < 0 ? BYTE(fill.v) : scratch[n + j + 1];
        }
    }
    void blend(BYTE *dst, const BYTE *history, int length, int strength)
    {
        int i = useAvx2 ? simd::temporal(dst, history, length, strength) : 0;
        for (; i < length; ++i)
        {
            int d = history[i] - dst[i];
            int weight = std::max(0, 32 - std::abs(d)) * strength;
            dst[i] = BYTE(dst[i] + d * weight / 4000);
        }
    }
    std::vector<BYTE> foreground;
    void denoise(BYTE *p, NoiseMask mask, DWORD flags)
    {
        const int n = w * h, strength = c[Temporal];
        const bool chroma = !(c.noiseDisabled & Config::Chroma);
        const bool protect = !(c.noiseDisabled & Config::Protect);
        const int bytes = chroma ? n + n / 2 : n;
        if (previous.size() != size_t(bytes))
        {
            previous.assign(p, p + bytes);
            return;
        }
        // Project the last available output matte back to sensor blocks before grading.
        const int cols = (w + 15) / 16;
        bool guided = protect && mask.pixels;
        if (guided)
        {
            foreground.assign(cols * ((h + 7) / 8), 0);
            for (int y = 0; y < mask.height; ++y)
                for (int x = 0; x < mask.width; ++x)
                {
                    if (mask.pixels[y * mask.width + x] < .45f) continue;
                    int sx = (2 * x + 1) * w / (2 * mask.width);
                    int sy = (2 * y + 1) * h / (2 * mask.height);
                    if (flags & mirrorFlag) sx = w - 1 - sx;
                    int pos = geometry ? map[sy * w + sx] : sy * w + sx;
                    if (pos >= 0) foreground[pos / w / 8 * cols + pos % w / 16] = 1;
                }
        }
        // Match even offsets so each luma block and its NV12 chroma stay aligned.
        for (int y = 0; y < h; y += 8)
            for (int x = 0; x < w; x += 16)
            {
                const int bw = std::min(16, w - x), bh = std::min(8, h - y);
                const int pos = y * w + x;
                int dx = 0, dy = 0, amount = strength;
                if (bw == 16 && bh == 8)
                {
                    int sum = 0, edges = 0, error = 0;
                    for (int j = 1; j < 8; j += 2)
                        for (int i = 1; i < 16; i += 4)
                        {
                            int k = pos + j * w + i;
                            sum += p[k];
                            edges += abs(p[k] - p[k - 1]) + abs(p[k] - p[k - w]);
                            error += abs(p[k] - previous[k]);
                        }
                    if (!(c.noiseDisabled & Config::Light))
                        amount = std::min(100, strength * std::clamp(128 - sum / 64, 72, 120) / 100);
                    if (protect && edges > 32 * 16) amount = amount * 3 / 4;
                    if (guided && foreground[y / 8 * cols + x / 16]) amount = amount * 4 / 5;
                    if (!(c.noiseDisabled & Config::Motion) && error > 16 * 9)
                    {
                        int best = error;
                        for (int v : {-2, 0, 2})
                            for (int u : {-2, 0, 2})
                            {
                                if ((!u && !v) || x + u < 0 || y + v < 0 ||
                                    x + u + bw > w || y + v + bh > h) continue;
                                int cost = 0;
                                for (int j = 1; j < 8; j += 2)
                                    for (int i = 1; i < 16; i += 4)
                                    {
                                        int k = pos + j * w + i;
                                        cost += abs(p[k] - previous[k + v * w + u]);
                                    }
                                if (cost < best && cost * 4 < error * 3)
                                {
                                    best = cost;
                                    dx = u;
                                    dy = v;
                                }
                            }
                        if (best > 16 * 16) amount /= 3;
                    }
                }
                for (int j = 0; j < bh; ++j)
                {
                    int k = pos + j * w;
                    blend(p + k, previous.data() + k + dy * w + dx, bw, amount);
                }
                if (chroma)
                    for (int j = 0; j < bh / 2; ++j)
                    {
                        int k = n + (y / 2 + j) * w + x;
                        blend(p + k, previous.data() + k + dy / 2 * w + dx, bw, amount);
                    }
            }
        memcpy(previous.data(), p, bytes);
    }
    void detail(BYTE *p, NoiseMask mask, DWORD flags)
    {
        int n = w * h;
        if (c[Temporal])
            denoise(p, mask, flags);
        if (!details)
            return;
        memcpy(scratch.data(), p, n);
        const int smooth = c[Spatial], skin = c[Skin], sharp = c[Sharp], local = c[Contrast];
        for (int y = 1; y < h - 1; y++)
        {
            const int end = useAvx2 && w >= 32 ? simd::detailRow(p + y * w, scratch.data() + y * w,
                                                                 p + n + y / 2 * w, w, smooth, skin,
                                                                 sharp, y >= 8 && y < h - 8 ? local : 0)
                                               : 8;
            // Preserve the scalar border rule and handle non-vector-width tails.
            auto scalar = [&](int x) {
                const int i = y * w + x;
                const BYTE *s = scratch.data() + i;
                int center = *s, edge = center - ((s[-1] + s[1] + s[-w] + s[w] + 2) >> 2);
                int blur = smooth;
                if (skin)
                {
                    int uv = n + y / 2 * w + (x & ~1);
                    if (p[uv] > 74 && p[uv] < 128 && p[uv + 1] > 132 && p[uv + 1] < 180)
                        blur = std::max(blur, skin);
                }
                int v =
                    center + edge * sharp / 100 - edge * blur * std::max(0, 36 - std::abs(edge)) / 3600;
                if (local && y >= 8 && y < h - 8 && x >= 8 && x < w - 8)
                {
                    int base = (s[-8] + s[8] + s[-8 * w] + s[8 * w] + 2) >> 2;
                    v += std::clamp(center - base, -48, 48) * local / 200;
                }
                p[i] = clip(v);
            };
            for (int x = 1; x < std::min(8, w - 1); ++x)
                scalar(x);
            for (int x = end; x < w - 1; ++x)
                scalar(x);
        }
    }
    YUV grade(int y, int u, int v) const
    {
        int l = 298 * (y - 16);
        int a[3] = {clip((l + 409 * v + 128) >> 8), clip((l - 100 * u - 208 * v + 128) >> 8),
                    clip((l + 516 * u + 128) >> 8)};
        for (int j = 0; j < 3; j++)
            a[j] = clip(a[j] * (100 + c[Field(Red + j)]) / 100);
        int mix = c[Lut];
        if (mix)
        {
            // Red varies fastest in .cube. Interpolate at all eight enclosing corners.
            int q[3], t[3];
            for (int j = 0; j < 3; j++)
            {
                int k = a[j] * 16;
                q[j] = std::min(k / 255, 15);
                t[j] = k - q[j] * 255;
            }
            auto lerp = [](int x, int y, int t) { return (x * (255 - t) + y * t + 127) / 255; };
            for (int j = 0; j < 3; j++)
            {
                const BYTE *b = c.cube + 3 * (q[0] + 17 * q[1] + 289 * q[2]) + j;
                auto row = [&](int i) { return lerp(b[i], b[i + 3], t[0]); };
                auto plane = [&](int i) { return lerp(row(i), row(i + 51), t[1]); };
                int r = lerp(plane(0), plane(867), t[2]);
                a[j] = (a[j] * (100 - mix) + r * mix + 50) / 100;
            }
        }
        return rgb(a[0], a[1], a[2]);
    }
    void process(BYTE *p, int width, int height, DWORD flags, NoiseMask mask = {})
    {
        if (c[Bypass])
            return;
        if (c.active())
        {
            prepare(width, height);
            const int n = w * h;
            if (c[AutoLight])
            {
                int sum = 0, count = 0;
                for (int i = 0; i < h; i += 16)
                    for (int j = 0; j < w; j += 16)
                    {
                        sum += p[i * w + j];
                        count++;
                    }
                float gain = std::clamp(108.f / std::max(1.f, float(sum) / count - 16), .7f, 1.7f);
                exposure += .06f * (1 + (gain - 1) * c[AutoLight] / 100 - exposure);
                prepareTone();
            }
            if (details || c[Temporal])
                detail(p, mask, flags);
            if (graded)
            {
                if (tone)
                {
                    if (color)
                        applyGrade<true, true>(p);
                    else
                        applyGrade<true, false>(p);
                }
                else if (color)
                    applyGrade<false, true>(p);
                else
                    applyGrade<false, false>(p);
            }
            else
            {
                if (tone)
                    for (int i = 0; i < n; i++)
                        p[i] = curve[p[i]];
                if (color)
                    for (int i = n; i < n + n / 2; i += 2)
                    {
                        auto uv = colors[p[i] + 256 * p[i + 1]];
                        p[i] = BYTE(uv);
                        p[i + 1] = BYTE(uv >> 8);
                    }
            }
            if (geometry)
                remap(p);
        }
        transformNV12(p, width, height, flags);
    }
};
} // namespace kiyo
