// DirectShow capture. All COM objects live on one MTA worker, never on the UI thread.
#define NOMINMAX
#include <windows.h>
#include <cfgmgr32.h>
#include <dshow.h>
#include <ks.h>
#include <ksmedia.h>
#include <ksproxy.h>
#include <wrl/client.h>
#include <algorithm>
#include <memory>
#include <atomic>
#include <dvdmedia.h>
#include <vector>
#include <string>
using Microsoft::WRL::ComPtr;

// qedit.h was removed from the SDK. Keep the original ISampleGrabber ABI.
struct __declspec(uuid("6B652FFF-11FE-4fce-92AD-0266B5D7C78F")) Grabber : IUnknown
{
    virtual HRESULT STDMETHODCALLTYPE SetOneShot(BOOL) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetMediaType(const AM_MEDIA_TYPE *) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetConnectedMediaType(AM_MEDIA_TYPE *) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetBufferSamples(BOOL) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetCurrentBuffer(long *, long *) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetCurrentSample(IMediaSample **) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetCallback(IUnknown *, long) = 0;
};
static const GUID grabId = {0xc1f400a0, 0x3f08, 0x11d3, {0x9f, 0x0b, 0, 0x60, 0x08, 0x03, 0x9e, 0x37}};
static const GUID nullId = {0xc1f400a4, 0x3f08, 0x11d3, {0x9f, 0x0b, 0, 0x60, 0x08, 0x03, 0x9e, 0x37}};

struct Mode
{
    int index, width, height;
    DWORD format;
    LONGLONG interval;
};
struct Control
{
    long min, max, step, initial, caps, value, flags;
};
struct Media
{
    AM_MEDIA_TYPE *type = nullptr;
    ~Media()
    {
        if (type)
        {
            CoTaskMemFree(type->pbFormat);
            if (type->pUnk)
                type->pUnk->Release();
            CoTaskMemFree(type);
        }
    }
    VIDEOINFOHEADER *video()
    {
        if (!type || type->formattype != FORMAT_VideoInfo || type->cbFormat < sizeof(VIDEOINFOHEADER))
            return nullptr;
        return reinterpret_cast<VIDEOINFOHEADER *>(type->pbFormat);
    }
};
#define CHECK(expr)                                                                                     \
    do                                                                                                  \
    {                                                                                                   \
        HRESULT hr_ = (expr);                                                                           \
        if (FAILED(hr_))                                                                                \
            return hr_;                                                                                 \
    } while (0)
#include "kiyo_h264.h"

#include "../camera/effects.h"
#include "../camera/compare.h"
#include "../camera/cover.h"
extern "C" int kiyo_compare_read(kiyo::Compare *, BYTE *);
#include "kiyo_shared.h"
#include <commdlg.h>

