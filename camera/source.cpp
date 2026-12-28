#include "common.h"
#include "effects.h"
#include "compare.h"
#include "cover.h"
#include "ai/process.h"
#include <ks.h>
#include <ksmedia.h>
#include "autofocus.h"
#include <wtsapi32.h>
#include <mutex>
#include <deque>
#include <map>
#include <condition_variable>
#include <thread>
#include <memory>
#include <atomic>

using Classic = RuntimeClassFlags<ClassicCom>;
static std::atomic<long> objects{0};
struct Counted
{
    Counted()
    {
        ++objects;
    }
    ~Counted()
    {
        --objects;
    }
};

static bool unlocked(DWORD console)
{
    if (console == 0xffffffff || console != WTSGetActiveConsoleSessionId())
        return false;
    LPWSTR raw = nullptr;
    DWORD n = 0;
    if (!WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, console,
                                     WTSSessionInfoEx, &raw, &n))
        return false;
    auto info = reinterpret_cast<WTSINFOEXW *>(raw);
    bool ok = n >= sizeof(*info) && info->Level == 1 && info->Data.WTSInfoExLevel1.SessionState == WTSActive &&
              info->Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_UNLOCK;
    WTSFreeMemory(raw);
    return ok;
}

template <class Base> struct Events : Base, Counted
{
    ComPtr<IMFMediaEventQueue> events;
    STDMETHODIMP GetEvent(DWORD f, IMFMediaEvent **e) override
    {
        return events->GetEvent(f, e);
    }
    STDMETHODIMP BeginGetEvent(IMFAsyncCallback *c, IUnknown *s) override
    {
        return events->BeginGetEvent(c, s);
    }
    STDMETHODIMP EndGetEvent(IMFAsyncResult *r, IMFMediaEvent **e) override
    {
        return events->EndGetEvent(r, e);
    }
    STDMETHODIMP QueueEvent(MediaEventType t, REFGUID g, HRESULT hr, const PROPVARIANT *v) override
    {
        return events->QueueEventParamVar(t, g, hr, v);
    }
    HRESULT send(MediaEventType t, HRESULT hr = S_OK)
    {
        return QueueEvent(t, GUID_NULL, hr, nullptr);
    }
};

// The reader runs on MF work queues. Never wait for a consumer to release a frame.
struct Pump final : RuntimeClass<Classic, IUnknown>, Counted
{
    std::mutex mutex;
    ComPtr<IMFSourceReader> reader;
    // Each virtual output has independent tokens and backpressure.
    std::map<IMFMediaEventQueue *, std::deque<ComPtr<IUnknown>>> queues;
    HRESULT attach(IMFMediaEventQueue *q, IMFMediaType *type)
    {
        UINT32 w, h, f, d;
        TRY(MFGetAttributeSize(type, MF_MT_FRAME_SIZE, &w, &h));
        TRY(MFGetAttributeRatio(type, MF_MT_FRAME_RATE, &f, &d));
        std::lock_guard guard(mutex);
        if (FAILED(failure))
            return failure;
        if (!f || w != width || h != height || 10000000LL * d / f != duration)
            return MF_E_INVALIDMEDIATYPE;
        queues[q].clear();
        return S_OK;
    }
    bool detach(IMFMediaEventQueue *q)
    {
        std::lock_guard guard(mutex);
        queues.erase(q);
        return queues.empty();
    }
    ComPtr<IMFSample> slots[3];
    unsigned next = 0;
    LONGLONG duration = 0;
    ULONGLONG lastFrame = 0;
    ComPtr<IMFMediaSource> input;
    ComPtr<IMFAttributes> spec;
    // An old reader may finish a callback after Stop. Identify the specific
    // session so no late samples can replace a still or a new live frame.
    struct Session final : RuntimeClass<Classic, IMFSourceReaderCallback>, Counted
    {
        ComPtr<Pump> owner;
        STDMETHODIMP OnReadSample(HRESULT hr, DWORD, DWORD flags, LONGLONG, IMFSample *sample) override
        {
            std::lock_guard guard(owner->mutex);
            if (owner->session != this || !owner->reader || owner->closing)
                return S_OK;
            if (SUCCEEDED(owner->captureError))
                owner->captureError = owner->receive(hr, flags, sample);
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
    };
    Session *session = nullptr;
    std::thread controller;
    std::condition_variable wake;
    bool closing = false;
    DWORD console = 0xffffffff;
    bool showStill = false;
    bool suspended = false;
    bool recovering = false;
    void beginStill()
    {
        if (showStill)
            return;
        showStill = true;
        due = MFGetSystemTime();
        nextStillCheck = 0;
        schedule(1);
    }
    PTP_TIMER clock = nullptr;
    LONGLONG due = 0;
    ULONGLONG nextStillCheck = 0;
    UINT32 rate = 0, denominator = 0;

