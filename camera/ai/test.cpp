#include "../common.h"
#include "process.h"
int main()
{
    try
    {
        kiyo::Models m;
        m.init();
        std::vector<BYTE> image(1920 * 1080 * 3 / 2, 128);
        kiyo::Prediction out;
        m.predict(image.data(), 1920, 1080, true, true, out);
        auto start = GetTickCount64();
        for (int i = 0; i < 10; ++i)
            m.predict(image.data(), 1920, 1080, true, true, out);
        printf("ORT CPU, segmentation + face: %.1f ms; empty: person=%d face=%.2f\n",
               (GetTickCount64() - start) / 10., out.person, out.face.width);
        if (out.person || out.face.width)
            return 1;
        kiyo::AiProcessor ai;
        ai.c.mode = 3;
        ai.c.rgb = 0x00ff00;
        ai.pred.tick = 1;
        ai.composite(image.data(), 1920, 1080);
        if (image[0] != 144 || image[1920 * 1080] != 54 || image.back() != 34)
            return 2;
        ai.pred.mask.fill(1);
        ai.lastMask = 0;
        image[0] = 90;
        ai.composite(image.data(), 1920, 1080);
        if (image[0] != 90)
            return 3;
        ai.c.away = 2;
        if (ai.absent(1) || ai.absent(2000) || !ai.absent(2001))
            return 4;
        ai.pred.person = true;
        if (ai.absent(2002))
            return 5;
        ai.c.light = 100;
        kiyo::FaceBox face{.7f, .5f, .1f, .2f};
        ai.illuminate(image.data(), 1920, 1080, face);
        if (image[540 * 1920 + 1344] <= 144 || image[0] != 90)
            return 6;
        ai.c.zoom = 50;
        ai.frameFace(image.data(), 1920, 1080, face, .1f);
        if (ai.centerX <= .5f || ai.scale <= 1)
            return 7;
        ai.c.mode = 2;
        ai.pred.mask.fill(0);
        ai.lastMask = 0;
        ai.background.pixels.assign(image.size(), 77);
        ai.composite(image.data(), 1920, 1080);
        if (image != ai.background.pixels)
            return 8;
        ai.c.mode = 1;
        ai.c.blur = 100;
        for (int y = 0; y < 1080; ++y)
            std::fill_n(image.begin() + y * 1920, 960, 200);
        ai.composite(image.data(), 1920, 1080);
        if (image[960] <= 77 || image[960] >= 200)
            return 9;
    }
    catch (const std::exception &e)
    {
        puts(e.what());
        return 1;
    }
}
