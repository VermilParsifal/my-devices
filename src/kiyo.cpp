// DirectShow capture. All COM objects live on one MTA worker, never on the UI thread.
#define NOMINMAX
#include <windows.h>
#include <dshow.h>
#include <ks.h>
#include <ksmedia.h>
#include <ksproxy.h>
#include <wrl/client.h>
#include <algorithm>
#include <memory>
#include <vector>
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
    int index, width, height, fps, mjpeg;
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
struct Camera
{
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
    int width = 0, height = 0;
    std::vector<long> buffer;
    ~Camera()
    {
        if (run)
            run->Stop();
    }
};
#define CHECK(expr)                                                                                     \
    do                                                                                                  \
    {                                                                                                   \
        HRESULT hr_ = (expr);                                                                           \
        if (FAILED(hr_))                                                                                \
            return hr_;                                                                                 \
    } while (0)
static HRESULT find_kiyo(IBaseFilter **out)
{
    ComPtr<ICreateDevEnum> devices;
    CHECK(
        CoCreateInstance(CLSID_SystemDeviceEnum, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&devices)));
    ComPtr<IEnumMoniker> list;
    if (devices->CreateClassEnumerator(CLSID_VideoInputDeviceCategory, &list, 0) != S_OK)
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
        VariantClear(&path);
        if (match)
            return item->BindToObject(nullptr, nullptr, IID_PPV_ARGS(out));
    }
    return HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
}
extern "C" HRESULT kiyo_open(Camera **out)
{
    auto c = std::make_unique<Camera>();
    CHECK(find_kiyo(&c->source));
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
    *out = c.release();
    return S_OK;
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
extern "C" int kiyo_modes(Camera *c, Mode *modes, int capacity)
{
    int count = 0, size = 0, n = 0;
    if (FAILED(c->config->GetNumberOfCapabilities(&count, &size)) ||
        size != sizeof(VIDEO_STREAM_CONFIG_CAPS))
        return 0;
    for (int i = 0; i < count && n < capacity; ++i)
    {
        Media m;
        VIDEO_STREAM_CONFIG_CAPS caps{};
        if (c->config->GetStreamCaps(i, &m.type, reinterpret_cast<BYTE *>(&caps)) != S_OK)
            continue;
        auto v = m.video();
        if (!v || v->AvgTimePerFrame <= 0)
            continue;
        modes[n++] = {i, v->bmiHeader.biWidth, abs(v->bmiHeader.biHeight),
                      int(10000000.0 / v->AvgTimePerFrame + 0.5), m.type->subtype == MEDIASUBTYPE_MJPG};
    }
    return n;
}
extern "C" HRESULT kiyo_start(Camera *c, int index, int *w, int *h)
{
    Media m;
    VIDEO_STREAM_CONFIG_CAPS caps{};
    CHECK(c->config->GetStreamCaps(index, &m.type, reinterpret_cast<BYTE *>(&caps)));
    if (!m.video())
        return E_FAIL;
    CHECK(c->config->SetFormat(m.type));
    ComPtr<IBaseFilter> filter, sink;
    CHECK(CoCreateInstance(grabId, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&filter)));
    CHECK(CoCreateInstance(nullId, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&sink)));
    CHECK(filter.As(&c->grab));
    AM_MEDIA_TYPE rgb{};
    rgb.majortype = MEDIATYPE_Video;
    rgb.subtype = MEDIASUBTYPE_RGB32;
    rgb.formattype = FORMAT_VideoInfo;
    CHECK(c->grab->SetMediaType(&rgb));
    CHECK(c->grab->SetBufferSamples(TRUE));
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
    c->buffer.resize(*w * *h);
    CHECK(c->graph.As(&c->run));
    CHECK(c->graph.As(&c->events));
    return c->run->Run();
}
// SampleGrabber outputs bottom-up BGRX. Convert directly into a bounded RGBA preview.
extern "C" HRESULT kiyo_frame(Camera *c, unsigned char *dst, int width, int height)
{
    long code;
    LONG_PTR a, b;
    while (c->events->GetEvent(&code, &a, &b, 0) == S_OK)
    {
        c->events->FreeEventParams(code, a, b);
        if (code == EC_DEVICE_LOST || code == EC_ERRORABORT || code == EC_COMPLETE)
            return E_ABORT;
    }
    long bytes = long(c->buffer.size() * 4);
    HRESULT hr = c->grab->GetCurrentBuffer(&bytes, c->buffer.data());
    if (hr == VFW_E_WRONG_STATE)
        return S_FALSE;
    CHECK(hr);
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