// Count samples delivered by the graph, independently of UI repaint speed.
struct __declspec(uuid("0579154A-2B53-4994-B0D0-E773148EFF85")) Counter final : IUnknown
{
    std::unique_ptr<H264Preview> decoder;
    std::atomic<HRESULT> error{S_OK};
    std::atomic<ULONGLONG> tick{0};
    std::atomic<ULONG> refs{1};
    std::atomic<ULONGLONG> frames{0};
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **out) override
    {
        if (!out)
            return E_POINTER;
        *out = nullptr;
        if (iid != IID_IUnknown && iid != __uuidof(Counter))
            return E_NOINTERFACE;
        *out = this;
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override
    {
        return ++refs;
    }
    ULONG STDMETHODCALLTYPE Release() override
    {
        ULONG n = --refs;
        if (!n)
            delete this;
        return n;
    }
    virtual HRESULT STDMETHODCALLTYPE SampleCB(double time, IMediaSample *sample)
    {
        HRESULT hr = decoder ? decoder->feed(time, sample) : S_OK;
        if (FAILED(hr))
            error.store(hr);
        if (hr == S_OK)
        {
            tick.store(GetTickCount64());
            ++frames;
        }
        return S_OK;
    }
    virtual HRESULT STDMETHODCALLTYPE BufferCB(double, BYTE *, long)
    {
        return E_NOTIMPL;
    }
};
struct Camera
{
    ComPtr<SharedPreview> shared;
    bool sensor = false;
    std::wstring device;
    ComPtr<Counter> counter;
    ComPtr<IPin> pin;
    ComPtr<IBaseFilter> source;
    ComPtr<IAMVideoProcAmp> image;
    ComPtr<IAMCameraControl> lens;
    ComPtr<IKsControl> ks;
    ComPtr<IAMStreamConfig> config;
    ComPtr<IGraphBuilder> graph;
    ComPtr<ICaptureGraphBuilder2> builder;
    ComPtr<IMediaControl> run;
    ComPtr<IMediaEvent> events;
    ComPtr<Grabber> grab;
    bool yuy2 = false;
    int width = 0, height = 0;
    std::vector<long> buffer;
    ~Camera()
    {
        if (shared)
        {
            shared->stop();
            shared.Reset();
            MFShutdown();
        }
        if (run)
            run->Stop();
    }
};
static HRESULT find_kiyo(IBaseFilter **out, std::wstring &device, REFCLSID category)
{
    ComPtr<ICreateDevEnum> devices;
    CHECK(
        CoCreateInstance(CLSID_SystemDeviceEnum, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&devices)));
    ComPtr<IEnumMoniker> list;
    if (devices->CreateClassEnumerator(category, &list, 0) != S_OK)
        return HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
    ComPtr<IMoniker> item;
    while (list->Next(1, item.ReleaseAndGetAddressOf(), nullptr) == S_OK)
    {
        ComPtr<IPropertyBag> bag;
        if (FAILED(item->BindToStorage(nullptr, nullptr, IID_PPV_ARGS(&bag))))
            continue;
        VARIANT path{};
        bool match = SUCCEEDED(bag->Read(L"DevicePath", &path, nullptr)) && path.vt == VT_BSTR &&
                     path.bstrVal &&
                     FindStringOrdinal(FIND_FROMSTART, path.bstrVal, -1, L"vid_1532&pid_0e03&mi_00", -1,
                                       TRUE) >= 0;
        if (match)
            device = path.bstrVal;
        VariantClear(&path);
        if (match)
            return item->BindToObject(nullptr, nullptr, IID_PPV_ARGS(out));
    }
    return HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
}
// KsProxy also accepts a sensor link, even when no video moniker is registered.
struct SensorPath final : RuntimeClass<RuntimeClassFlags<ClassicCom>, IPropertyBag>
{
    std::wstring path;
    STDMETHODIMP Read(LPCOLESTR name, VARIANT *value, IErrorLog *) override
    {
        if (!name || !value)
            return E_POINTER;
        if (_wcsicmp(name, L"DevicePath"))
            return E_INVALIDARG;
        value->vt = VT_BSTR;
        value->bstrVal = SysAllocString(path.c_str());
        return value->bstrVal ? S_OK : E_OUTOFMEMORY;
    }
    STDMETHODIMP Write(LPCOLESTR, VARIANT *) override
    {
        return E_NOTIMPL;
    }
};
extern "C" HRESULT kiyo_open(Camera **out)
{
    auto c = std::make_unique<Camera>();
    auto found = find_kiyo(&c->source, c->device, CLSID_VideoInputDeviceCategory);
    if (found == HRESULT_FROM_WIN32(ERROR_NOT_FOUND))
    {
        c->sensor = true;
        TRY(MFStartup(MF_VERSION));
        ComPtr<IMFActivate> sensor;
        found = findCamera(true, &sensor, c->device);
        sensor.Reset();
        MFShutdown();
        TRY(found);
        auto bag = Make<SensorPath>();
        bag->path = c->device;
        ComPtr<IPersistPropertyBag> proxy;
        TRY(CoCreateInstance(CLSID_Proxy, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&proxy)));
        TRY(proxy->Load(bag.Get(), nullptr));
        found = proxy.As(&c->source);
    }
    CHECK(found);
    c->source.As(&c->image);
    c->source.As(&c->lens);
    c->source.As(&c->ks);
    CHECK(CoCreateInstance(CLSID_FilterGraph, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&c->graph)));
    CHECK(CoCreateInstance(CLSID_CaptureGraphBuilder2, nullptr, CLSCTX_INPROC_SERVER,
                           IID_PPV_ARGS(&c->builder)));
    CHECK(c->builder->SetFiltergraph(c->graph.Get()));
    CHECK(c->graph->AddFilter(c->source.Get(), L"Kiyo"));
    CHECK(c->builder->FindInterface(&PIN_CATEGORY_CAPTURE, &MEDIATYPE_Video, c->source.Get(),
                                    IID_IAMStreamConfig,
                                    reinterpret_cast<void **>(c->config.GetAddressOf())));
    CHECK(c->builder->FindPin(c->source.Get(), PINDIR_OUTPUT, &PIN_CATEGORY_CAPTURE, &MEDIATYPE_Video,
                              FALSE, 0, &c->pin));
    *out = c.release();
    return S_OK;
}
extern "C" const wchar_t *kiyo_device(Camera *c)
{
    return c->device.c_str();
}
extern "C" bool kiyo_focusing()
{
    HANDLE busy = OpenEventW(SYNCHRONIZE, FALSE, LR"(Global\MyDevicesKiyoAutoFocus-0E03)");
    if (!busy)
        return false;
    CloseHandle(busy);
    return true;
}
extern "C" bool kiyo_unlocked()
{
    auto desktop = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS);
    if (!desktop)
        return false;
    WCHAR name[128]{};
    DWORD bytes = 0;
    bool ok = GetUserObjectInformationW(desktop, UOI_NAME, name, sizeof(name), &bytes) &&
              !_wcsicmp(name, L"Default");
    CloseDesktop(desktop);
    return ok;
}
extern "C" void kiyo_close(Camera *c)
{
    delete c;
}

