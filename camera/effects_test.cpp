#include "common.h"
#include "effects.h"
#include <cassert>
#include <chrono>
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
int main()
{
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