    // This clock runs independently of USB Stop/Start. It remains armed
    // until the first good decoded frame of the next capture session.
    static void CALLBACK tick(PTP_CALLBACK_INSTANCE, void *ctx, PTP_TIMER)
    {
        auto self = static_cast<Pump *>(ctx);
        std::lock_guard guard(self->mutex);
        if (!self->showStill || self->closing || FAILED(self->failure))
            return;
        try
        {
            self->failure = self->sendStill();
        }
        catch (...)
        {
            self->failure = E_OUTOFMEMORY;
        }
        if (FAILED(self->failure))
            return;
        const auto now = MFGetSystemTime();
        self->due += self->duration;
        if (self->due <= now)
            self->due = now + self->duration;
        self->schedule(self->due - now);
    }
    void schedule(LONGLONG delay)
    {
        LARGE_INTEGER after;
        after.QuadPart = -std::max<LONGLONG>(1, delay);
        FILETIME at{after.LowPart, DWORD(after.HighPart)};
        SetThreadpoolTimer(clock, &at, 0, 0);
    }
    bool requested() const
    {
        return std::any_of(queues.begin(), queues.end(),
                           [](const auto &q) { return !q.second.empty(); });
    }
    HRESULT sendStill()
    {
        if (!requested())
            return S_OK;
        auto now = GetTickCount64();
        const bool black = suspended || (recovering && !masked);
        if (!black && now >= nextStillCheck)
        {
            // Keep the last cover while the sensor warms up.
            if (kiyo::covered() || still.pixels.empty())
                still.refresh(width, height, true);
            compare.refresh();
            nextStillCheck = now + 100;
        }
        const DWORD size = width * height * 3 / 2;
        if (!black && still.pixels.size() != size)
            return E_UNEXPECTED;
        ComPtr<IMFMediaBuffer> data;
        TRY(MFCreateMemoryBuffer(size, &data));
        BYTE *pixels = nullptr;
        TRY(data->Lock(&pixels, nullptr, nullptr));
        if (black)
        {
            // Limited-range NV12 black, independent of the user's selected image.
            memset(pixels, 16, width * height);
            memset(pixels + width * height, 128, size - width * height);
        }
        else
            memcpy(pixels, still.pixels.data(), size);
        TRY(data->Unlock());
        TRY(data->SetCurrentLength(size));

        return deliver(data.Get());
    }
    void releaseReader(std::unique_lock<std::mutex> &lock)
    {
        autofocus.close();
        session = nullptr;
        ComPtr<IMFSourceReader> old;
        old.Swap(reader);
        for (auto &slot : slots)
            slot.Reset();
        processor = {};
        ai.reset();
        nextCheck = 0;
        // The reader can call back during teardown.
        lock.unlock();
        if (old)
        {
            old->Flush(MF_SOURCE_READER_ALL_STREAMS);
            old.Reset();
        }
        if (input)
        {
            input->Shutdown();
            input.Reset();
        }
        lock.lock();
    }
    void run()
    {
        auto init = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
        std::unique_lock lock(mutex);
        ULONGLONG retryAt = 0;
        while (!closing)
        {
            if (FAILED(failure))
            {
                for (auto &[q, tokens] : queues)
                {
                    q->QueueEventParamVar(MEError, GUID_NULL, failure, nullptr);
                    tokens.clear();
                }
                break;
            }
            // Keep the virtual clocks and outstanding tokens alive across Win+L
            // and temporary USB loss. Only the original console may resume.
            suspended = !unlocked(console);
            if (reader && GetTickCount64() - lastFrame > 5000)
                captureError = HRESULT_FROM_WIN32(ERROR_TIMEOUT);
            if (suspended || FAILED(captureError))
            {
                recovering = true;
                beginStill();
                if (reader || input)
                    releaseReader(lock);
                retryAt = suspended ? 0 : GetTickCount64() + 1000;
                captureError = S_OK;
                if (suspended)
                {
                    wake.wait_for(lock, std::chrono::milliseconds(100), [&] { return closing; });
                    continue;
                }
            }
            masked = kiyo::covered();
            bool local = false;
            try
            {
                if (masked)
                    local = preview.privatePreview();
            }
            catch (...)
            {
                failure = E_OUTOFMEMORY;
                continue;
            }
            if (masked)
            {
                beginStill();
                if (!local && reader)
                    releaseReader(lock);
            }
            if ((!masked || local) && !reader && GetTickCount64() >= retryAt)
            {
                lock.unlock();
                HRESULT hr = openReader();
                lock.lock();
                if (FAILED(hr))
                    captureError = hr;
            }
            wake.wait_for(lock, std::chrono::milliseconds(60), [&] { return closing; });
        }
        releaseReader(lock);
        lock.unlock();
        if (SUCCEEDED(init))
            CoUninitialize();
    }
    UINT32 width = 0, height = 0;
    DWORD effects = 0;
    kiyo::AutoFocus autofocus;
    kiyo::Processor processor;
    std::unique_ptr<kiyo::AiProcessor> ai;
    kiyo::Still still;
    kiyo::Publisher compare, preview;
    bool masked = false;
    ULONGLONG nextCheck = 0;
    HRESULT failure = S_OK, captureError = S_OK;
    HRESULT start(IMFAttributes *physical, IMFMediaType *desired, IMFMediaEventQueue *queue)
    {
        console = WTSGetActiveConsoleSessionId();
        if (!unlocked(console))
            return E_ACCESSDENIED;
        UINT32 w, h, f, d;
        TRY(MFGetAttributeSize(desired, MF_MT_FRAME_SIZE, &w, &h));
        TRY(MFGetAttributeRatio(desired, MF_MT_FRAME_RATE, &f, &d));
        width = w;
        height = h;
        duration = 10000000LL * d / f;
        spec = physical;
        queues[queue];
        rate = f;
        denominator = d;
        clock = CreateThreadpoolTimer(tick, this, nullptr);
        if (!clock)
            return HRESULT_FROM_WIN32(GetLastError());
        try
        {
            controller = std::thread([this] { run(); });
        }
        catch (...)
        {
            return E_OUTOFMEMORY;
        }
        return S_OK;
    }
    HRESULT openReader()
    {
        auto w = width, h = height, f = rate, d = denominator;
        // A stopped reader can retain the media source event subscription.
        // Each capture session owns a fresh physical source.
        TRY(MFCreateDeviceSource(spec.Get(), &input));
        auto callback = Make<Session>();
        if (!callback)
            return E_OUTOFMEMORY;
        callback->owner = this;
        ComPtr<IMFAttributes> attr;
        TRY(MFCreateAttributes(&attr, 3));
        TRY(attr->SetUnknown(MF_SOURCE_READER_ASYNC_CALLBACK, callback.Get()));
        TRY(attr->SetUINT32(MF_SOURCE_READER_DISCONNECT_MEDIASOURCE_ON_SHUTDOWN, TRUE));
        TRY(attr->SetUINT32(MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, FALSE));
        ComPtr<IMFSourceReader> r;
        TRY(MFCreateSourceReaderFromMediaSource(input.Get(), attr.Get(), &r));
        constexpr DWORD video = MF_SOURCE_READER_FIRST_VIDEO_STREAM;
        ComPtr<IMFSourceReaderEx> ex;
        TRY(r.As(&ex));
        for (DWORD i = 0;; ++i)
        {
            ComPtr<IMFMediaType> m;
            TRY(r->GetNativeMediaType(video, i, &m));
            GUID g{};
            UINT32 x, y, num, den;
            if (SUCCEEDED(m->GetGUID(MF_MT_SUBTYPE, &g)) && g == MFVideoFormat_MJPG &&
                SUCCEEDED(MFGetAttributeSize(m.Get(), MF_MT_FRAME_SIZE, &x, &y)) && x == w && y == h &&
                SUCCEEDED(MFGetAttributeRatio(m.Get(), MF_MT_FRAME_RATE, &num, &den)) &&
                UINT64(num) * d == UINT64(f) * den)
            {
                DWORD flags = 0;
                TRY(ex->SetNativeMediaType(video, m.Get(), &flags));
                break;
            }
        }
        ComPtr<IMFMediaType> nv;
        TRY(MFCreateMediaType(&nv));
        TRY(nv->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
        TRY(nv->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_NV12));
        TRY(r->SetCurrentMediaType(video, nullptr, nv.Get()));
        std::lock_guard lock(mutex);
        if (closing)
            return S_OK;
        if (!unlocked(console))
            return E_ACCESSDENIED;
        autofocus.arm(input.Get());
        session = callback.Get();
        reader = r;
        lastFrame = GetTickCount64();
        return reader->ReadSample(video, 0, nullptr, nullptr, nullptr, nullptr);
    }
    void stop()
    {
        {
            std::lock_guard lock(mutex);
            closing = true;
        }
        wake.notify_one();
        if (controller.joinable())
            controller.join();
        if (clock)
        {
            SetThreadpoolTimer(clock, nullptr, 0, 0);
            WaitForThreadpoolTimerCallbacks(clock, TRUE);
            CloseThreadpoolTimer(clock);
            clock = nullptr;
        }
        input.Reset();
    }
    HRESULT request(IMFMediaEventQueue *queue, IUnknown *token)
    {
        std::lock_guard guard(mutex);
        if (FAILED(failure))
            return failure;
        if (closing)
            return MF_E_SHUTDOWN;
        auto it = queues.find(queue);
        if (it == queues.end())
            return MF_E_SHUTDOWN;
        auto &requests = it->second;
        if (requests.size() >= 32)
            return MF_E_NOTACCEPTING;
        requests.emplace_back(token);
        return S_OK;
    }
    HRESULT receive(HRESULT hr, DWORD flags, IMFSample *sample)
    {
        TRY(hr);
        if (flags & (MF_SOURCE_READERF_ERROR | MF_SOURCE_READERF_ENDOFSTREAM |
                     MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED))
            return MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED;
        if (sample)
        {
            recovering = false;
            lastFrame = GetTickCount64();
            // Keep at most three decoded samples. A pending request always gets the newest.
            auto &slot = slots[next++ % 3];
            slot = sample;
            if (requested() || masked)
            {
                ComPtr<IMFMediaBuffer> data;
                TRY(slot->ConvertToContiguousBuffer(&data));
                if (lastFrame >= nextCheck)
                {
                    effects = outputSettings() & (mirrorFlag | monoFlag);
                    kiyo::Config setting;
                    if (!kiyo::load(setting))
                        setting = {};
                    processor.configure(setting);
                    kiyo::AiConfig config;
                    if (!setting[kiyo::Bypass] && SUCCEEDED(kiyo::readAi(config)) && config.active())
                    {
                        if (!ai) ai = std::make_unique<kiyo::AiProcessor>();
                        ai->configure(config, width, height);
                    }
                    else ai.reset();
                    compare.refresh();
                    nextCheck = lastFrame + 100;
                }
                if (showStill && !masked)
                {
                    showStill = false;
                    SetThreadpoolTimer(clock, nullptr, 0, 0);
                    still = {};
                }
                const bool focus = autofocus.due(lastFrame);
                if (focus || masked || effects || ai || processor.c.active() || !compare.key.empty())
                {
                    BYTE *pixels = nullptr;
                    DWORD size = 0;
                    TRY(data->Lock(&pixels, nullptr, &size));
                    if (size != width * height * 3 / 2)
                    {
                        data->Unlock();
                        return MF_E_INVALIDMEDIATYPE;
                    }
                    try
                    {
                        if (focus)
                            autofocus.frame(pixels, width, height, lastFrame);
                        compare.send(pixels, width, height);
                        kiyo::NoiseMask guide;
                        if (ai && (ai->c.mode || ai->c.away) && ai->pred.tick &&
                            lastFrame - ai->pred.tick < 250)
                            guide = {ai->pred.mask.data(), ai->pred.size.mw, ai->pred.size.mh};
                        processor.process(pixels, width, height, effects, guide);
                        if (ai) ai->process(pixels, width, height, lastFrame, masked);
                        if (masked)
                            preview.send(pixels, width, height);
                    }
                    catch (...)
                    {
                        data->Unlock();
                        return E_OUTOFMEMORY;
                    }
                    TRY(data->Unlock());
                }
                if (!masked)
                    TRY(deliver(data.Get()));
            }
        }
        return reader->ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, nullptr, nullptr, nullptr,
                                  nullptr);
    }
    HRESULT deliver(IMFMediaBuffer *data)
    {
        const auto timestamp = MFGetSystemTime();
        for (auto &[output, requests] : queues)
        {
            if (requests.empty())
                continue;
            ComPtr<IMFSample> delivery;
            TRY(MFCreateSample(&delivery));
            TRY(delivery->AddBuffer(data));
            TRY(delivery->SetSampleTime(timestamp));
            TRY(delivery->SetSampleDuration(duration));
            if (requests.front())
                TRY(delivery->SetUnknown(MFSampleExtension_Token, requests.front().Get()));
            requests.pop_front();
            HRESULT deliveryHr =
                output->QueueEventParamUnk(MEMediaSample, GUID_NULL, S_OK, delivery.Get());
            if (FAILED(deliveryHr))
                output->QueueEventParamVar(MEError, GUID_NULL, deliveryHr, nullptr);
        }
        return S_OK;
    }
};