template <class T> static HRESULT property(T *ctl, int id, Control *p, bool set)
{
    if (!ctl)
        return E_NOINTERFACE;
    if (set)
        return ctl->Set(id, p->value, p->flags);
    CHECK(ctl->GetRange(id, &p->min, &p->max, &p->step, &p->initial, &p->caps));
    return ctl->Get(id, &p->value, &p->flags);
}
extern "C" HRESULT kiyo_control(Camera *c, int id, Control *p, int set)
{
    if (id < 10)
        return property(c->image.Get(), id, p, set);
    if (id < 17)
        return property(c->lens.Get(), id - 10, p, set);
    if (!c->ks)
        return E_NOINTERFACE;
    KSPROPERTY_VIDEOPROCAMP_S req{};
    req.Property.Set = id == 17 ? PROPSETID_VIDCAP_VIDEOPROCAMP : PROPSETID_VIDCAP_CAMERACONTROL;
    req.Property.Id = id == 17 ? ULONG(KSPROPERTY_VIDEOPROCAMP_POWERLINE_FREQUENCY)
                               : ULONG(KSPROPERTY_CAMERACONTROL_AUTO_EXPOSURE_PRIORITY);
    req.Property.Flags = set ? KSPROPERTY_TYPE_SET : KSPROPERTY_TYPE_GET;
    req.Value = p->value;
    req.Flags = 2;
    ULONG bytes = 0;
    CHECK(c->ks->KsProperty(&req.Property, sizeof(req), &req, sizeof(req), &bytes));
    if (!set && bytes < sizeof(req))
        return E_FAIL;
    *p = {0, id == 17 ? 2 : 1, 1, req.Value, 2, req.Value, 2};
    return S_OK;
}
static bool describe(const AM_MEDIA_TYPE &type, int index, Mode &mode)
{
    if (!type.pbFormat || type.majortype != MEDIATYPE_Video)
        return false;
    const BITMAPINFOHEADER *bitmap;
    REFERENCE_TIME interval;
    if (type.formattype == FORMAT_VideoInfo && type.cbFormat >= sizeof(VIDEOINFOHEADER))
    {
        auto v = reinterpret_cast<VIDEOINFOHEADER *>(type.pbFormat);
        bitmap = &v->bmiHeader;
        interval = v->AvgTimePerFrame;
    }
    else if (type.formattype == FORMAT_VideoInfo2 && type.cbFormat >= sizeof(VIDEOINFOHEADER2))
    {
        auto v = reinterpret_cast<VIDEOINFOHEADER2 *>(type.pbFormat);
        bitmap = &v->bmiHeader;
        interval = v->AvgTimePerFrame;
    }
    else
        return false;
    mode = {index, bitmap->biWidth, abs(bitmap->biHeight), type.subtype.Data1, interval};
    return mode.width > 0 && mode.height > 0 && interval > 0;
}

