#pragma once
#include "inference.h"

namespace kiyo
{
// Compare a small grid over the shoulders with the last confirmed person.
// Never learn a new reference while the face is missing, or reopen from this alone.
struct Shoulders
{
    struct Sample
    {
        int x, y, luma, u, v;
    };
    std::vector<Sample> reference;
    void remember(const BYTE *p, int w, int h, const Prediction &r)
    {
        const auto [mw, mh, area] = r.size;
        reference.clear();
        auto f = r.face;
        for (int j = 0; j < 8; ++j)
            for (int i = -8; i <= 8; ++i)
            {
                int x = int((f.x + f.width * i * .125f) * mw);
                int y = int((f.y + f.height * (.47f + .08f * j)) * mh);
                if (x < 0 || x >= mw || y < 0 || y >= mh || r.mask[y * mw + x] < .65f)
                    continue;
                int sx = x * w / mw, sy = y * h / mh;
                auto uv = p + w * h + sy / 2 * w + (sx & ~1);
                reference.push_back({x, y, p[sy * w + sx], uv[0], uv[1]});
            }
    }
    bool matches(const BYTE *p, int w, int h, const Prediction &r) const
    {
        const auto [mw, mh, area] = r.size;
        if (reference.size() < 12)
            return false;
        for (int dx : {0, -6, 6, -12, 12})
        {
            size_t hits = 0;
            for (auto s : reference)
            {
                int x = s.x + dx;
                if (x < 0 || x >= mw || r.mask[s.y * mw + x] < .55f)
                    continue;
                int sx = x * w / mw, sy = s.y * h / mh;
                auto uv = p + w * h + sy / 2 * w + (sx & ~1);
                if (abs(p[sy * w + sx] - s.luma) < 36 && abs(uv[0] - s.u) + abs(uv[1] - s.v) < 24)
                    ++hits;
            }
            if (hits * 100 >= reference.size() * 55)
                return true;
        }
        return false;
    }
};
// Count broad rows rather than requiring continuous coverage at the frame edges.
// A brief full-height detection can survive gaps in the next few masks.
inline bool croppedTorso(const Prediction &r, bool continuing = false)
{
    const auto [mw, mh, area] = r.size;
    int rows = 0, upper = 0, lower = 0, pixels = 0;
    for (int y = 0; y < mh; ++y)
    {
        int width = 0;
        for (int x = 0; x < mw; x++)
            width += r.mask[y * mw + x] > .5f;
        pixels += width;
        if (width < mw / 12)
            continue;
        ++rows;
        upper += y < mh / 3;
        lower += y >= 2 * mh / 3;
    }
    if (lower < 8 || pixels < area / 5)
        return false;
    return (upper >= 8 && rows >= mh / 2) || (continuing && rows >= mh / 3);
}
inline bool supportedFace(const Prediction &r)
{
    const auto [mw, mh, area] = r.size;
    auto f = r.face;
    if (f.width * f.height < .0025f)
        return false;
    int support = 0;
    for (int i = -3; i <= 3; ++i)
        for (int j = -3; j <= 3; ++j)
        {
            int x = int((f.x + i * f.width * .13f) * mw), y = int((f.y + j * f.height * .13f) * mh);
            if (x >= 0 && y >= 0 && x < mw && y < mh && r.mask[y * mw + x] > .45f)
                ++support;
        }
    return support >= 27;
}
// Keep the main connected silhouette and a narrow soft margin around it.
// A small, detached poster must not survive as an independent sharp island.
struct SilhouetteFilter
{
    std::vector<unsigned> labels, queue;
    void filter(Prediction &p, const Palms &palms = {})
    {
        const auto [mw, mh, area] = p.size;
        labels.assign(area, 0);
        unsigned best = 0, size = 0;
        const int anchor = p.face.width ? std::clamp(int(p.face.y * mh), 0, mh - 1) * mw +
                                              std::clamp(int(p.face.x * mw), 0, mw - 1)
                                        : -1;
        bool anchored = false;
        for (int start = 0; start < area; ++start)
        {
            if (labels[start] || p.mask[start] < .40f)
                continue;
            unsigned label = start + 1;
            queue.clear();
            auto add = [&](int i) {
                if (!labels[i] && p.mask[i] >= .40f)
                {
                    labels[i] = label;
                    queue.push_back(i);
                }
            };
            add(start);
            for (size_t j = 0; j < queue.size(); ++j)
            {
                int i = queue[j];
                if (i % mw)
                    add(i - 1);
                if (i % mw != mw - 1)
                    add(i + 1);
                if (i >= mw)
                    add(i - mw);
                if (i + mw < area)
                    add(i + mw);
            }
            bool containsFace = anchor >= 0 && labels[anchor] == label && queue.size() >= area / 100;
            if (containsFace || (!anchored && queue.size() > size))
            {
                anchored = containsFace;
                best = label;
                size = unsigned(queue.size());
            }
        }
        // Preserve detached RVM components only around a detected hand.
        // Never promote a whole poster just because it touches a finger.
        if (size < area / 100)
        {
            if (!palms[0].radius)
            {
                std::fill(p.mask.begin(), p.mask.end(), 0.f);
                return;
            }
            best = area + 1; // No main component. Keep only validated hand regions.
        }
        for (auto hand : palms)
        {
            if (!hand.radius) continue;
            float scale = mw / 192.f;
            int cx = int(hand.x * scale), cy = int(hand.y * scale);
            int radius = int(hand.radius * scale * 2.6f);
            for (int y = std::max(0, cy - radius); y <= std::min(mh - 1, cy + radius); ++y)
                for (int x = std::max(0, cx - radius); x <= std::min(mw - 1, cx + radius); ++x)
                {
                    int i = y * mw + x;
                    if (p.mask[i] < .16f || (x - cx) * (x - cx) + (y - cy) * (y - cy) > radius * radius) continue;
                    labels[i] = best;
                    p.mask[i] = std::min(1.f, p.mask[i] * 1.35f);
                }
        }
        // Extend only into the original feathered edge, without expanding opacity.
        for (int i = 0; i < area; i++)
        {
            if (labels[i] == best || p.mask[i] <= .16f)
                continue;
            bool nearMain = false;
            int x = i % mw, y = i / mw;
            for (int j = std::max(y - 3, 0); j <= std::min(y + 3, mh - 1) && !nearMain; j++)
                for (int k = std::max(x - 3, 0); k <= std::min(x + 3, mw - 1); k++)
                    if (labels[j * mw + k] == best)
                    {
                        nearMain = true;
                        break;
                    }
            if (!nearMain)
                p.mask[i] = 0;
        }
    }
};
} // namespace kiyo
