// ABI of TranslucentTB 2026.4 ExplorerTAP, API v4. See docs/taskbar.md.
// All calls, including release, are serialized on the appearance worker.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <unknwn.h>
#include <dwmapi.h>
#include <string>

struct __declspec(uuid("5bcf9150-c28a-4ef2-913c-4c3ea2f5ead0")) Appearance : IUnknown {
    virtual HRESULT STDMETHODCALLTYPE SetTaskbarAppearance(HWND, int, UINT) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetTaskbarBlur(HWND, UINT, float) = 0;
    virtual HRESULT STDMETHODCALLTYPE ReturnTaskbarToDefaultAppearance(HWND) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetTaskbarBorderVisibility(HWND, BOOL) = 0;
    virtual HRESULT STDMETHODCALLTYPE RestoreAllTaskbarsToDefault() = 0;
    virtual HRESULT STDMETHODCALLTYPE RestoreAllTaskbarsToDefaultWhenProcessDies(DWORD) = 0;
};

static DWORD owner(HWND window) {
    DWORD id = 0;
    if (window) GetWindowThreadProcessId(window, &id);
    return id;
}

extern "C" HRESULT panel_connect(const wchar_t *path, Appearance **out) {
    const HWND bar = FindWindowW(L"Shell_TrayWnd", nullptr);
    if (!owner(bar) || owner(bar) != owner(GetShellWindow())) return E_PENDING;
    // The caller verifies the pinned binary and holds its file open.
    // Retain the COM proxy module until the process exits.
    static HMODULE tap = LoadLibraryExW(path, nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!tap) return HRESULT_FROM_WIN32(ERROR_MOD_NOT_FOUND);
    using Connect = HRESULT (*)(HWND, REFIID, void **);
    auto connect = reinterpret_cast<Connect>(GetProcAddress(tap, "InjectExplorerTAP"));
    if (!connect) return E_NOINTERFACE;
    HRESULT result = connect(bar, IID_PPV_ARGS(out));
    if (FAILED(result)) return result;
    result = (*out)->RestoreAllTaskbarsToDefaultWhenProcessDies(GetCurrentProcessId());
    if (FAILED(result)) {
        (*out)->Release();
        *out = nullptr;
    }
    return result;
}

extern "C" HRESULT panel_appearance(Appearance *service, HWND bar, int mode, UINT tint, float radius, BOOL line) {
    if (!owner(bar) || owner(bar) != owner(GetShellWindow())) return E_PENDING;
    HRESULT hr;
    switch (mode) {
        case 0: hr = service->ReturnTaskbarToDefaultAppearance(bar); break;
        case 1: hr = service->SetTaskbarAppearance(bar, 1, tint | 0xff000000); break;
        case 2: hr = service->SetTaskbarAppearance(bar, 1, tint); break;
        case 3: hr = service->SetTaskbarBlur(bar, tint, radius / 3.f); break;
        case 4: hr = service->SetTaskbarAppearance(bar, 0, tint); break;
        default: return E_INVALIDARG;
    }
    return FAILED(hr) ? hr : service->SetTaskbarBorderVisibility(bar, line);
}
extern "C" void panel_disconnect(Appearance *service, BOOL restore) {
    if (restore) service->RestoreAllTaskbarsToDefault();
    service->Release();
}

#include <shellapi.h>
extern "C" HANDLE launch_dashboard(const wchar_t *exe, const wchar_t *args) {
    SHELLEXECUTEINFOW info{};
    info.cbSize = sizeof(info);
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = L"runas";
    info.lpFile = exe;
    info.lpParameters = args;
    info.nShow = SW_SHOWNORMAL;
    return ShellExecuteExW(&info) ? info.hProcess : nullptr;
}

extern "C" BOOL taskbar_cloaked(HWND h) {
    DWORD value = 0;
    return SUCCEEDED(DwmGetWindowAttribute(h, DWMWA_CLOAKED, &value, sizeof(value))) && value;
}
extern "C" BOOL taskbar_saving() {
    SYSTEM_POWER_STATUS power{};
    return GetSystemPowerStatus(&power) && (power.SystemStatusFlag & 1);
}
