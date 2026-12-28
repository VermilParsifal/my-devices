#pragma once
#include "config.h"
#include "matte.h"
#include "status.h"
#include <chrono>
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
    std::vector<BYTE> frame, pending;
    Prediction latest;
    bool stop = false, busy = false, failed = false;
    ULONGLONG submitted = 0;
    const int w, h;
    const bool mask, face, awayEnabled;
    const DWORD quality;
    std::thread worker;
    void run()
    {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        try
        {
            Models models;
            models.init(quality + 1);
            Prediction result(quality == 2 ? 512 : 384);
            const auto interval = std::chrono::milliseconds(!mask ? 145 : quality == 0 ? 100 : 50);
            auto deadline = std::chrono::steady_clock::now();
            SilhouetteFilter matte;
            Shoulders body;
            unsigned confirmations = 0;
            ULONGLONG lastSubject = 0;
            ULONGLONG lastPalmCheck = 0;
            Palms palms{};
            bool confidentPalm = false;
            for (;;)
            {
                std::unique_lock lock(mutex);
                ready.wait(lock, [&] { return stop || busy; });
                if (stop || ready.wait_until(lock, deadline, [&] { return stop; }))
                    return;
                deadline = std::chrono::steady_clock::now() + interval;
                frame.swap(pending);
                busy = false;
                auto now = submitted;
                lock.unlock();
                bool find = face && now - result.faceTick >= 145;
                auto start = std::chrono::steady_clock::now();
                models.predict(frame.data(), w, h, mask, find, result);
                if (mask)
                {
                    auto count = [&] {
                        return DWORD(std::count_if(result.mask.begin(), result.mask.end(),
                                                   [](float a) { return a > .5f; }));
                    };
                    auto original = count();
                    if (find && !supportedFace(result))
                        result.face = {};
                    if (now - lastPalmCheck >= 100)
                    {
                        confidentPalm = models.hasPalm(frame.data(), w, h, &palms);
                        result.palmLoaded = true;
                        lastPalmCheck = now;
                    }
                    matte.filter(result, palms);
                    if (find)
                    {
                        confirmations = result.face.width ? std::min(2u, confirmations + 1) : 0;
                        if (confirmations == 2)
                            body.remember(frame.data(), w, h, result);
                        result.shoulders =
                            !result.face.width && body.matches(frame.data(), w, h, result);
                        bool lost = awayEnabled && !result.face.width && !result.shoulders;
                        result.partial = lost && croppedTorso(result, result.partial);
                        result.palm = lost && !result.partial && confidentPalm;
                        if (result.face.width || result.shoulders || result.partial || confidentPalm)
                            lastSubject = now;
                    }
                    // A disconnected illustration can itself be the largest mask in an empty room.
                    if (!lastSubject || now - lastSubject > 1500)
                    {
                        std::fill(result.mask.begin(), result.mask.end(), 0.f);
                        body.reference.clear();
                    }
                    result.maskPixels = count();
                    result.removedPixels = original - result.maskPixels;
                }
                result.micros = DWORD(std::chrono::duration_cast<std::chrono::microseconds>(
                                          std::chrono::steady_clock::now() - start)
                                          .count());
                ++result.jobs;
                if (find)
                    result.faceTick = now;
                result.tick = now;
                lock.lock();
                latest = result;
            }
        }
        catch (...)
        {
            std::lock_guard lock(mutex);
            failed = true;
        }
    }

  public:
    Vision(int x, int y, bool m, bool f, bool a, DWORD level)
        : frame(x * y * 3 / 2), pending(frame.size()), w(x), h(y), mask(m), face(f),
          awayEnabled(a), quality(level), worker(&Vision::run, this)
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
    bool matches(int x, int y, bool m, bool f, bool a) const
    {
        return w == x && h == y && mask == m && face == f && awayEnabled == a;
    }
    bool update(const BYTE *p, ULONGLONG now, Prediction &out)
    {
        std::lock_guard lock(mutex);
        if (failed)
            return false;
        if (now != submitted && (mask || now - submitted >= 145))
        {
            memcpy(pending.data(), p, pending.size());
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
    StatsWriter stats;
    std::unique_ptr<Vision> worker;
    Prediction pred;
    Still background, cover;
    std::vector<BYTE> alpha, reduced, scratch, crop;
    std::vector<int> xs;
    ULONGLONG lastSeen = 0, lastTime = 0, lastMask = 0;
    ULONGLONG lastDetection = 0, trackedAt = 0;
    unsigned hits = 0;
    FaceBox tracked;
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
        bool mask = next.mode != 0 || next.away, face = mask || next.zoom || next.light;
        if (worker && (!next.active() || (mask && next.quality != c.quality) ||
                       !worker->matches(w, h, mask, face, next.away != 0)))
        {
            worker.reset();
            if (health)
            {
                CloseHandle(health);
                health = nullptr;
            }
            pred = {};
            tracked = {};
            trackedAt = lastDetection = hits = 0;
            lastTime = lastMask = lastSeen = 0;
            centerX = centerY = .5f;
            scale = 1;
        }
        if (next.away != c.away)
            lastSeen = lastDetection = hits = 0;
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
            worker = std::make_unique<Vision>(w, h, mask, face, next.away != 0, next.quality);
    }
    void updateMask()
    {
        if (lastMask == pred.tick)
            return;
        const int area = pred.size.area;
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
        const auto [mw, mh, area] = pred.size;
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
        int r = (1 + int(c.blur) * 15 / 100) * mw / 256;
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
        const auto [mw, mh, area] = pred.size;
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
        if (!lastSeen)
            lastSeen = now;
        if (pred.faceTick && pred.faceTick != lastDetection)
        {
            lastDetection = pred.faceTick;
            if (pred.face.width * pred.face.height >= .0025f)
            {
                hits = std::min(2u, hits + 1);
                if (hits >= 2)
                {
                    lastSeen = now;
                    tracked = pred.face;
                    trackedAt = now;
                }
            }
            else
            {
                hits = 0;
                if (((trackedAt && pred.shoulders) || pred.partial || pred.palm) && c.away &&
                    now - lastSeen < c.away * 1000ULL)
                    lastSeen = now;
            }
        }
        if (now - trackedAt > 500)
            tracked = {};
        return c.away && now - lastSeen >= c.away * 1000ULL;
    }
    void process(BYTE *p, int w, int h, ULONGLONG now, bool previewOnly)
    {
        if (!worker)
            return;
        bool ok = worker->update(p, now, pred);
        bool valid = ok && pred.tick && now - pred.tick < 800;
        status(valid);
        bool away = valid && absent(now) && !previewOnly;
        DWORD flags = ok ? 0 : Failed;
        if (ok && pred.jobs)
        {
            if (c.mode || c.away)
                flags |= MaskLoaded;
            if (pred.shoulders && !away)
                flags |= BodyHeld;
            if (pred.palmLoaded)
                flags |= PalmLoaded;
            if (pred.palm)
                flags |= PalmFound;
            if (pred.partial)
                flags |= TorsoFound;
            if (pred.faceTick)
                flags |= FaceLoaded;
            if (tracked.width)
                flags |= FaceFound;
            if (away)
                flags |= AutoCover;
            if (valid)
                flags |= Running;
        }
        stats.publish({pred.tick, flags, pred.jobs, pred.micros, DWORD(scale * 100 + .5f),
                       pred.maskPixels, pred.removedPixels});
        if (!valid)
        {
            if (c.mode || (c.away && !previewOnly))
            {
                memset(p, 16, w * h);
                memset(p + w * h, 128, w * h / 2);
            }
            return;
        }
        if (away)
        {
            memcpy(p, cover.pixels.data(), cover.pixels.size());
            return;
        }
        float dt = lastTime ? std::min(.1f, float(now - lastTime) * .001f) : .033f;
        lastTime = now;
        if (c.mode)
            composite(p, w, h);
        if (c.light && tracked.width)
            illuminate(p, w, h, tracked);
        if (c.zoom)
            frameFace(p, w, h, tracked, dt);
    }
};
} // namespace kiyo
