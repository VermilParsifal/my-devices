#include "common.h"
#include "effects.h"
#include "compare.h"
#include "cover.h"
#include <ks.h>
#include <ksmedia.h>
#include <wtsapi32.h>
#include <mutex>
#include <deque>
#include <map>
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

static bool unlocked()
{
    LPWSTR raw = nullptr;
    DWORD n = 0;
    if (!WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTSGetActiveConsoleSessionId(),
                                     WTSSessionInfoEx, &raw, &n))
        return false;
    auto info = reinterpret_cast<WTSINFOEXW *>(raw);
    bool ok = n >= sizeof(*info) && info->Level == 1 &&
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
struct Pump final : RuntimeClass<Classic, IMFSourceReaderCallback>, Counted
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
    PTP_TIMER watchdog = nullptr;
    static void CALLBACK check(PTP_CALLBACK_INSTANCE, void *ctx, PTP_TIMER)
    {
        auto self = static_cast<Pump *>(ctx);
        bool active = unlocked();
        std::unique_lock guard(self->mutex);
        if (!self->reader)
            return;
        if (SUCCEEDED(self->failure))
        {
            if (!active)
                self->failure = E_ACCESSDENIED;
            else if (GetTickCount64() - self->lastFrame > 5000)
                self->failure = HRESULT_FROM_WIN32(ERROR_TIMEOUT);
            else
                return;
        }
        auto hr = self->failure;
        for (auto &[q, tokens] : self->queues)
        {
            q->QueueEventParamVar(MEError, GUID_NULL, hr, nullptr);
            tokens.clear();
        }
        auto input = self->input;
        ComPtr<IMFSourceReader> reader;
        reader.Swap(self->reader);
        self->clear();
        guard.unlock();

        reader->Flush(MF_SOURCE_READER_ALL_STREAMS);
        input->Stop();
    }
    void clear()
    {
        for (auto &slot : slots)
            slot.Reset();
        processor = {};
        still = {};
        compare.key.clear();
        nextCheck = 0;

        input.Reset();
    }
    UINT32 width = 0, height = 0;
    DWORD effects = 0;
    kiyo::Processor processor;
    kiyo::Still still;
    kiyo::Publisher compare;
    ULONGLONG nextCheck = 0;
    HRESULT failure = S_OK;
    HRESULT start(IMFMediaSource *physical, IMFMediaType *desired, IMFMediaEventQueue *queue)
    {
        if (!unlocked())
            return E_ACCESSDENIED;
        UINT32 w, h, f, d;
        TRY(MFGetAttributeSize(desired, MF_MT_FRAME_SIZE, &w, &h));
        TRY(MFGetAttributeRatio(desired, MF_MT_FRAME_RATE, &f, &d));
        width = w;
        height = h;
        duration = 10000000LL * d / f;
        ComPtr<IMFAttributes> attr;
        TRY(MFCreateAttributes(&attr, 3));
        TRY(attr->SetUnknown(MF_SOURCE_READER_ASYNC_CALLBACK, this));
        TRY(attr->SetUINT32(MF_SOURCE_READER_DISCONNECT_MEDIASOURCE_ON_SHUTDOWN, TRUE));
        TRY(attr->SetUINT32(MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, FALSE));
        ComPtr<IMFSourceReader> r;
        TRY(MFCreateSourceReaderFromMediaSource(physical, attr.Get(), &r));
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
        watchdog = CreateThreadpoolTimer(check, this, nullptr);
        if (!watchdog)
            return HRESULT_FROM_WIN32(GetLastError());
        input = physical;
        queues[queue];
        reader = r;
        lastFrame = GetTickCount64();
        LARGE_INTEGER interval;
        interval.QuadPart = -2000000;
        FILETIME due{interval.LowPart, DWORD(interval.HighPart)};
        SetThreadpoolTimer(watchdog, &due, 200, 20);
        return r->ReadSample(video, 0, nullptr, nullptr, nullptr, nullptr);
    }
    void stop()
    {
        if (watchdog)
        {
            SetThreadpoolTimer(watchdog, nullptr, 0, 0);
            WaitForThreadpoolTimerCallbacks(watchdog, TRUE);
            CloseThreadpoolTimer(watchdog);
            watchdog = nullptr;
        }
        ComPtr<IMFSourceReader> old;
        {
            std::lock_guard guard(mutex);
            old.Swap(reader);
            clear();
        }
        if (old)
            old->Flush(MF_SOURCE_READER_ALL_STREAMS);
    }
    HRESULT request(IMFMediaEventQueue *queue, IUnknown *token)
    {
        std::lock_guard guard(mutex);
        if (FAILED(failure))
            return failure;
        if (!reader)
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
            lastFrame = GetTickCount64();
            // Keep at most three decoded samples. A pending request always gets the newest.
            auto &slot = slots[next++ % 3];
            slot = sample;
            if (std::any_of(queues.begin(), queues.end(),
                            [](const auto &q) { return !q.second.empty(); }))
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
                    compare.refresh();
                    try
                    {
                        still.refresh(width, height);
                    }
                    catch (...)
                    {
                        return E_OUTOFMEMORY;
                    }
                    nextCheck = lastFrame + 100;
                }
                if (still.active || effects || processor.c.active() || !compare.key.empty())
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
                        if (still.active)
                        {
                            memcpy(pixels, still.pixels.data(), size);
                            compare.send(pixels, width, height);
                        }
                        else
                        {
                            compare.send(pixels, width, height);
                            processor.process(pixels, width, height, effects);
                        }
                    }
                    catch (...)
                    {
                        data->Unlock();
                        return E_OUTOFMEMORY;
                    }
                    TRY(data->Unlock());
                }
                const auto timestamp = MFGetSystemTime();
                for (auto &[output, requests] : queues)
                {
                    if (requests.empty())
                        continue;
                    ComPtr<IMFSample> delivery;
                    TRY(MFCreateSample(&delivery));
                    TRY(delivery->AddBuffer(data.Get()));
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
            }
        }
        return reader->ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, nullptr, nullptr, nullptr,
                                  nullptr);
    }
    STDMETHODIMP OnReadSample(HRESULT hr, DWORD, DWORD flags, LONGLONG, IMFSample *sample) override
    {
        std::unique_lock guard(mutex);
        if (!reader)
            return S_OK;
        failure = receive(hr, flags, sample);
        // The watchdog stops the reader outside its own callback on failure.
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

// Frame Server hosts all instances of this DLL. Keep the hardware alive
// until the last output disconnects, regardless of their opening order.
struct Capture
{
    ComPtr<IMFMediaSource> device;
    std::mutex mutex;
    ComPtr<Pump> pump;
    ~Capture()
    {
        if (pump)
            pump->stop();
        if (device)
            device->Shutdown();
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
            HRESULT hr = next->start(device.Get(), type, q);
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
            device->Stop();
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
                          IMFSampleAllocatorControl>>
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
        TRY(device->device->CreatePresentationDescriptor(&pd));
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
        ComPtr<IMFMediaTypeHandler> media;
        TRY(desc->GetMediaTypeHandler(&media));
        TRY(media->SetCurrentMediaType(raw[0]));
        TRY(MFCreatePresentationDescriptor(1, &desc, &presentation));
        TRY(presentation->SelectStream(0));
        stream->owner = this;
        return S_OK;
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
                auto &device = capture->device;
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
                    ComPtr<IMFAttributes> spec;
                    TRY(MFCreateAttributes(&spec, 2));
                    TRY(spec->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                                      MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID));
                    TRY(spec->SetString(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, link));
                    TRY(MFCreateDeviceSource(spec.Get(), &device));
                }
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
