#pragma once
#include "onnxruntime_c_api.h"
#include <algorithm>
#include <array>
#include <cmath>
#include <memory>
#include <stdexcept>
#include <vector>

extern "C" IMAGE_DOS_HEADER __ImageBase;

namespace kiyo
{
struct FaceBox
{
    float x = .5f, y = .4f, width = 0, height = 0;
};
struct Palm
{
    float x = 0, y = 0, radius = 0; // in 192 x 108 content coordinates
};
using Palms = std::array<Palm, 2>;
struct MaskSize
{
    int mw, mh, area;
};
struct Prediction
{
    MaskSize size;
    std::vector<float> mask;
    Prediction(int width = 384) : size{width, width * 9 / 16, width * width * 9 / 16}, mask(size.area) {}
    FaceBox face;
    bool shoulders = false;
    bool partial = false, palm = false, palmLoaded = false;
    DWORD jobs = 0, micros = 0, maskPixels = 0, removedPixels = 0;
    ULONGLONG tick = 0, faceTick = 0;
};

class Models
{
    HMODULE dll = nullptr;
    const OrtApi *api = nullptr;
    OrtEnv *env = nullptr;
    OrtSessionOptions *opt = nullptr;
    OrtMemoryInfo *memory = nullptr;
    OrtSession *segment = nullptr, *detect = nullptr;
    OrtSession *hands = nullptr;
    std::vector<float> padded;
    std::vector<float> rgb;
    void check(OrtStatus *e)
    {
        if (!e)
            return;
        std::runtime_error err(api->GetErrorMessage(e));
        api->ReleaseStatus(e);
        throw err;
    }
    void load(OrtSession *&session, int id)
    {
        if (session)
            return;
        auto mod = reinterpret_cast<HMODULE>(&__ImageBase);
        auto res = FindResourceW(mod, MAKEINTRESOURCEW(id), MAKEINTRESOURCEW(10));
        if (!res)
            throw std::runtime_error("Missing model");
        auto p = static_cast<const BYTE *>(LockResource(LoadResource(mod, res)));
        auto size = SizeofResource(mod, res);
        if (!p || size < 16)
            throw std::runtime_error("Empty model");
        check(api->SetIntraOpNumThreads(opt, id == 201 ? threads : 1));
        check(api->CreateSessionFromArray(env, p, size, opt, &session));
    }
    int threads = 2;
    OrtValue *history[4]{};
    void matting(const BYTE *p, int w, int h, Prediction &out)
    {
        load(segment, 201);
        const auto [mw, mh, area] = out.size;
        prepare(p, w, h, mw, mh, false);
        const int64_t shape[] = {1, 3, mh, mw}, empty[] = {1, 1, 1, 1};
        const char *names[] = {"src", "r1i", "r2i", "r3i", "r4i", "downsample_ratio"};
        const char *outputs[] = {"pha", "r1o", "r2o", "r3o", "r4o"};
        float zero = 0, ratio = 1;
        OrtValue *src = nullptr, *down = nullptr, *initial = nullptr, *values[5]{};
        auto release = [&] {
            for (auto x : {src, down, initial})
                if (x) api->ReleaseValue(x);
            for (auto x : values)
                if (x) api->ReleaseValue(x);
        };
        auto tensor = [&](float *ptr, size_t n, const int64_t *dims, size_t rank, OrtValue **value) {
            check(api->CreateTensorWithDataAsOrtValue(memory, ptr, n * sizeof(float), dims, rank,
                                                       ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT, value));
        };
        try
        {
            tensor(rgb.data(), rgb.size(), shape, 4, &src);
            tensor(&ratio, 1, empty, 1, &down);
            tensor(&zero, 1, empty, 4, &initial);
            const OrtValue *args[] = {src, initial, initial, initial, initial, down};
            for (int i = 0; i < 4; ++i)
                if (history[i]) args[i + 1] = history[i];
            check(api->Run(segment, nullptr, names, args, 6, outputs, 5, values));
            std::copy_n(data(values[0], area), area, out.mask.begin());
            // Retain the recurrent tensors for the next frame in this session only.
            for (int i = 0; i < 4; ++i)
                std::swap(history[i], values[i + 1]);
        }
        catch (...)
        {
            release();
            throw;
        }
        release();
    }
    void run(OrtSession *s, int w, int h, const char *input, const char **names, size_t count,
             OrtValue **outputs, bool channelsLast = false)
    {
        int64_t shape[] = {1, 3, h, w};
        if (channelsLast)
        {
            shape[1] = h;
            shape[2] = w;
            shape[3] = 3;
        }
        OrtValue *tensor = nullptr;
        check(api->CreateTensorWithDataAsOrtValue(memory, rgb.data(), rgb.size() * sizeof(float), shape,
                                                  4, ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT, &tensor));
        const OrtValue *in[] = {tensor};
        auto status = api->Run(s, nullptr, &input, in, 1, names, count, outputs);
        api->ReleaseValue(tensor);
        check(status);
    }
    float *data(OrtValue *v, size_t expected)
    {
        OrtTensorTypeAndShapeInfo *shape = nullptr;
        check(api->GetTensorTypeAndShape(v, &shape));
        size_t n = 0;
        auto status = api->GetTensorShapeElementCount(shape, &n);
        api->ReleaseTensorTypeAndShapeInfo(shape);
        check(status);
        if (n != expected)
            throw std::runtime_error("Unexpected model shape");
        void *ptr = nullptr;
        check(api->GetTensorMutableData(v, &ptr));
        return static_cast<float *>(ptr);
    }
    void prepare(const BYTE *p, int w, int h, int dw, int dh, bool face)
    {
        int stride = dw * dh;
        rgb.resize(stride * 3);
        for (int j = 0; j < dh; ++j)
        {
            int y = (2 * j + 1) * h / (2 * dh);
            for (int i = 0; i < dw; ++i)
            {
                int x = (2 * i + 1) * w / (2 * dw), uv = w * h + (y / 2) * w + (x & ~1);
                int l = 298 * (p[y * w + x] - 16) + 128, u = p[uv] - 128, v = p[uv + 1] - 128;
                int k = j * dw + i;
                for (int c : {l + 409 * v, l - 100 * u - 208 * v, l + 516 * u})
                {
                    float val = float(std::clamp(c >> 8, 0, 255));
                    rgb[k] = face ? (val - 127) / 128 : val / 255;
                    k += stride;
                }
            }
        }
    }

