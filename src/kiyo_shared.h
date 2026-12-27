#pragma once
#include "../camera/common.h"

// Read-only Frame Server client. Keep the most recent full-size NV12 sample
// and downsample only when the UI requests a frame.
struct SharedPreview final : RuntimeClass<RuntimeClassFlags<ClassicCom>, IMFSourceReaderCallback>
{
    std::mutex mutex;
    ComPtr<IMFMediaSource> source;
    ComPtr<IMFSourceReader> reader;
    ComPtr<IMFSample> latest;
    UINT64 count = 0, tick = 0;
    HRESULT error = S_OK;
    Mode mode{};
    // Only the preview worker reads these resampling coordinates.
    int sourceWidth = 0;
    std::vector<int> columns;
    std::unique_ptr<kiyo::Compare> local;
    HRESULT open()
    {
        local = std::make_unique<kiyo::Compare>();
        if (!local->init(L"LocalPreview"))
            return E_ACCESSDENIED;
        ComPtr<IMFActivate> a;
        std::wstring link;
        TRY(findCamera(false, &a, link));
        TRY(a->SetUINT32(MF_DEVSOURCE_ATTRIBUTE_FRAMESERVER_SHARE_MODE, 1));
        TRY(a->ActivateObject(IID_PPV_ARGS(&source)));
        ComPtr<IMFAttributes> attr;
        TRY(MFCreateAttributes(&attr, 1));
        TRY(attr->SetUnknown(MF_SOURCE_READER_ASYNC_CALLBACK, this));
        TRY(MFCreateSourceReaderFromMediaSource(source.Get(), attr.Get(), &reader));
        return reader->ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, nullptr, nullptr, nullptr,
                                  nullptr);
    }
    void stop()
    {
        ComPtr<IMFSourceReader> old;
        {
            std::lock_guard guard(mutex);
            reader.Swap(old);
            latest.Reset();
        }
        local.reset();
        if (old)
            old->Flush(MF_SOURCE_READER_ALL_STREAMS);
        if (source)
            source->Shutdown();
    }
    HRESULT read(HRESULT status, DWORD flags, IMFSample *frame)
    {
        TRY(status);
        if (flags & (MF_SOURCE_READERF_ERROR | MF_SOURCE_READERF_ENDOFSTREAM))
            return MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED;
        if (frame)
        {
            if (!count || (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED))
            {
                ComPtr<IMFMediaType> type;
                TRY(reader->GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM, &type));
                GUID g{};
                UINT32 w, h, f, d;
                TRY(type->GetGUID(MF_MT_SUBTYPE, &g));
                TRY(MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &w, &h));
                TRY(MFGetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, &f, &d));
                if (g != MFVideoFormat_NV12 || !f || !d || !w || !h || w > 4096 || h > 2160 || (w & 1) ||
                    (h & 1))
                    return MF_E_INVALIDMEDIATYPE;
                mode = {-1, int(w), int(h), g.Data1, 10000000LL * d / f};
            }
            latest = frame;
            tick = GetTickCount64();
            ++count;
        }
        return reader->ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, nullptr, nullptr, nullptr,
                                  nullptr);
    }
    STDMETHODIMP OnReadSample(HRESULT hr, DWORD, DWORD flags, LONGLONG, IMFSample *sample) override
    {
        std::lock_guard guard(mutex);
        if (reader)
            error = read(hr, flags, sample);
        return S_OK;
    }
    STDMETHODIMP OnFlush(DWORD) override
    {
        return S_OK;
    }
    STDMETHODIMP OnEvent(DWORD, IMFMediaEvent *) override
    {
        return S_OK;
    }
    HRESULT frame(BYTE *dst, int w, int h)
    {
        ComPtr<IMFSample> sample;
        Mode m;
        {
            std::lock_guard guard(mutex);
            sample = latest;
            m = mode;
        }
        if (!sample)
            return S_FALSE;
        if (w <= 0 || h <= 0 || w > 4096 || h > 2160)
            return E_INVALIDARG;
        // Never show the public cover in the local preview. The private
        // surface is fed only while the public outputs are masked.
        if (local && w == 800 && h == 450)
        {
            if (kiyo_compare_read(local.get(), dst))
                return S_OK;
            if (local->view->busy || kiyo::covered())
                return S_FALSE;
        }
        if (sourceWidth != m.width || columns.size() != size_t(w))
        {
            columns.resize(w);
            for (int x = 0; x < w; ++x)
                columns[x] = x * m.width / w;
            sourceWidth = m.width;
        }
        ComPtr<IMFMediaBuffer> b;
        TRY(sample->ConvertToContiguousBuffer(&b));
        BYTE *data;
        DWORD bytes;
        TRY(b->Lock(&data, nullptr, &bytes));
        if (bytes != DWORD(m.width * m.height * 3 / 2))
        {
            b->Unlock();
            return MF_E_INVALIDMEDIATYPE;
        }
        for (int y = 0; y < h; ++y)
        {
            const int j = y * m.height / h;
            const BYTE *luma = data + j * m.width;
            const BYTE *chroma = data + (m.height + j / 2) * m.width;
            for (int i : columns)
            {
                const BYTE *uv = chroma + (i & ~1);
                yuv_pixel(dst, 298 * (luma[i] - 16), uv[0] - 128, uv[1] - 128);
            }
        }
        return b->Unlock();
    }
};
