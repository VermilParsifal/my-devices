#include "../common.h"
#include "process.h"
int main()
{
    try
    {
        kiyo::Models m;
        m.init();
        std::vector<BYTE> image(1920 * 1080 * 3 / 2, 128);
        for (int level : {0, 2})
        {
            kiyo::Models other;
            other.init(level + 1);
            kiyo::Prediction check(level == 2 ? 512 : 384);
            for (int i = 0; i < 2; ++i)
                other.predict(image.data(), 1920, 1080, true, false, check);
            if (!std::all_of(check.mask.begin(), check.mask.end(),
                             [](float a) { return a >= 0 && a <= 1; }))
                return 26;
        }
        kiyo::Prediction out;
        m.predict(image.data(), 1920, 1080, true, true, out);
        auto start = GetTickCount64();
        for (int i = 0; i < 10; ++i)
            m.predict(image.data(), 1920, 1080, true, true, out);
        printf("ORT CPU, segmentation + face: %.1f ms; empty: face=%.2f\n",
               (GetTickCount64() - start) / 10., out.face.width);
        if (out.face.width)
            return 1;
        if (m.hasPalm(image.data(), 1920, 1080))
            return 17;
        kiyo::AiProcessor ai;
        ai.c.mode = 3;
        ai.c.rgb = 0x00ff00;
        ai.pred.tick = 1;
        ai.composite(image.data(), 1920, 1080);
        if (image[0] != 144 || image[1920 * 1080] != 54 || image.back() != 34)
            return 2;
        std::fill(ai.pred.mask.begin(), ai.pred.mask.end(), 1.f);
        ai.lastMask = 0;
        image[0] = 90;
        ai.composite(image.data(), 1920, 1080);
        if (image[0] != 90)
            return 3;
        ai.c.away = 2;
        if (ai.absent(1) || ai.absent(2000) || !ai.absent(2001))
            return 4;
        ai.pred.face = {.5f, .5f, .12f, .2f};
        ai.pred.faceTick = 2002;
        if (!ai.absent(2002) || !ai.absent(2100))
            return 5;
        ai.pred.faceTick = 2202;
        if (ai.absent(2202))
            return 10;
        ai.pred.face = {};
        ai.pred.faceTick = 2402;
        if (ai.absent(2402) || !ai.absent(4202))
            return 11;
        ai.pred.shoulders = true;
        ai.pred.faceTick = 4402;
        if (!ai.absent(4402))
            return 13;
        ai.lastSeen = 4402;
        ai.pred.faceTick = 5000;
        if (ai.absent(5000) || ai.absent(6500) || !ai.absent(7000))
            return 14;
        ai.pred.shoulders = false;
        ai.pred.palm = true;
        ai.pred.faceTick = 7100;
        if (!ai.absent(7100))
            return 18;
        ai.lastSeen = 7100;
        ai.pred.faceTick = 8000;
        if (ai.absent(8000) || ai.absent(9500))
            return 19;
        ai.pred.palm = false;
        ai.pred.partial = true;
        ai.pred.faceTick = 9600;
        if (ai.absent(9600) || ai.absent(11000) || !ai.absent(11600))
            return 20;
        out = kiyo::Prediction(256); // Original synthetic fixtures use a 256 x 144 grid.
        kiyo::Shoulders body;
        out.face = {.5f, .6f, .12f, .25f};
        std::fill(out.mask.begin(), out.mask.end(), 1.f);
        if (!kiyo::croppedTorso(out))
            return 21;
        body.remember(image.data(), 1920, 1080, out);
        if (!kiyo::supportedFace(out) || !body.matches(image.data(), 1920, 1080, out))
            return 15;
        std::fill(out.mask.begin(), out.mask.end(), 0.f);
        if (kiyo::supportedFace(out) || body.matches(image.data(), 1920, 1080, out))
            return 16;
        for (int y = 10; y < 25; y++)
            for (int x = 40; x < 50; x++)
                out.mask[y * out.size.mw + x] = 1;
        for (int y = 75; y < 130; y++)
            for (int x = 90; x < 140; x++)
                out.mask[y * out.size.mw + x] = 1;
        kiyo::SilhouetteFilter matte;
        auto withHand = out;
        kiyo::Palms palms{};
        palms[0] = {34, 12, 6};
        matte.filter(withHand, palms);
        if (withHand.mask[15 * out.size.mw + 45] != 1) return 27;
        matte.filter(out);
        if (kiyo::croppedTorso(out))
            return 22;
        for (int y = 14; y < 132; ++y)
            std::fill_n(out.mask.begin() + y * out.size.mw + 100, 100, 1.f);
        if (!kiyo::croppedTorso(out))
            return 23;
        std::fill_n(out.mask.begin(), out.size.mw * 55, 0.f);
        if (kiyo::croppedTorso(out) || !kiyo::croppedTorso(out, true))
            return 24;
        std::fill_n(out.mask.begin(), out.size.mw * 67, 0.f);
        if (kiyo::croppedTorso(out, true))
            return 25;
        if (out.mask[15 * out.size.mw + 45] != 0 || out.mask[80 * out.size.mw + 100] != 1)
            return 12;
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
        std::fill(ai.pred.mask.begin(), ai.pred.mask.end(), 0.f);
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
