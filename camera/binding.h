#pragma once
#include "common.h"

inline HRESULT virtualRegistration(const wchar_t *link, bool legacy = false, const wchar_t *name = title)
{
    ComPtr<IMFVirtualCamera> camera;
    TRY(MFCreateVirtualCamera(MFVirtualCameraType_SoftwareCameraSource, MFVirtualCameraLifetime_System,
                              MFVirtualCameraAccess_CurrentUser, legacy ? L"my-devices Camera" : name,
                              id, nullptr, 0, &camera));
    HRESULT hr = S_OK;
    if (!link)
        hr = camera->Remove();
    else
    {
        hr = camera->SetString(clsid, link);
        // Only the primary has an OS-level hardware association. Associating
        // every output makes Windows preempt the other controllers.
        if (SUCCEEDED(hr) && !wcscmp(name, title))
            hr = camera->AddDeviceSourceInfo(link);
        if (SUCCEEDED(hr))
            hr = camera->Start(nullptr);
    }
    camera->Shutdown();
    return hr;
}

inline HRESULT mirrors(const wchar_t *link)
{
    HRESULT second = virtualRegistration(link, false, L"Virtual Kiyo 2");
    HRESULT third = virtualRegistration(link, false, L"Virtual Kiyo 3");
    return FAILED(second) ? second : third;
}
inline bool mirrorsEnabled()
{
    DWORD enabled = 0, n = sizeof(enabled);
    return !RegGetValueW(HKEY_CURRENT_USER, outputKey, L"Mirrors", RRF_RT_REG_DWORD, nullptr, &enabled,
                         &n) &&
           enabled;
}
inline HRESULT rememberBinding(const std::wstring &link)
{
    return HRESULT_FROM_WIN32(RegSetKeyValueW(HKEY_CURRENT_USER, outputKey, L"BoundPath", REG_SZ,
                                              link.c_str(), DWORD((link.size() + 1) * sizeof(wchar_t))));
}
inline std::wstring previousBinding()
{
    WCHAR link[2048]{};
    DWORD len = sizeof(link);
    if (RegGetValueW(HKEY_CURRENT_USER, outputKey, L"BoundPath", RRF_RT_REG_SZ, nullptr, link, &len))
        return {};
    return link;
}
inline HRESULT rebind(const std::wstring &link, bool force)
{
    if (!isKiyo(link.c_str()))
        return E_INVALIDARG;
    const auto old = previousBinding();
    ComPtr<IMFActivate> current;
    std::wstring device;
    HRESULT status = findCamera(false, &current, device);
    if (SUCCEEDED(status))
    {
        if (!force && !_wcsicmp(old.c_str(), link.c_str()))
            return S_FALSE;
        current.Reset();
        TRY(virtualRegistration(nullptr));
    }
    else if (status != HRESULT_FROM_WIN32(ERROR_NOT_FOUND))
        return status;
    HRESULT hr = virtualRegistration(link.c_str());
    if (FAILED(hr))
        return hr;
    TRY(findCamera(false, &current, device));
    if (mirrorsEnabled())
    {
        TRY(mirrors(nullptr));
        TRY(mirrors(link.c_str()));
    }
    return rememberBinding(link);
}