// Share the output clock and one optional sensor session across all clients.
struct Capture
{
    ComPtr<IMFPresentationDescriptor> descriptor;
    ComPtr<IMFAttributes> spec;
    std::mutex mutex;
    ComPtr<Pump> pump;
    ~Capture()
    {
        if (pump)
            pump->stop();
    }
    HRESULT attach(IMFMediaEventQueue *q, IMFMediaType *type, ComPtr<Pump> &result)
    {
        std::lock_guard guard(mutex);
        if (pump)
        {
            TRY(pump->attach(q, type));
        }
        else
        {
            auto next = Make<Pump>();
            HRESULT hr = next->start(spec.Get(), type, q);
            if (FAILED(hr))
            {
                next->stop();
                return hr;
            }
            pump = next;
        }
        result = pump;
        return S_OK;
    }
    void detach(IMFMediaEventQueue *q)
    {
        std::lock_guard guard(mutex);
        if (pump && pump->detach(q))
        {
            pump->stop();
            pump.Reset();
        }
    }
};
static std::mutex captureLock;
static std::map<std::wstring, std::weak_ptr<Capture>> cameras;

struct Stream final
    : Events<RuntimeClass<Classic,
                          ChainInterfaces<IMFMediaStream2, IMFMediaStream, IMFMediaEventGenerator>>>
{
    std::mutex mutex;
    ComPtr<IMFMediaSource> owner;
    ComPtr<IMFStreamDescriptor> desc;
    ComPtr<Pump> pump;
    std::shared_ptr<Capture> capture;
    MF_STREAM_STATE state = MF_STREAM_STATE_STOPPED;
    STDMETHODIMP GetMediaSource(IMFMediaSource **p) override
    {
        std::lock_guard guard(mutex);
        return owner ? owner.CopyTo(p) : MF_E_SHUTDOWN;
    }
    STDMETHODIMP GetStreamDescriptor(IMFStreamDescriptor **p) override
    {
        return desc.CopyTo(p);
    }
    STDMETHODIMP GetStreamState(MF_STREAM_STATE *p) override
    {
        std::lock_guard guard(mutex);
        if (!p)
            return E_POINTER;
        *p = state;
        return S_OK;
    }
    STDMETHODIMP SetStreamState(MF_STREAM_STATE s) override
    {
        std::lock_guard guard(mutex);
        state = s;
        return S_OK;
    }
    STDMETHODIMP RequestSample(IUnknown *token) override
    {
        std::lock_guard guard(mutex);
        return pump ? pump->request(events.Get(), token) : MF_E_INVALIDREQUEST;
    }
    HRESULT start(const std::shared_ptr<Capture> &source, IMFMediaType *type)
    {
        std::lock_guard guard(mutex);
        TRY(source->attach(events.Get(), type, pump));
        capture = source;
        state = MF_STREAM_STATE_RUNNING;
        return send(MEStreamStarted);
    }
    void stop(bool shutdown)
    {
        std::lock_guard guard(mutex);
        if (capture)
            capture->detach(events.Get());
        capture.reset();
        pump.Reset();
        state = MF_STREAM_STATE_STOPPED;
        if (shutdown)
        {
            owner.Reset();
            events->Shutdown();
        }
        else
            send(MEStreamStopped);
    }
};