extern "C" int kiyo_modes(Camera *c, Mode *modes, int capacity)
{
    int count = 0, size = 0, n = 0;
    if (FAILED(c->config->GetNumberOfCapabilities(&count, &size)) ||
        size != sizeof(VIDEO_STREAM_CONFIG_CAPS))
        return 0;
    ComPtr<IAMVideoControl> rates;
    c->source.As(&rates);
    for (int i = 0; i < count && n < capacity; ++i)
    {
        Media m;
        Mode mode{};
        VIDEO_STREAM_CONFIG_CAPS caps{};
        if (c->config->GetStreamCaps(i, &m.type, reinterpret_cast<BYTE *>(&caps)) != S_OK || !m.type ||
            !describe(*m.type, i, mode))
            continue;
        long length = 0;
        LONGLONG *times = nullptr;
        if (rates &&
            SUCCEEDED(
                rates->GetFrameRateList(c->pin.Get(), i, {mode.width, mode.height}, &length, &times)) &&
            times && length > 0)
        {
            for (long j = 0; j < length && n < capacity; ++j)
                if (times[j] > 0)
                {
                    mode.interval = times[j];
                    modes[n++] = mode;
                }
        }
        else
            modes[n++] = mode;
        CoTaskMemFree(times);
    }
    return n;
}

extern "C" HRESULT kiyo_shared(Camera *c)
{
    TRY(MFStartup(MF_VERSION));
    c->shared = Make<SharedPreview>();
    return c->shared->open();
}
extern "C" HRESULT kiyo_count(Camera *c, ULONGLONG *count, ULONGLONG *age, Mode *mode)
{
    if (c->shared)
    {
        auto &s = *c->shared.Get();
        std::lock_guard guard(s.mutex);
        *count = s.count;
        *age = s.tick ? GetTickCount64() - s.tick : 0;
        *mode = s.mode;
        return s.error;
    }
    auto &cb = *c->counter.Get();
    *count = cb.decoder ? cb.decoder->decoded.load() : cb.frames.load();
    auto tick = cb.tick.load();
    *age = tick ? GetTickCount64() - tick : 0;
    return cb.error.load();
}

