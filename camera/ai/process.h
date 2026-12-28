#pragma once
#include "config.h"
#include "inference.h"
#include <condition_variable>
#include <thread>
#include <mutex>
#include <sddl.h>

namespace kiyo
{
// Each physical pump owns at most one inference job. Do not queue stale frames.
class Vision
{
    std::mutex mutex;
    std::condition_variable ready;
    std::vector<BYTE> frame;
    Prediction latest;
    bool stop = false, busy = false, failed = false;
    ULONGLONG submitted = 0;
    const int w, h;
    const bool mask, face;
    std::thread worker;
    void run()
    {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        try
        {
            Models models;
            models.init();
            Prediction result;
            for (;;)
            {
                std::unique_lock lock(mutex);
                ready.wait(lock, [&] { return stop || busy; });
                if (stop)
                    return;
                auto now = submitted;
                lock.unlock();
                bool find = face && now - result.faceTick >= 145;
                models.predict(frame.data(), w, h, mask, find, result);
                if (find)
                    result.faceTick = now;
                result.tick = now;
                lock.lock();
                latest = result;
                busy = false;
            }
        }
        catch (...)
        {
            std::lock_guard lock(mutex);
            failed = true;
        }
    }

  public:
    Vision(int x, int y, bool m, bool f)
        : frame(x * y * 3 / 2), w(x), h(y), mask(m), face(f), worker(&Vision::run, this)
    {
    }
    ~Vision()
    {
        {
            std::lock_guard lock(mutex);
            stop = true;
        }
        ready.notify_one();
        worker.join();
    }
    bool matches(int x, int y, bool m, bool f) const
    {
        return w == x && h == y && mask == m && face == f;
    }
    bool update(const BYTE *p, ULONGLONG now, Prediction &out)
    {
        std::lock_guard lock(mutex);
        if (failed)
            return false;
        if (!busy && now - submitted >= (mask ? 75 : 145))
        {
            memcpy(frame.data(), p, frame.size());
            busy = true;
            submitted = now;
            ready.notify_one();
        }
        if (out.tick != latest.tick)
            out = latest;
        return true;
    }
};

struct AiProcessor
{
    AiConfig c;
    std::unique_ptr<Vision> worker;
    Prediction pred;
    Still background, cover;
    std::vector<BYTE> alpha, reduced, scratch, crop;
    std::vector<int> xs;
    ULONGLONG lastSeen = 0, lastTime = 0, lastMask = 0;
    float centerX = .5f, centerY = .5f, scale = 1;
    HANDLE health = nullptr;
    ~AiProcessor()
    {
        if (health)
            CloseHandle(health);
    }
    void status(bool ok)
    {
        if (!health)
        {
            PSECURITY_DESCRIPTOR sd = nullptr;
            if (ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    L"D:P(A;;GA;;;LS)(A;;GA;;;SY)(A;;0x00100000;;;BA)", SDDL_REVISION_1, &sd, nullptr))
            {
                SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
                health = CreateEventW(&sa, TRUE, FALSE, LR"(Global\MyDevicesKiyoAI-0E03)");
                LocalFree(sd);
            }
        }
        if (health)
        {
            if (ok)
                SetEvent(health);
            else
                ResetEvent(health);
        }
    }
    void configure(AiConfig next, int w, int h)
    {
        bool mask = next.mode || next.away, face = next.zoom || next.light;
        if (worker && (!next.active() || !worker->matches(w, h, mask, face)))
        {
            worker.reset();
            if (health)
            {
                CloseHandle(health);
                health = nullptr;
            }
            pred = {};
            lastTime = lastMask = lastSeen = 0;
            centerX = centerY = .5f;
            scale = 1;
        }
        if (next.away != c.away)
            lastSeen = 0;
        if (!next.zoom)
        {
            centerX = centerY = .5f;
            scale = 1;
        }
        if (next.mode == 2)
            background.load(w, h, next.background.id);
        else
            background = {};
        if (next.away)
            cover.load(w, h, selectedCover().id);
        else
            cover = {};
        c = next;
        if (c.active() && !worker)
            worker = std::make_unique<Vision>(w, h, mask, face);
    }
    void updateMask()
    {
        if (lastMask == pred.tick)
            return;
        alpha.resize(area);
        for (int i = 0; i < area; i++)
        {
            float v = std::clamp((pred.mask[i] - .16f) * 1.47f, 0.f, 1.f);
            int next = int(255 * v * v * (3 - 2 * v));
            alpha[i] = BYTE(lastMask ? (alpha[i] + 3 * next + 2) / 4 : next);
        }
        lastMask = pred.tick;
    }
    // Blur on a reduced grid; separable sliding sums keep work independent of radius.
    void blur(const BYTE *p, int w, int h)
    {
        reduced.resize(area * 3);
        scratch.resize(area * 3);
        for (int y = 0; y < mh; y++)
            for (int x = 0; x < mw; x++)
            {
                int sx = (2 * x + 1) * w / (2 * mw), sy = (2 * y + 1) * h / (2 * mh);
                int uv = w * h + (sy / 2) * w + (sx & ~1), i = y * mw + x;
                reduced[i] = p[sy * w + sx];
                reduced[area + i] = p[uv];
                reduced[area * 2 + i] = p[uv + 1];
            }
        int r = 1 + int(c.blur) * 15 / 100;
        for (int pass = 0; pass < 2; pass++)
            for (int axis = 0; axis < 2; axis++)
            {
                int len = axis ? mh : mw, step = axis ? mw : 1;
                for (int k = 0; k < 3; k++)
                    for (int row = 0; row < (axis ? mw : mh); row++)
                    {
                        int start = k * area + row * (axis ? 1 : mw);
                        auto sample = [&](int i) {
                            return reduced[start + std::clamp(i, 0, len - 1) * step];
                        };
                        int sum = 0;
                        for (int i = -r; i <= r; i++)
                            sum += sample(i);
                        for (int i = 0; i < len; i++)
                        {
                            scratch[start + i * step] = BYTE(sum / (r * 2 + 1));
                            sum += sample(i + r + 1) - sample(i - r);
                        }
                    }
                reduced.swap(scratch);
            }
    }
    void composite(BYTE *p, int w, int h)
    {
        updateMask();
        if (c.mode == 1)
            blur(p, w, h);
        int r = c.rgb >> 16, g = (c.rgb >> 8) & 255, b = c.rgb & 255;
        int color[] = {16 + ((66 * r + 129 * g + 25 * b + 128) >> 8),
                       128 + ((-38 * r - 74 * g + 112 * b + 128) >> 8),
                       128 + ((112 * r - 94 * g - 18 * b + 128) >> 8)};
        int pixels = w * h;
        xs.resize(w / 2);
        for (int x = 0; x < w / 2; x++)
            xs[x] = x * (mw - 1) * 512 / w;
        for (int y = 0; y < h; y += 2)
        {
            int fy = y * (mh - 1) * 256 / h, row = (fy >> 8) * mw;
            fy &= 255;
            for (int x = 0; x < w; x += 2)
            {
                int fx = xs[x / 2], i = row + (fx >> 8);
                fx &= 255;
                auto interp = [&](const BYTE *v) {
                    return (((256 - fx) * v[i] + fx * v[i + 1]) * (256 - fy) +
                            ((256 - fx) * v[i + mw] + fx * v[i + mw + 1]) * fy + 32768) >>
                           16;
                };
                int a = interp(alpha.data());
                if (a == 255)
                    continue;
                auto mix = [&](int pos, int fill) {
                    int bg = c.mode == 2 ? background.pixels[pos] : fill;
                    p[pos] = BYTE((p[pos] * a + bg * (255 - a) + 127) / 255);
                };
                int l = y * w + x, uv = pixels + y / 2 * w + x;
                int value = c.mode == 1 ? interp(reduced.data()) : color[0];
                mix(l, value);
                mix(l + 1, value);
                mix(l + w, value);
                mix(l + w + 1, value);
                mix(uv, c.mode == 1 ? interp(reduced.data() + area) : color[1]);
                mix(uv + 1, c.mode == 1 ? interp(reduced.data() + 2 * area) : color[2]);
            }
        }
    }
    void illuminate(BYTE *p, int w, int h, FaceBox f)
    {
        float rx = f.width * w * .8f, ry = f.height * h * .88f;
        if (rx < 1 || ry < 1)
            return;
        for (int y = std::max(0, int(f.y * h - ry)); y < std::min(h, int(f.y * h + ry)); y++)
        {
            float dy = (y - f.y * h) / ry;
            for (int x = std::max(0, int(f.x * w - rx)); x < std::min(w, int(f.x * w + rx)); x++)
            {
                float dx = (x - f.x * w) / rx, weight = std::max(0.f, 1 - dx * dx - dy * dy);
                BYTE &v = p[y * w + x];
                v = BYTE(v + std::max(0, 235 - v) * weight * c.light * .004f);
            }
        }
    }
    void frameFace(BYTE *p, int w, int h, FaceBox f, float dt)
    {
        float strength = 1 - std::exp(-dt * (1 + c.speed * .07f));
        scale += ((f.width ? 1 + c.zoom * .01f : 1) - scale) * strength;
        float half = .5f / scale;
        auto follow = [&](float &pos, float goal) {
            if (std::abs(goal - pos) > .012f)
                pos += (goal - pos) * strength;
            pos = std::clamp(pos, half, 1 - half);
        };
        follow(centerX, f.width ? f.x : .5f);
        follow(centerY, f.width ? f.y + .085f / scale : .5f);
        if (scale < 1.001f)
            return;
        crop.resize(w * h * 3 / 2);
        xs.resize(w);
        for (int i = 0; i < w; i++)
            xs[i] = std::clamp(int((centerX - half) * w + i / scale), 0, w - 1);
        for (int y = 0; y < h; y++)
        {
            int sy = std::clamp(int((centerY - half) * h + y / scale), 0, h - 1);
            for (int x = 0; x < w; x++)
                crop[y * w + x] = p[sy * w + xs[x]];
            if (y & 1)
                continue;
            for (int x = 0; x < w; x += 2)
                memcpy(&crop[w * h + y / 2 * w + x], p + w * h + sy / 2 * w + (xs[x] & ~1), 2);
        }
        memcpy(p, crop.data(), crop.size());
    }
    bool absent(ULONGLONG now)
    {
        if (!lastSeen || pred.person)
            lastSeen = now;
        return c.away && now - lastSeen >= c.away * 1000ULL;
    }
    void process(BYTE *p, int w, int h, ULONGLONG now, bool previewOnly)
    {
        if (!worker)
            return;
        bool valid = worker->update(p, now, pred) && pred.tick && now - pred.tick < 800;
        status(valid);
        if (!valid)
        {
            if (c.mode || (c.away && !previewOnly))
            {
                memset(p, 16, w * h);
                memset(p + w * h, 128, w * h / 2);
            }
            return;
        }
        if (absent(now) && !previewOnly)
        {
            memcpy(p, cover.pixels.data(), cover.pixels.size());
            return;
        }
        float dt = lastTime ? std::min(.1f, float(now - lastTime) * .001f) : .033f;
        lastTime = now;
        if (c.mode)
            composite(p, w, h);
        if (c.light && pred.face.width)
            illuminate(p, w, h, pred.face);
        if (c.zoom)
            frameFace(p, w, h, pred.face, dt);
    }
};
} // namespace kiyo
