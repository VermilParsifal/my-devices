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
constexpr int mw = 256, mh = 144, area = mw * mh;
struct Prediction
{
    std::array<float, area> mask{};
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
        // The pinned PyTorch graph uses opset 14 without IR 10 features.
        // The Windows 11 ORT 1.17 reader understands IR through version 9.
        std::vector<BYTE> model(p, p + size);
        if (id == 201 && model[0] == 8 && model[1] == 10)
            model[1] = 9;
        check(api->CreateSessionFromArray(env, model.data(), size, opt, &session));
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
    void init()
    {
        dll = LoadLibraryExW(L"onnxruntime.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        auto base =
            dll ? reinterpret_cast<decltype(&OrtGetApiBase)>(GetProcAddress(dll, "OrtGetApiBase"))
                : nullptr;
        if (!base || !(api = base()->GetApi(ORT_API_VERSION)))
            throw std::runtime_error("Windows ONNX Runtime 1.17 required");
        check(api->CreateEnv(ORT_LOGGING_LEVEL_ERROR, "VirtualKiyo", &env));
        check(api->DisableTelemetryEvents(env));
        check(api->CreateSessionOptions(&opt));
        check(api->SetIntraOpNumThreads(opt, 1));
        check(api->SetInterOpNumThreads(opt, 1));
        check(api->CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault, &memory));
    }
    ~Models()
    {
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
    bool hasPalm(const BYTE *p, int w, int h)
    {
        load(hands, 204);
        constexpr int side = 192, rows = 108, plane = side * rows;
        prepare(p, w, h, side, rows, false);
        padded.assign(side * side * 3, 0);
        for (int i = 0; i < plane; i++)
            for (int c = 0; c < 3; c++)
                padded[((side - rows) / 2 * side + i) * 3 + c] = rgb[c * plane + i];
        rgb.swap(padded);
        const char *name = "Identity_1";
        OrtValue *scores = nullptr;
        try
        {
            run(hands, side, side, "input_1", &name, 1, &scores, true);
            auto values = data(scores, 2016);
            bool found = *std::max_element(values, values + 2016) > 1.f; // sigmoid > 0.73
            api->ReleaseValue(scores);
            return found;
        }
        catch (...)
        {
            if (scores)
                api->ReleaseValue(scores);
            throw;
        }
    }
    void predict(const BYTE *p, int w, int h, bool mask, bool face, Prediction &out)
    {
        OrtValue *v[2]{};
        try
        {
            if (mask)
            {
                load(segment, 201);
                prepare(p, w, h, mw, mh, false);
                const char *names[] = {"alphas"};
                run(segment, mw, mh, "pixel_values", names, 1, v);
                auto alpha = data(v[0], area);
                std::copy_n(alpha, area, out.mask.begin());
                api->ReleaseValue(v[0]);
                v[0] = nullptr;
            }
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