extern "C" HRESULT kiyo_start(Camera *c, const Mode *requested, Mode *actual, int *w, int *h)
{
    Media m;
    VIDEO_STREAM_CONFIG_CAPS caps{};
    CHECK(c->config->GetStreamCaps(requested->index, &m.type, reinterpret_cast<BYTE *>(&caps)));
    Mode selected{};
    if (!m.type || !describe(*m.type, requested->index, selected) ||
        selected.width != requested->width || selected.height != requested->height ||
        selected.format != requested->format || requested->interval <= 0)
        return E_INVALIDARG;
    if (auto v = m.video())
        v->AvgTimePerFrame = requested->interval;
    else
        reinterpret_cast<VIDEOINFOHEADER2 *>(m.type->pbFormat)->AvgTimePerFrame = requested->interval;
    CHECK(c->config->SetFormat(m.type));
    ComPtr<IBaseFilter> filter, sink;
    CHECK(CoCreateInstance(grabId, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&filter)));
    CHECK(CoCreateInstance(nullId, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&sink)));
    CHECK(filter.As(&c->grab));
    AM_MEDIA_TYPE rgb{};
    rgb.majortype = MEDIATYPE_Video;
    bool compressed = m.type->subtype == MEDIASUBTYPE_H264;
    c->yuy2 = m.type->subtype == MEDIASUBTYPE_YUY2;
    rgb.subtype = (compressed || c->yuy2) ? m.type->subtype : MEDIASUBTYPE_RGB32;
    rgb.formattype = FORMAT_VideoInfo;
    CHECK(c->grab->SetMediaType(&rgb));
    CHECK(c->grab->SetBufferSamples(!compressed));
    c->counter.Attach(new Counter());
    if (compressed)
    {
        c->counter->decoder = std::make_unique<H264Preview>();
        CHECK(c->counter->decoder->start(*requested));
    }
    CHECK(c->grab->SetCallback(c->counter.Get(), 0));
    CHECK(c->graph->AddFilter(filter.Get(), L"Frames"));
    CHECK(c->graph->AddFilter(sink.Get(), L"Sink"));
    CHECK(c->builder->RenderStream(&PIN_CATEGORY_CAPTURE, &MEDIATYPE_Video, c->source.Get(),
                                   filter.Get(), sink.Get()));
    AM_MEDIA_TYPE connected{};
    CHECK(c->grab->GetConnectedMediaType(&connected));
    if (connected.formattype == FORMAT_VideoInfo && connected.cbFormat >= sizeof(VIDEOINFOHEADER))
    {
        auto info = reinterpret_cast<VIDEOINFOHEADER *>(connected.pbFormat);
        c->width = info->bmiHeader.biWidth;
        c->height = info->bmiHeader.biHeight;
    }
    CoTaskMemFree(connected.pbFormat);
    if (connected.pUnk)
        connected.pUnk->Release();
    if (c->width <= 0 || c->width > 4096 || c->height <= 0 || c->height > 2160)
        return E_FAIL;
    *w = c->width;
    *h = c->height;
    if (!compressed)
        c->buffer.resize(*w * *h);
    CHECK(c->graph.As(&c->run));
    CHECK(c->graph.As(&c->events));
    CHECK(c->run->Run());
    // Read the USB capture pin, not the converted RGB32 preview.
    AM_MEDIA_TYPE source{};
    CHECK(c->pin->ConnectionMediaType(&source));
    bool valid = describe(source, requested->index, *actual);
    CoTaskMemFree(source.pbFormat);
    if (source.pUnk)
        source.pUnk->Release();
    return valid ? S_OK : VFW_E_INVALIDMEDIATYPE;
}
// Convert BGRX, YUY2 or decoded NV12 into a bounded RGBA preview.
extern "C" HRESULT kiyo_frame(Camera *c, unsigned char *dst, int width, int height)
{
    if (c->shared)
        return c->shared->frame(dst, width, height);
    long code;
    LONG_PTR a, b;
    while (c->events->GetEvent(&code, &a, &b, 0) == S_OK)
    {
        c->events->FreeEventParams(code, a, b);
        if (code == EC_DEVICE_LOST || code == EC_ERRORABORT || code == EC_COMPLETE)
            return E_ABORT;
    }
    CHECK(c->counter->error.load());
    if (c->counter->decoder)
        return c->counter->decoder->render(dst, width, height);
    long bytes = long(c->buffer.size() * 4);
    HRESULT hr = c->grab->GetCurrentBuffer(&bytes, c->buffer.data());
    if (hr == VFW_E_WRONG_STATE)
        return S_FALSE;
    CHECK(hr);
    if (c->yuy2)
    {
        if ((c->width & 1) || bytes != c->width * c->height * 2)
            return E_FAIL;
        for (int y = 0; y < height; ++y)
        {
            auto row = reinterpret_cast<const BYTE *>(c->buffer.data()) +
                       (y * c->height / height) * c->width * 2;
            for (int x = 0; x < width; ++x)
            {
                int col = x * c->width / width;
                auto px = row + (col & ~1) * 2;
                yuv_pixel(dst, 298 * (row[col * 2] - 16), px[1] - 128, px[3] - 128);
            }
        }
        return S_OK;
    }
    if (bytes != long(c->buffer.size() * 4))
        return E_FAIL;
    const auto src = reinterpret_cast<const BYTE *>(c->buffer.data());
    for (int y = 0; y < height; ++y)
    {
        int row = c->height - 1 - y * c->height / height;
        for (int x = 0; x < width; ++x)
        {
            auto px = src + (row * c->width + x * c->width / width) * 4;
            *dst++ = px[2];
            *dst++ = px[1];
            *dst++ = px[0];
            *dst++ = 255;
        }
    }
    return S_OK;
}