struct Source final
    : Events<RuntimeClass<Classic,
                          ChainInterfaces<IMFMediaSourceEx, IMFMediaSource, IMFMediaEventGenerator>,
                          IMFSampleAllocatorControl, IKsControl>>
{
    std::mutex mutex;
    std::shared_ptr<Capture> physical;
    ComPtr<IMFAttributes> attributes;
    ComPtr<IMFPresentationDescriptor> presentation;
    ComPtr<Stream> stream;
    bool first = true;
    HRESULT init(IMFAttributes *attrs, const std::shared_ptr<Capture> &device)
    {
        physical = device;
        TRY(MFCreateEventQueue(&events));
        TRY(MFCreateAttributes(&attributes, 5));
        TRY(attrs->CopyAllItems(attributes.Get()));
        stream = Make<Stream>();
        TRY(MFCreateEventQueue(&stream->events));
        ComPtr<IMFPresentationDescriptor> pd;
        TRY(device->descriptor->Clone(&pd));
        BOOL selected;
        ComPtr<IMFStreamDescriptor> sd;
        TRY(pd->GetStreamDescriptorByIndex(0, &selected, &sd));
        ComPtr<IMFMediaTypeHandler> handler;
        TRY(sd->GetMediaTypeHandler(&handler));
        DWORD n;
        TRY(handler->GetMediaTypeCount(&n));
        std::vector<ComPtr<IMFMediaType>> types;
        std::vector<IMFMediaType *> raw;
        const auto [height, rate] = formats[outputSettings() & 3];
        {
            for (DWORD i = 0; i < n; i++)
            {
                ComPtr<IMFMediaType> type;
                TRY(handler->GetMediaTypeByIndex(i, &type));
                UINT32 w, h, f, d;
                GUID g{};
                if (FAILED(type->GetGUID(MF_MT_SUBTYPE, &g)) || g != MFVideoFormat_MJPG ||
                    FAILED(MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &w, &h)) || h != height ||
                    w != h * 16 / 9 ||
                    FAILED(MFGetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, &f, &d)) || f != d * rate)
                    continue;
                ComPtr<IMFMediaType> nv;
                TRY(MFCreateMediaType(&nv));
                TRY(nv->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
                TRY(nv->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_NV12));
                TRY(MFSetAttributeSize(nv.Get(), MF_MT_FRAME_SIZE, w, h));
                TRY(MFSetAttributeRatio(nv.Get(), MF_MT_FRAME_RATE, f, d));
                TRY(MFSetAttributeRatio(nv.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1, 1));
                TRY(nv->SetUINT32(MF_MT_DEFAULT_STRIDE, w));
                TRY(nv->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive));
                TRY(nv->SetUINT32(MF_MT_ALL_SAMPLES_INDEPENDENT, 1));
                TRY(nv->SetUINT32(MF_MT_FIXED_SIZE_SAMPLES, 1));
                TRY(nv->SetUINT32(MF_MT_SAMPLE_SIZE, w * h * 3 / 2));
                TRY(nv->SetUINT32(MF_MT_AVG_BITRATE, w * h * 12 * rate));
                types.push_back(nv);
                raw.push_back(nv.Get());
                break;
            }
        }
        if (raw.empty())
            return MF_E_INVALIDMEDIATYPE;
        TRY(MFCreateStreamDescriptor(0, DWORD(raw.size()), raw.data(), &stream->desc));
        auto desc = stream->desc.Get();
        TRY(desc->SetGUID(MF_DEVICESTREAM_STREAM_CATEGORY, PINNAME_VIDEO_CAPTURE));
        TRY(desc->SetUINT32(MF_DEVICESTREAM_STREAM_ID, 0));
        TRY(desc->SetUINT32(MF_DEVICESTREAM_FRAMESERVER_SHARED, TRUE));
        TRY(desc->SetUINT32(MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, MFFrameSourceTypes_Color));
        ComPtr<IMFMediaTypeHandler> media;
        TRY(desc->GetMediaTypeHandler(&media));
        TRY(media->SetCurrentMediaType(raw[0]));
        TRY(MFCreatePresentationDescriptor(1, &desc, &presentation));
        TRY(presentation->SelectStream(0));
        stream->owner = this;
        return S_OK;
    }
    // WinRT clients probe hardware controls on the virtual source. Physical
    // controls are owned by my-devices, never forward these to the sensor.
    STDMETHODIMP KsProperty(PKSPROPERTY, ULONG, LPVOID, ULONG, ULONG *) override
    {
        return HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND);
    }
    STDMETHODIMP KsMethod(PKSMETHOD, ULONG, LPVOID, ULONG, ULONG *) override
    {
        return HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND);
    }
    STDMETHODIMP KsEvent(PKSEVENT, ULONG, LPVOID, ULONG, ULONG *) override
    {
        return HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND);
    }
    STDMETHODIMP GetCharacteristics(DWORD *p) override
    {
        if (!p)
            return E_POINTER;
        *p = MFMEDIASOURCE_IS_LIVE;
        return S_OK;
    }
    STDMETHODIMP CreatePresentationDescriptor(IMFPresentationDescriptor **p) override
    {
        return presentation->Clone(p);
    }
    STDMETHODIMP GetSourceAttributes(IMFAttributes **p) override
    {
        return attributes.CopyTo(p);
    }
    STDMETHODIMP GetStreamAttributes(DWORD i, IMFAttributes **p) override
    {
        return i ? MF_E_INVALIDSTREAMNUMBER : stream->desc.CopyTo(p);
    }
    STDMETHODIMP SetD3DManager(IUnknown *) override
    {
        return E_NOTIMPL;
    }
    STDMETHODIMP SetDefaultAllocator(DWORD, IUnknown *) override
    {
        return E_NOTIMPL;
    }
    STDMETHODIMP GetAllocatorUsage(DWORD i, DWORD *in, MFSampleAllocatorUsage *usage) override
    {
        if (!in || !usage)
            return E_POINTER;
        *in = i;
        *usage = MFSampleAllocatorUsage_UsesCustomAllocator;
        return S_OK;
    }
    STDMETHODIMP Start(IMFPresentationDescriptor *pd, const GUID *fmt, const PROPVARIANT *pos) override
    {
        std::lock_guard guard(mutex);
        if (!physical)
            return MF_E_SHUTDOWN;
        if (!pd || !pos)
            return E_POINTER;
        if (fmt && *fmt != GUID_NULL)
            return MF_E_UNSUPPORTED_TIME_FORMAT;
        BOOL selected;
        ComPtr<IMFStreamDescriptor> sd;
        TRY(pd->GetStreamDescriptorByIndex(0, &selected, &sd));
        if (!selected)
            return MF_E_INVALIDREQUEST;
        ComPtr<IMFMediaTypeHandler> handler, own;
        ComPtr<IMFMediaType> type;
        TRY(sd->GetMediaTypeHandler(&handler));
        TRY(handler->GetCurrentMediaType(&type));
        TRY(stream->desc->GetMediaTypeHandler(&own));
        TRY(own->IsMediaTypeSupported(type.Get(), nullptr));
        TRY(own->SetCurrentMediaType(type.Get()));
        TRY(stream->start(physical, type.Get()));
        TRY(events->QueueEventParamUnk(first ? MENewStream : MEUpdatedStream, GUID_NULL, S_OK,
                                       stream.Get()));
        first = false;
        PROPVARIANT at{};
        at.vt = VT_I8;
        at.hVal.QuadPart = MFGetSystemTime();
        return QueueEvent(MESourceStarted, GUID_NULL, S_OK, &at);
    }
    STDMETHODIMP Stop() override
    {
        std::lock_guard guard(mutex);
        if (!physical)
            return MF_E_SHUTDOWN;
        stream->stop(false);

        return send(MESourceStopped);
    }
    STDMETHODIMP Pause() override
    {
        return MF_E_INVALID_STATE_TRANSITION;
    }
    STDMETHODIMP Shutdown() override
    {
        std::lock_guard guard(mutex);
        if (!physical)
            return MF_E_SHUTDOWN;
        stream->stop(true);
        physical.reset();
        return events->Shutdown();
    }
};

