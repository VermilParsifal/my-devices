#include "../camera/binding.h"
#include <cfgmgr32.h>
#include <algorithm>

// Check only active camera interfaces. A second Kiyo must never be picked by order.
static HRESULT connected(std::wstring &link, bool &sensor)
{
    link.clear();
    for (bool hidden : {false, true})
    {
        GUID category = hidden ? KSCATEGORY_SENSOR_CAMERA : KSCATEGORY_VIDEO_CAMERA;
        ULONG size = 0;
        if (CM_Get_Device_Interface_List_SizeW(&size, &category, nullptr,
                                               CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS ||
            !size)
            return E_PENDING;
        std::vector<WCHAR> items(size + 1);
        if (CM_Get_Device_Interface_ListW(&category, nullptr, items.data(), size,
                                          CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS)
            return E_PENDING;
        for (auto path = items.data(); *path; path += wcslen(path) + 1)
        {
            if (!isKiyo(path))
                continue;
            if (!link.empty())
                return HRESULT_FROM_WIN32(ERROR_DUP_NAME);
            link = path;
            sensor = hidden;
        }
    }
    return link.empty() ? S_FALSE : S_OK;
}
extern "C" HRESULT kiyo_port(WCHAR *out, DWORD capacity)
{
    std::wstring path;
    bool hidden = false;
    auto hr = connected(path, hidden);
    if (hr != S_OK)
        return hr;
    return wcscpy_s(out, capacity, path.c_str()) ? E_INVALIDARG : S_OK;
}

struct Key
{
    HKEY key = nullptr;
    ~Key()
    {
        if (key)
            RegCloseKey(key);
    }
    HRESULT set(const wchar_t *name, DWORD v)
    {
        return HRESULT_FROM_WIN32(RegSetValueExW(key, name, 0, REG_DWORD, (BYTE *)&v, sizeof(v)));
    }
    LONG get(const wchar_t *name, DWORD &v)
    {
        DWORD n = sizeof(v);
        return RegGetValueW(key, nullptr, name, RRF_RT_REG_DWORD, nullptr, &v, &n);
    }
};
static HRESULT stage(DEVINST dev, const std::wstring &instance)
{
    Key hw, backup;
    if (CM_Open_DevNode_Key(dev, KEY_QUERY_VALUE | KEY_SET_VALUE, 0, RegDisposition_OpenExisting,
                            &hw.key, CM_REGISTRY_HARDWARE) != CR_SUCCESS)
        return E_ACCESSDENIED;
    auto path = std::wstring(outputKey) + L"\\Backup\\" + instance;
    TRY(HRESULT_FROM_WIN32(RegCreateKeyExW(HKEY_LOCAL_MACHINE, path.c_str(), 0, nullptr, 0,
                                           KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY, nullptr,
                                           &backup.key, nullptr)));
    DWORD done = 0, visible = 0;
    if (backup.get(L"KeepVisible", visible) == ERROR_SUCCESS && visible)
        return 2;
    auto names = {L"SensorCameraMode", L"SkipCameraEnumeration"};
    if (backup.get(L"Complete", done) != ERROR_SUCCESS || done != 1)
    {
        for (auto name : names)
        {
            DWORD value = 0;
            auto err = hw.get(name, value);
            if (err == ERROR_SUCCESS)
                TRY(backup.set(name, value));
            else if (err != ERROR_FILE_NOT_FOUND)
                return HRESULT_FROM_WIN32(err);
        }
        TRY(backup.set(L"Complete", 1));
    }
    for (auto name : names)
    {
        auto hr = hw.set(name, 1);
        if (FAILED(hr))
        {
            for (auto original : names)
            {
                DWORD old;
                if (backup.get(original, old) == ERROR_SUCCESS)
                    hw.set(original, old);
                else
                    RegDeleteValueW(hw.key, original);
            }
            return hr;
        }
    }
    return S_OK;
}
static HRESULT switchCategory(const std::wstring &link)
{
    auto end = link.find(L"#{");
    if (end == std::wstring::npos)
        return E_INVALIDARG;
    auto instance = link.substr(4, end - 4);
    std::replace(instance.begin(), instance.end(), L'#', L'\\');
    DEVINST dev, parent;
    if (CM_Locate_DevNodeW(&dev, instance.data(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS ||
        CM_Get_Parent(&parent, dev, 0) != CR_SUCCESS)
        return E_PENDING;
    WCHAR service[128]{};
    ULONG len = sizeof(service);
    if (CM_Get_DevNode_Registry_PropertyW(dev, CM_DRP_SERVICE, nullptr, service, &len, 0) !=
            CR_SUCCESS ||
        _wcsicmp(service, L"usbvideo"))
        return E_NOINTERFACE;
    HRESULT prepared = stage(dev, instance);
    if (prepared != S_OK)
        return prepared;
    // A veto leaves the video interface running. Never force a restart or disable the composite USB
    // device.
    PNP_VETO_TYPE veto{};
    if (CM_Query_And_Remove_SubTreeW(dev, &veto, nullptr, 0, CM_REMOVE_UI_NOT_OK) != CR_SUCCESS)
        return S_FALSE;
    CM_Reenumerate_DevNode(parent, CM_REENUMERATE_NORMAL);
    return S_OK;
}
static HRESULT syncPort(const wchar_t *expected, bool *transitioned = nullptr)
{
    std::wstring path;
    bool hidden = false;
    auto hr = connected(path, hidden);
    if (hr != S_OK || _wcsicmp(expected, path.c_str()))
        return E_PENDING;
    auto old = previousBinding();
    if (old == L"disabled")
        return 3;
    if (old.empty())
    {
        ComPtr<IMFActivate> installed;
        std::wstring link;
        if (FAILED(findCamera(false, &installed, link)))
            return 3;
    }
    bool keepVisible = false;
    if (!hidden)
    {
        hr = switchCategory(path);
        keepVisible = hr == 2;
        if (FAILED(hr))
            return hr;
        if (hr == S_OK)
        {
            if (transitioned)
                *transitioned = true;
            const auto prefix = path.substr(0, path.find(L"#{") + 2);
            for (int i = 0; i < 24; ++i)
            {
                Sleep(250);
                hr = connected(path, hidden);
                if (hr == S_OK && _wcsnicmp(path.c_str(), prefix.c_str(), prefix.size()))
                    return E_PENDING;
                if (hr == S_OK && hidden)
                    break;
            }
            if (hr != S_OK)
                return E_PENDING;
        }
    }
    // Resolve the MF link again after the category change. Never launch a stream here.
    ComPtr<IMFActivate> a;
    std::wstring actual;
    TRY(findCamera(true, &a, actual));
    if (_wcsicmp(actual.c_str(), path.c_str()))
        return E_PENDING;
    a.Reset();
    TRY(rebind(actual, false));
    return hidden ? S_OK : (keepVisible ? 2 : S_FALSE);
}
// The installer owns COM/MF startup. Use the same port checks, backup and
// non-forced category transition as the running application.
HRESULT setupKiyoPort(const wchar_t *expected, bool apply)
{
    std::wstring path;
    bool sensor = false;
    HRESULT hr = connected(path, sensor);
    if (hr != S_OK || _wcsicmp(expected, path.c_str()))
        return FAILED(hr) ? hr : E_PENDING;
    if (!apply)
        return sensor ? S_OK : S_FALSE;
    bool transitioned = false;
    hr = syncPort(expected, &transitioned);
    // Once PnP has accepted the change we must retain the installed source,
    // including on a delayed MF enumeration. The dashboard will retry.
    return transitioned && FAILED(hr) ? 3 : hr;
}
extern "C" HRESULT kiyo_sync_port(const wchar_t *expected)
{
    TRY(CoInitializeEx(nullptr, COINIT_MULTITHREADED));
    auto hr = MFStartup(MF_VERSION);
    if (SUCCEEDED(hr))
    {
        hr = syncPort(expected);
        MFShutdown();
    }
    CoUninitialize();
    return hr;
}