extern "C" DWORD kiyo_output()
{
    return outputSettings();
}
extern "C" HRESULT kiyo_set_output(DWORD value)
{
    return saveOutput(value);
}

// Read the PnP status for this video interface without starting a stream.
extern "C" DWORD kiyo_status(Camera *c)
{
    DWORD state = c->sensor ? 1 : 0;
    const auto end = c->device.find(L"#{");
    if (end == std::wstring::npos || end <= 4)
        return state;
    auto name = c->device.substr(4, end - 4);
    std::replace(name.begin(), name.end(), L'#', L'\\');
    DEVINST dev;
    if (CM_Locate_DevNodeW(&dev, name.data(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS)
        return state;
    constexpr DEVPROPKEY reboot = {
        {0x540b947e, 0x8b40, 0x45bc, {0xa8, 0xa2, 0x6a, 0x0b, 0x89, 0x4c, 0xbd, 0xa2}}, 16};
    DEVPROPTYPE type;
    BYTE value = 0;
    ULONG len = sizeof(value);
    if (CM_Get_DevNode_PropertyW(dev, &reboot, &type, &value, &len, 0) == CR_SUCCESS &&
        type == DEVPROP_TYPE_BOOLEAN && value)
        state |= 2;
    return state;
}

extern "C" HRESULT kiyo_effects(kiyo::Config *config, size_t bytes, int write)
{
    if (bytes != sizeof(*config))
        return E_INVALIDARG;
    if (write == 2)
        return config->valid() ? S_OK : E_INVALIDARG;
    if (write)
        return kiyo::save(*config);
    if (!kiyo::load(*config))
        *config = {};
    return S_OK;
}

extern "C" int kiyo_choose_cube(WCHAR *name, DWORD length)
{
    OPENFILENAMEW dialog{};
    dialog.lStructSize = sizeof(dialog);
    dialog.hwndOwner = GetActiveWindow();
    dialog.lpstrFilter = L"3D LUT (*.cube)\0*.cube\0";
    dialog.lpstrFile = name;
    dialog.nMaxFile = length;
    dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
    return GetOpenFileNameW(&dialog) != 0;
}
extern "C" kiyo::Compare *kiyo_compare_open()
try
{
    auto handle = std::make_unique<kiyo::Compare>();
    return handle->init() ? handle.release() : nullptr;
}
catch (...)
{
    return nullptr;
}
extern "C" void kiyo_compare_close(kiyo::Compare *handle)
{
    delete handle;
}
extern "C" int kiyo_compare_read(kiyo::Compare *handle, BYTE *dst)
{
    auto v = handle->view;
    if (InterlockedExchange(&v->busy, 1))
        return 0;
    bool ready = v->ready != 0 && DWORD(GetTickCount() - DWORD(v->ready) + 1) < 150;
    if (ready)
    {
        for (int y = 0; y < 450; y++)
            for (int x = 0; x < 800; x++)
            {
                int uv = (450 + y / 2) * 800 + (x & ~1);
                yuv_pixel(dst, 298 * (v->pixels[y * 800 + x] - 16), v->pixels[uv] - 128,
                          v->pixels[uv + 1] - 128);
            }
    }
    InterlockedExchange(&v->busy, 0);
    return ready;
}
