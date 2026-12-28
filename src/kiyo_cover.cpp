#include "../camera/common.h"
#include "../camera/effects.h"
#include "../camera/cover.h"
#include "../camera/ai/config.h"
#include "../camera/ai/status.h"
#include <wincodec.h>
#include <commdlg.h>
#include <sddl.h>
#include <atomic>
#include <mutex>

using namespace kiyo;
static std::atomic<bool> external{false};
struct SessionInfo
{
    ULONG pid, output;
};
static std::mutex clientsMutex;
static std::vector<SessionInfo> clients;
static bool reportsReady = false;

static ULONG cameraOutput(IMFSensorActivityReport *report)
{
    WCHAR name[512]{}, path[2048]{};
    ULONG len = 0;
    if (SUCCEEDED(report->GetSymbolicLink(path, 2048, &len)) && isKiyo(path))
        return 0;
    if (SUCCEEDED(report->GetFriendlyName(name, 512, &len)))
    {
        const wchar_t *outputs[] = {title, L"Virtual Kiyo 2", L"Virtual Kiyo 3"};
        for (ULONG i = 0; i < 3; ++i)
        {
            size_t n = wcslen(outputs[i]);
            if (!wcsncmp(name, outputs[i], n) && (!name[n] || !wcsncmp(name + n, L" (", 2)))
                return i + 1;
        }
    }
    return 4;
}

extern "C" int kiyo_clients(SessionInfo *out, size_t capacity)
{
    std::lock_guard guard(clientsMutex);
    if (!reportsReady)
        return -1;
    auto count = std::min(capacity, clients.size());
    std::copy_n(clients.begin(), count, out);
    return int(count);
}
struct Activity final : RuntimeClass<RuntimeClassFlags<ClassicCom>, IMFSensorActivitiesReportCallback>
{
    STDMETHODIMP OnActivitiesReport(IMFSensorActivitiesReport *reports) override
    {
        try
        {
            ULONG n = 0;
            TRY(reports->GetCount(&n));
            std::vector<SessionInfo> next;
            bool streaming = false;
            for (ULONG i = 0; i < n; i++)
            {
                ComPtr<IMFSensorActivityReport> report;
                if (FAILED(reports->GetActivityReport(i, &report)))
                    continue;
                ULONG output = cameraOutput(report.Get()), count = 0;
                if (output > 3 || FAILED(report->GetProcessCount(&count)))
                    continue;
                for (ULONG j = 0; j < count; j++)
                {
                    ComPtr<IMFSensorProcessActivity> p;
                    ULONG pid = 0;
                    BOOL on = FALSE;
                    if (SUCCEEDED(report->GetProcessActivity(j, &p)) && SUCCEEDED(p->GetProcessId(&pid)) &&
                        pid && SUCCEEDED(p->GetStreamingState(&on)) && on)
                    {
                        next.push_back({pid, output});
                        if (output && pid != GetCurrentProcessId())
                            streaming = true;
                    }
                }
            }
            std::lock_guard guard(clientsMutex);
            external.store(streaming);
            clients.swap(next);
            reportsReady = true;
            return S_OK;
        }
        catch (...)
        {
            return E_OUTOFMEMORY;
        }
    }
};
static thread_local ComPtr<IMFSensorActivityMonitor> monitor;
extern "C" void kiyo_watch(int start)
{
    if (start)
    {
        if (FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED)))
            return;
        if (FAILED(MFStartup(MF_VERSION)))
        {
            CoUninitialize();
            return;
        }
        if (FAILED(MFCreateSensorActivityMonitor(Make<Activity>().Get(), &monitor)) ||
            FAILED(monitor->Start()))
        {
            monitor.Reset();
            MFShutdown();
            CoUninitialize();
        }
    }
    else if (monitor)
    {
        monitor->Stop();
        monitor.Reset();
        MFShutdown();
        CoUninitialize();
    }
}
extern "C" int kiyo_camera_status()
{
    return external.load() ? (covered() ? 2 : 1) : 0;
}
extern "C" HRESULT kiyo_toggle_cover()
{
    if (!external.load())
        return E_PENDING;
    DWORD v = !covered();
    return HRESULT_FROM_WIN32(
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, outputKey, L"CoverActive", REG_DWORD, &v, sizeof(v)));
}
extern "C" HRESULT kiyo_ai(AiConfig *c, size_t n, int op)
{
    if (!c || n != sizeof(AiConfig)) return E_INVALIDARG;
    if (!op) return readAi(*c);
    if (!c->valid()) return E_INVALIDARG;
    if (op == 2) return S_OK;
    AiConfig previous;
    if (FAILED(readAi(previous))) previous = {};
    auto err = RegSetKeyValueW(HKEY_LOCAL_MACHINE, outputKey, L"RvmQuality", REG_DWORD,
                               &c->quality, sizeof(DWORD));
    if (err) return HRESULT_FROM_WIN32(err);
    err = RegSetKeyValueW(HKEY_LOCAL_MACHINE, outputKey, L"AiV1", REG_BINARY, c, aiV1Size);
    if (err)
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, outputKey, L"RvmQuality", REG_DWORD,
                        &previous.quality, sizeof(DWORD));
    return HRESULT_FROM_WIN32(err);
}
extern "C" int kiyo_ai_status(kiyo::AiStats *s, size_t n)
{
    if (!s || n != sizeof(*s)) return -1;
    if (!kiyo::readStats(*s)) return GetLastError()==ERROR_FILE_NOT_FOUND ? 0 : -1;
    if (s->flags & kiyo::Failed) return -2;
    if (!s->tick) return 2;
    s->tick = GetTickCount64() - s->tick;
    return (s->flags & kiyo::Running) && s->tick < 800 ? 1 : 3;
}
extern "C" HRESULT kiyo_cover(Cover *c, size_t n, int write)
{
    if (n != sizeof(Cover) || !c || c->name[259])
        return E_INVALIDARG;
    if (write)
        return HRESULT_FROM_WIN32(
            RegSetKeyValueW(HKEY_LOCAL_MACHINE, outputKey, L"Cover", REG_BINARY, c, n));
    *c = selectedCover();
    return S_OK;
}

