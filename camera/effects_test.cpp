#include "common.h"
#include "effects.h"
#include <cassert>
#include <chrono>
#include <random>
using namespace kiyo;

void set(Config &c, Field i, int v)
{
    c.enabled |= 1u << i;
    c.values[i] = v;
}
void cube(Config &c)
{
    strcpy_s(c.name, "invert");
    int i = 0;
    for (int b = 0; b <= 16; b++)
        for (int g = 0; g <= 16; g++)
            for (int r = 0; r <= 16; r++)
                for (int channel : {r, g, b})
                    c.cube[i++] = 255 - (channel * 255 + 8) / 16;
}
// Compare both the visible output and history carried over to the next frame.
static void checkDetails()
{
    std::mt19937 random(987);
    for (int w : {8, 30, 32, 34, 50, 96, 1280, 1920})
    {
        constexpr int h = 36;
        for (int mode = 0; mode < 8; ++mode)
        {
            Config config;
            set(config, Temporal, mode & 1 ? 100 : 57);
            set(config, Spatial, mode & 2 ? 0 : 100);
            set(config, Skin, mode & 2 ? 100 : 30);
            set(config, Sharp, mode & 1 ? 100 : 17);
            set(config, Contrast, mode & 4 ? 100 : 0);
            Processor reference, fast;
            reference.useAvx2 = false;
            reference.configure(config);
            fast.configure(config);
            for (int frame = 0; frame < 4; ++frame)
            {
                std::vector<BYTE> pixels(w * h * 3 / 2);
                for (auto &v : pixels)
                    v = BYTE(random());
                const BYTE u[] = {74, 75, 127, 128}, v[] = {132, 133, 179, 180};
                for (int i = w * h; i < int(pixels.size()); i += 2)
                {
                    pixels[i] = u[random() % 4];
                    pixels[i + 1] = v[random() % 4];
                }
                auto expected = pixels;
                reference.process(expected.data(), w, h, 0);
                fast.process(pixels.data(), w, h, 0);
                assert(pixels == expected && reference.previous == fast.previous);
            }
        }
    }
}