  public:
    void init(int maskThreads = 2)
    {
        threads = maskThreads;
        dll = LoadLibraryExW(L"onnxruntime.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        auto base =
            dll ? reinterpret_cast<decltype(&OrtGetApiBase)>(GetProcAddress(dll, "OrtGetApiBase"))
                : nullptr;
        if (!base || !(api = base()->GetApi(ORT_API_VERSION)))
            throw std::runtime_error("Windows ONNX Runtime 1.17 required");
        check(api->CreateEnv(ORT_LOGGING_LEVEL_ERROR, "VirtualKiyo", &env));
        check(api->DisableTelemetryEvents(env));
        check(api->CreateSessionOptions(&opt));
        check(api->AddSessionConfigEntry(opt, "session.intra_op.allow_spinning", "0"));
        check(api->SetInterOpNumThreads(opt, 1));
        check(api->CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault, &memory));
    }
    ~Models()
    {
        for (auto x : history)
            if (x) api->ReleaseValue(x);
        if (hands)
            api->ReleaseSession(hands);
        if (detect)
            api->ReleaseSession(detect);
        if (segment)
            api->ReleaseSession(segment);
        if (opt)
            api->ReleaseSessionOptions(opt);
        if (memory)
            api->ReleaseMemoryInfo(memory);
        if (env)
            api->ReleaseEnv(env);
        if (dll)
            FreeLibrary(dll);
    }
    // Palm detector uses a square NHWC tensor. All Kiyo outputs are 16:9.
    bool hasPalm(const BYTE *p, int w, int h, Palms *locations = nullptr)
    {
        load(hands, 204);
        constexpr int side = 192, rows = 108, plane = side * rows;
        prepare(p, w, h, side, rows, false);
        padded.assign(side * side * 3, 0);
        for (int i = 0; i < plane; i++)
            for (int c = 0; c < 3; c++)
                padded[((side - rows) / 2 * side + i) * 3 + c] = rgb[c * plane + i];
        rgb.swap(padded);
        const char *names[] = {"Identity_1", "Identity"};
        OrtValue *output[2]{};
        try
        {
            run(hands, side, side, "input_1", names, 2, output, true);
            auto scores = data(output[0], 2016);
            bool found = *std::max_element(scores, scores + 2016) > 1.f;
            if (locations)
            {
                *locations = {};
                auto boxes = data(output[1], 2016 * 18);
                // Two anchors per 8px cell, then six per 16px cell.
                for (auto &palm : *locations)
                {
                    float best = 1.f;
                    for (int i = 0; i < 2016; ++i)
                    {
                        if (!(scores[i] > best)) continue;
                        int step = i < 1152 ? 8 : 16;
                        int cell = i < 1152 ? i / 2 : (i - 1152) / 6;
                        auto b = boxes + 18 * i;
                        float x = (cell % (side / step) + .5f) * step + b[0];
                        float y = (cell / (side / step) + .5f) * step + b[1] - (side - rows) / 2;
                        float r = .5f * std::max(b[2], b[3]);
                        if (!(x >= 0 && x < side && y >= 0 && y < rows && r >= 2 && r <= 45)) continue;
                        auto first = (*locations)[0];
                        if (&palm != &(*locations)[0] && std::hypot(x - first.x, y - first.y) < r + first.radius)
                            continue;
                        palm = {x, y, r};
                        best = scores[i];
                    }
                }
            }
            for (auto v : output) api->ReleaseValue(v);
            return found;
        }
        catch (...)
        {
            for (auto v : output) if (v) api->ReleaseValue(v);
            throw;
        }
    }
    void predict(const BYTE *p, int w, int h, bool mask, bool face, Prediction &out)
    {
        OrtValue *v[2]{};
        try
        {
            if (mask)
                matting(p, w, h, out);
            if (face)
            {
                load(detect, 202);
                prepare(p, w, h, 320, 240, true);
                const char *names[] = {"scores", "boxes"};
                run(detect, 320, 240, "input", names, 2, v);
                auto score = data(v[0], 4420 * 2), box = data(v[1], 4420 * 4);
                float best = 0;
                out.face = {};
                for (int i = 0; i < 4420; ++i, box += 4)
                {
                    if (score[2 * i + 1] < .72f)
                        continue;
                    float x0 = std::clamp(box[0], 0.f, 1.f), x1 = std::clamp(box[2], 0.f, 1.f);
                    float y0 = std::clamp(box[1], 0.f, 1.f), y1 = std::clamp(box[3], 0.f, 1.f);
                    float rank = score[2 * i + 1] * (x1 - x0) * (y1 - y0);
                    if (rank > best && x1 > x0 && y1 > y0)
                    {
                        best = rank;
                        out.face = {(x0 + x1) / 2, (y0 + y1) / 2, x1 - x0, y1 - y0};
                    }
                }
                api->ReleaseValue(v[0]);
                api->ReleaseValue(v[1]);
            }
        }
        catch (...)
        {
            for (auto t : v)
                if (t)
                    api->ReleaseValue(t);
            throw;
        }
    }
};
} // namespace kiyo