// Only the interactive application decodes the file chosen by the user.
// The Frame Server gets a fixed-size NV12 image under a generated GUID.
static HRESULT prepare(const wchar_t *path, Cover *cover, int *png)
{
    ComPtr<IWICImagingFactory> wic;
    TRY(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&wic)));
    ComPtr<IWICBitmapDecoder> decoder;
    TRY(wic->CreateDecoderFromFilename(path, nullptr, GENERIC_READ, WICDecodeMetadataCacheOnDemand,
                                       &decoder));
    GUID format{};
    TRY(decoder->GetContainerFormat(&format));
    if (format != GUID_ContainerFormatPng && format != GUID_ContainerFormatJpeg)
        return E_INVALIDARG;
    *png = format == GUID_ContainerFormatPng;
    ComPtr<IWICBitmapFrameDecode> frame;
    TRY(decoder->GetFrame(0, &frame));
    UINT w = 0, h = 0;
    TRY(frame->GetSize(&w, &h));
    if (!w || !h || UINT64(w) * h > 64000000)
        return E_INVALIDARG;
    double scale = std::min(1920. / w, 1080. / h);
    UINT sw = std::clamp(UINT(w * scale + .5), 1u, 1920u),
         sh = std::clamp(UINT(h * scale + .5), 1u, 1080u);
    ComPtr<IWICBitmapScaler> scaler;
    TRY(wic->CreateBitmapScaler(&scaler));
    TRY(scaler->Initialize(frame.Get(), sw, sh, WICBitmapInterpolationModeFant));
    ComPtr<IWICFormatConverter> converter;
    TRY(wic->CreateFormatConverter(&converter));
    TRY(converter->Initialize(scaler.Get(), GUID_WICPixelFormat32bppPRGBA, WICBitmapDitherTypeNone,
                              nullptr, 0, WICBitmapPaletteTypeCustom));
    std::vector<BYTE> rgba(1920 * 1080 * 4), nv(stillSize);
    UINT off = ((1080 - sh) / 2 * 1920 + (1920 - sw) / 2) * 4;
    TRY(converter->CopyPixels(nullptr, 1920 * 4, UINT(rgba.size()) - off, rgba.data() + off));
    for (int y = 0; y < 1080; y += 2)
        for (int x = 0; x < 1920; x += 2)
        {
            int u = 0, v = 0;
            for (int j : {0, 1, 1920, 1921})
            {
                int i = y * 1920 + x + j;
                auto p = rgba.data() + 4 * i;
                auto color = rgb(p[0], p[1], p[2]);
                nv[i] = BYTE(color.y);
                u += color.u;
                v += color.v;
            }
            int uv = (1080 + y / 2) * 1920 + x;
            nv[uv] = BYTE((u + 2) / 4);
            nv[uv + 1] = BYTE((v + 2) / 4);
        }
    TRY(CoCreateGuid(&cover->id));
    auto filePath = stillPath(cover->id);
    auto base = wcsrchr(path, L'\\');
    wcsncpy_s(cover->name, base ? base + 1 : path, _TRUNCATE);
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(L"D:P(A;;GA;;;BA)(A;;GR;;;LS)(A;;GA;;;SY)",
                                                              SDDL_REVISION_1, &sd, nullptr))
        return HRESULT_FROM_WIN32(GetLastError());
    SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
    HANDLE file =
        CreateFileW(filePath.c_str(), GENERIC_WRITE, 0, &sa, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
    DWORD err = GetLastError();
    LocalFree(sd);
    if (file == INVALID_HANDLE_VALUE)
        return HRESULT_FROM_WIN32(err);
    DWORD written = 0;
    bool ok = WriteFile(file, nv.data(), stillSize, &written, nullptr) && written == stillSize;
    CloseHandle(file);
    if (!ok)
    {
        DeleteFileW(filePath.c_str());
        return E_FAIL;
    }
    return S_OK;
}
extern "C" HRESULT kiyo_pick_cover(Cover *c, size_t size, WCHAR *path, int *png)
try
{
    if (size != sizeof(*c))
        return E_INVALIDARG;
    OPENFILENAMEW dialog{};
    dialog.lStructSize = sizeof(dialog);
    dialog.hwndOwner = GetActiveWindow();
    dialog.lpstrFilter = L"PNG, JPEG\0*.png;*.jpg;*.jpeg\0";
    dialog.lpstrFile = path;
    dialog.nMaxFile = 4096;
    dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
    if (!GetOpenFileNameW(&dialog))
        return S_FALSE;
    HRESULT init = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    struct Balance
    {
        bool ok;
        ~Balance()
        {
            if (ok)
                CoUninitialize();
        }
    } balance{SUCCEEDED(init)};
    return prepare(path, c, png);
}
catch (...)
{
    return E_FAIL;
}
