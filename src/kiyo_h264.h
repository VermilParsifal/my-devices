#pragma once
#include <mfapi.h>
#include <mferror.h>
#include <mftransform.h>
#include <wmcodecdsp.h>
#include <codecapi.h>
#include <mutex>

static void yuv_pixel(BYTE *&out, int l, int u, int v)
{
    auto clip = [](int value) { return BYTE(std::clamp((value + 128) >> 8, 0, 255)); };
    *out++ = clip(l + 409 * v);
    *out++ = clip(l - 100 * u - 208 * v);
    *out++ = clip(l + 516 * u);
    *out++ = 255;
}

// DirectShow cannot always connect H.264 to RGB32. Decode every access unit
// with the system MFT and keep only the latest decoded NV12 sample.
class H264Preview
{
    bool started = false;
    int w = 0, h = 0, stride = 0, rows = 0;
    int latestStride = 0, latestRows = 0;
    LONGLONG duration = 0;
    ComPtr<IMFTransform> decoder;
    std::mutex lock;
    ComPtr<IMFSample> latest;

    HRESULT select_output()
    {
        for (DWORD i = 0;; ++i)
        {
            ComPtr<IMFMediaType> type;
            CHECK(decoder->GetOutputAvailableType(0, i, &type));
            GUID subtype{};
            CHECK(type->GetGUID(MF_MT_SUBTYPE, &subtype));
            if (subtype != MFVideoFormat_NV12)
                continue;
            UINT32 width = 0, height = 0;
            CHECK(MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &width, &height));
            if (width < w || height < h || width > w + 64 || height > h + 64)
                return MF_E_INVALIDMEDIATYPE;
            stride = MFGetAttributeUINT32(type.Get(), MF_MT_DEFAULT_STRIDE, width);
            rows = height;
            if (stride < w || stride > 8192)
                return MF_E_INVALIDMEDIATYPE;
            return decoder->SetOutputType(0, type.Get(), 0);
        }
    }

    HRESULT receive()
    {
        bool produced = false;
        for (int attempt = 0; attempt < 16; ++attempt)
        {
            MFT_OUTPUT_STREAM_INFO info{};
            CHECK(decoder->GetOutputStreamInfo(0, &info));
            ComPtr<IMFSample> result;
            MFT_OUTPUT_DATA_BUFFER out{};
            if (!(info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES))
            {
                ComPtr<IMFMediaBuffer> buffer;
                CHECK(MFCreateSample(&result));
                CHECK(MFCreateMemoryBuffer(info.cbSize, &buffer));
                CHECK(result->AddBuffer(buffer.Get()));
                out.pSample = result.Get();
            }
            DWORD flags = 0;
            HRESULT hr = decoder->ProcessOutput(0, 1, &out, &flags);
            if (out.pEvents)
                out.pEvents->Release();
            if (!result)
                result.Attach(out.pSample);
            if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT)
                return produced ? S_OK : S_FALSE;
            if (hr == MF_E_TRANSFORM_STREAM_CHANGE)
            {
                CHECK(select_output());
                continue;
            }
            CHECK(hr);
            if (!result)
                return E_FAIL;
            std::lock_guard<std::mutex> guard(lock);
            latest = result;
            latestStride = stride;
            latestRows = rows;
            ++decoded;
            produced = true;
        }
        return E_FAIL;
    }

  public:
    std::atomic<ULONGLONG> decoded{0};

    ~H264Preview()
    {
        latest.Reset();
        decoder.Reset();
        if (started)
            MFShutdown();
    }

    HRESULT start(const Mode &mode)
    {
        CHECK(MFStartup(MF_VERSION, MFSTARTUP_LITE));
        started = true;
        w = mode.width;
        h = mode.height;
        duration = mode.interval;
        CHECK(CoCreateInstance(CLSID_CMSH264DecoderMFT, nullptr, CLSCTX_INPROC_SERVER,
                               IID_PPV_ARGS(&decoder)));
        ComPtr<ICodecAPI> codec;
        if (SUCCEEDED(decoder.As(&codec)))
        {
            VARIANT value{};
            value.vt = VT_BOOL;
            value.boolVal = VARIANT_TRUE;
            codec->SetValue(&CODECAPI_AVLowLatencyMode, &value);
        }
        ComPtr<IMFMediaType> type;
        CHECK(MFCreateMediaType(&type));
        CHECK(type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
        CHECK(type->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_H264));
        CHECK(MFSetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, w, h));
        CHECK(MFSetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, 10000000, DWORD(duration)));
        CHECK(type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive));
        CHECK(decoder->SetInputType(0, type.Get(), 0));
        CHECK(select_output());
        CHECK(decoder->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0));
        return decoder->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
    }

    HRESULT feed(double time, IMediaSample *sample)
    {
        BYTE *src = nullptr, *dst = nullptr;
        long size = sample->GetActualDataLength();
        if (size <= 0)
            return S_FALSE;
        CHECK(sample->GetPointer(&src));
        ComPtr<IMFSample> input;
        ComPtr<IMFMediaBuffer> data;
        CHECK(MFCreateSample(&input));
        CHECK(MFCreateMemoryBuffer(size, &data));
        CHECK(data->Lock(&dst, nullptr, nullptr));
        memcpy(dst, src, size);
        CHECK(data->Unlock());
        CHECK(data->SetCurrentLength(size));
        CHECK(input->AddBuffer(data.Get()));
        CHECK(input->SetSampleTime(LONGLONG(time * 10000000)));
        CHECK(input->SetSampleDuration(duration));
        CHECK(decoder->ProcessInput(0, input.Get(), 0));
        return receive();
    }

    HRESULT render(BYTE *out, int width, int height)
    {
        ComPtr<IMFSample> frame;
        int pitch, lines;
        {
            std::lock_guard<std::mutex> guard(lock);
            frame = latest;
            pitch = latestStride;
            lines = latestRows;
        }
        if (!frame)
            return S_FALSE;
        ComPtr<IMFMediaBuffer> data;
        CHECK(frame->ConvertToContiguousBuffer(&data));
        BYTE *src = nullptr;
        DWORD size = 0;
        CHECK(data->Lock(&src, nullptr, &size));
        if (size != DWORD(pitch * lines * 3 / 2))
        {
            data->Unlock();
            return MF_E_INVALIDMEDIATYPE;
        }
        for (int y = 0; y < height; ++y)
        {
            int row = y * h / height;
            for (int x = 0; x < width; ++x)
            {
                int col = x * w / width;
                int uv = pitch * lines + (row / 2) * pitch + (col & ~1);
                int l = 298 * (src[row * pitch + col] - 16);
                int u = src[uv] - 128, v = src[uv + 1] - 128;
                yuv_pixel(out, l, u, v);
            }
        }
        return data->Unlock();
    }
};