struct Activation final : RuntimeClass<Classic, ChainInterfaces<IMFActivate, IMFAttributes>>, Counted
{
    ComPtr<IMFAttributes> attrs;
    std::mutex mutex;
    ComPtr<Source> current;
#include "attributes.h"
    STDMETHODIMP ActivateObject(REFIID iid, void **out) override
    {
        std::lock_guard guard(mutex);
        if (!out)
            return E_POINTER;
        *out = nullptr;
        if (!current)
        {
            ComPtr<IMFCollection> list;
            WCHAR link[2048]{};
            TRY(attrs->GetString(clsid, link, 2048, nullptr));
            if (!isKiyo(link))
                return E_ACCESSDENIED;
            std::lock_guard guardDevice(captureLock);
            auto &entry = cameras[link];
            auto capture = entry.lock();
            if (!capture)
            {
                capture = std::make_shared<Capture>();
                ComPtr<IMFMediaSource> device;
                auto &spec = capture->spec;
                TRY(MFCreateAttributes(&spec, 2));
                TRY(spec->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                                  MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID));
                TRY(spec->SetString(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, link));
                if (SUCCEEDED(attrs->GetUnknown(MF_VIRTUALCAMERA_ASSOCIATED_CAMERA_SOURCES,
                                                IID_PPV_ARGS(&list))))
                {
                    ComPtr<IUnknown> item;
                    TRY(list->GetElement(0, &item));
                    ComPtr<IMFActivate> a;
                    TRY(item.As(&a));
                    TRY(a->ActivateObject(IID_PPV_ARGS(&device)));
                }
                else
                {
                    TRY(MFCreateDeviceSource(spec.Get(), &device));
                }
                HRESULT hr = device->CreatePresentationDescriptor(&capture->descriptor);
                device->Shutdown();
                TRY(hr);
                entry = capture;
            }
            auto src = Make<Source>();
            TRY(src->init(attrs.Get(), capture));
            current = src;
        }
        return current->QueryInterface(iid, out);
    }
    STDMETHODIMP ShutdownObject() override
    {
        std::lock_guard guard(mutex);
        if (current)
            current->Shutdown();
        current.Reset();
        return S_OK;
    }
    STDMETHODIMP DetachObject() override
    {
        std::lock_guard guard(mutex);
        current.Reset();
        return S_OK;
    }
};
struct Factory final : RuntimeClass<Classic, IClassFactory>, Counted
{
    STDMETHODIMP CreateInstance(IUnknown *outer, REFIID iid, void **obj) override
    {
        if (outer)
            return CLASS_E_NOAGGREGATION;
        auto a = Make<Activation>();
        TRY(MFCreateAttributes(&a->attrs, 8));
        return a->QueryInterface(iid, obj);
    }
    STDMETHODIMP LockServer(BOOL lock) override
    {
        objects += lock ? 1 : -1;
        return S_OK;
    }
};
STDAPI DllGetClassObject(REFCLSID c, REFIID iid, void **obj)
{
    if (c != clsid)
        return CLASS_E_CLASSNOTAVAILABLE;
    return Make<Factory>()->QueryInterface(iid, obj);
}
STDAPI DllCanUnloadNow()
{
    return objects ? S_FALSE : S_OK;
}