static void checkGrade()
{
    std::mt19937 random(721);
    for (int mode = 0; mode < 4; mode++)
    {
        Config config;
        cube(config);
        set(config, Lut, 80);
        set(config, Red, -15);
        if (mode & 1)
            set(config, Gamma, 25);
        if (mode & 2)
            set(config, Warmth, -25);
        Processor fx;
        fx.configure(config);
        constexpr int w = 128, h = 64, n = w * h;
        std::vector<BYTE> pixels(n * 3 / 2);
        for (auto &v : pixels)
            v = BYTE(random());
        auto expected = pixels;
        fx.process(pixels.data(), w, h, 0);
        // Independent scalar interpolation with the original rounding order.
        for (int i = 0; i < n; i++)
            if (fx.tone)
                expected[i] = fx.curve[expected[i]];
        for (int i = 0; i < n / 4; ++i)
        {
            int uv = n + i * 2;
            unsigned pair = expected[uv] + 256u * expected[uv + 1];
            if (fx.color)
                pair = fx.colors[pair];
            int u = pair & 255, v = pair >> 8;
            int top = i / (w / 2) * 2 * w + i % (w / 2) * 2;
            unsigned totalU = 0, totalV = 0;
            for (int j : {top, top + 1, top + w, top + w + 1})
            {
                int y = expected[j], luma = 0;
                for (int corner = 0; corner < 8; corner++)
                {
                    int a = corner & 1, b = (corner >> 1) & 1, d = corner >> 2;
                    int weight =
                        (a ? y % 8 : 8 - y % 8) * (b ? u % 8 : 8 - u % 8) * (d ? v % 8 : 8 - v % 8);
                    auto q = fx.grid[y / 8 + a + 33 * (u / 8 + b + 33 * (v / 8 + d))];
                    luma += weight * (q & 255);
                    totalU += weight * ((q >> 20) & 255);
                    totalV += weight * ((q >> 40) & 255);
                }
                expected[j] = BYTE((luma + 256) >> 9);
            }
            expected[uv] = BYTE((totalU + 1024) >> 11);
            expected[uv + 1] = BYTE((totalV + 1024) >> 11);
        }
        assert(pixels == expected);
    }
}
int main()
{
    checkDetails();
    {
        Config config;
        set(config, Temporal, 100);
        Processor proc;
        proc.configure(config);
        std::vector<BYTE> a(64 * 32 * 3 / 2, 100);
        proc.process(a.data(), 64, 32, 0);
        std::fill(a.begin(), a.end(), 110);
        a[99] = 220;
        proc.process(a.data(), 64, 32, 0);
        assert(a[0] < 110 && a.back() < 110 && a[99] == 220);
        config.noiseDisabled = Config::Chroma;
        proc.configure(config);
        std::fill(a.begin(), a.end(), 100);
        proc.process(a.data(), 64, 32, 0);
        assert(a.front() == 100);
        std::fill(a.begin(), a.end(), 110);
        proc.process(a.data(), 64, 32, 0);
        assert(a.front() < 110 && a.back() == 110);
        // A two-pixel translation plus noise should use the aligned history.
        for (int y = 0; y < 32; ++y)
            for (int x = 0; x < 64; ++x)
            {
                proc.previous[y * 64 + x] = BYTE(30 + (x % 8) * 20);
                a[y * 64 + x] = BYTE(38 + ((x + 2) % 8) * 20);
            }
        auto noisy = a[16];
        proc.process(a.data(), 64, 32, 0);
        assert(a[16] < noisy && a[16] >= noisy - 8);
    }
    checkGrade();
    Config c;
    Processor fx;
    assert(c.valid());
    set(c, Left, 46);
    assert(!c.valid());
    c = {};
    set(c, Lut, 50);
    assert(!c.valid());
    c = {};
    cube(c);
    std::vector<BYTE> src(64 * 36 * 3 / 2);
    for (int i = 0; i < 64 * 36; i++)
        src[i] = BYTE(32 + (i % 170));
    for (int i = 64 * 36; i < int(src.size()); i += 2)
    {
        src[i] = 102;
        src[i + 1] = 152;
    }
    src[64 * 4 + 14] += 15;
    auto run = [&](DWORD flags = 0) {
        assert(c.valid());
        auto frame = src;
        fx.configure(c);
        fx.process(frame.data(), 64, 36, flags);
        return frame;
    };
    assert(run() == src);
    for (int i = 0; i < Matte; i++)
    {
        set(c, Field(i),
            i == Rotation || i == Aspect || i == Flip ? 1
            : i >= Left && i <= Bottom                ? 20
                                                      : 70);
        if (i == Pan || i == Tilt)
            set(c, Zoom, 80);
        if (i == Temporal)
        {
            run();
            src[0] += 8;
        }
        auto frame = run();
        if (frame == src)
        {
            printf("unchanged %d\n", i);
            return 1;
        }
        c.enabled = 0;
        assert(run() == src);
    }
    c = {};
    set(c, Flip, 1);
    auto flip = run();
    assert(flip[0] == src[64 * 35] && flip[64 * 35] == src[0]);
    set(c, Bypass, 1);
    assert(run(mirrorFlag | monoFlag) == src);
    c = {};
    set(c, Aspect, 2);
    set(c, Matte, 0xffffff);
    auto square = run();
    assert(square[0] == 235 && square[32] == src[32]);
    c = {};
    set(c, Rotation, 2);
    auto rotated = run();
    assert(rotated[0] == src[64 * 36 - 1]);
    c = {};
    cube(c);
    set(c, Lut, 100);
    auto inverse = run();
    assert(inverse[0] > 175 && inverse[64 * 36] > 128);
    printf("all effects ok\n");
    const int w = 1920, h = 1080;
    std::vector<BYTE> frame(w * h * 3 / 2, 128);
    for (int i = 0; i < w * h; i++)
        frame[i] = BYTE(16 + (i % 218));
    c = {};
    set(c, Gamma, 15);
    set(c, Warmth, 10);
    set(c, Shadows, 12);
    for (int i = 0; i < 4; i++)
    {
        if (i == 1)
        {
            set(c, Spatial, 20);
            set(c, Sharp, 10);
            set(c, Temporal, 30);
            set(c, Contrast, 12);
        }
        if (i == 2)
        {
            set(c, Zoom, 15);
            set(c, Lens, 10);
        }
        if (i == 3)
        {
            cube(c);
            set(c, Lut, 50);
        }
        fx.configure(c);
        fx.process(frame.data(), w, h, 0);
        auto start = std::chrono::steady_clock::now();
        for (int j = 0; j < 8; j++)
            fx.process(frame.data(), w, h, 0);
        printf(
            "stage %d %.2f ms %d\n", i,
            std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - start).count() /
                8,
            frame[0]);
    }
}
