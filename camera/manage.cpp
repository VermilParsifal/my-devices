#include "binding.h"
HRESULT setupKiyoPort(const wchar_t *expected, bool apply);

static HRESULT provision(bool apply)
{
    ComPtr<IMFActivate> physical;
    std::wstring link;
    TRY(findCamera(true, &physical, link));
    physical.Reset();
    const HRESULT state = setupKiyoPort(link.c_str(), false);
    TRY(state);
    const wchar_t *names[] = {title, L"Virtual Kiyo 2", L"Virtual Kiyo 3"};
    bool missing[3]{}, created[3]{};
    for (int i = 0; i < 3; ++i)
    {
        ComPtr<IMFActivate> a;
        std::wstring path;
        HRESULT hr = findCamera(false, &a, path, names[i]);
        missing[i] = hr == HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
        if (!missing[i] && FAILED(hr))
            return hr;
    }
    const auto old = previousBinding();
    const bool same = !_wcsicmp(old.c_str(), link.c_str());
    const bool complete = !missing[0] && !missing[1] && !missing[2];
    if (!same && !missing[0])
        return HRESULT_FROM_WIN32(ERROR_REVISION_MISMATCH);
    if (!apply)
    {
        printf("sensor=%d outputs=%d bound=%d mirrors=%d\n", state == S_OK,
               3 - missing[0] - missing[1] - missing[2], same, mirrorsEnabled());
        return complete && same && mirrorsEnabled() && state == S_OK ? S_OK : S_FALSE;
    }
    if (same && complete && mirrorsEnabled() && state == S_OK)
        return S_OK;
    // Prepare and verify every output before changing the physical category.
    // An existing installation keeps its symbolic links and running clients.
    HRESULT hr = S_OK;
    for (int i = 0; i < 3 && SUCCEEDED(hr); ++i)
    {
        if (!missing[i])
            continue;
        hr = virtualRegistration(link.c_str(), false, names[i]);
        if (SUCCEEDED(hr))
        {
            created[i] = true;
            ComPtr<IMFActivate> a;
            std::wstring path;
            hr = findCamera(false, &a, path, names[i]);
        }
    }
    const bool priorMirrors = mirrorsEnabled();
    auto setMirrors = [](DWORD value) {
        return HRESULT_FROM_WIN32(RegSetKeyValueW(HKEY_CURRENT_USER, outputKey, L"Mirrors",
                                                  REG_DWORD, &value, sizeof(value)));
    };
    if (SUCCEEDED(hr) && !same)
        hr = rememberBinding(link);
    if (SUCCEEDED(hr) && !priorMirrors)
        hr = setMirrors(1);
    // USB enumeration may still be in progress. Preserve registration for
    // the dashboard's retry, including when Windows vetoed the restart.
    if (SUCCEEDED(hr) && state != S_OK)
    {
        hr = setupKiyoPort(link.c_str(), true);
        if (hr == S_OK && provision(false) != S_OK)
            return 3;
    }
    if (FAILED(hr))
    {
        if (!same)
            rememberBinding(old);
        if (!priorMirrors)
            setMirrors(0);
        for (int i = 2; i >= 0; --i)
            if (created[i])
                virtualRegistration(nullptr, false, names[i]);
    }
    return hr;
}
HRESULT manage(const std::wstring &action)
{
    if (action == L"inspect" || action == L"setup")
        return provision(action == L"setup");
    if (action == L"status")
    {
        ComPtr<IMFActivate> found;
        std::wstring link;
        return findCamera(false, &found, link);
    }
    if (action == L"list")
    {
        for (bool sensor : {false, true})
        {
            std::vector<ComPtr<IMFActivate>> list;
            TRY(devices(list, sensor));
            for (auto &a : list)
            {
                WCHAR link[2048]{}, name[512]{};
                a->GetString(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, link, 2048,
                             nullptr);
                a->GetString(MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, name, 512, nullptr);
                if (isKiyo(link) || wcsstr(name, title) || wcsstr(name, L"my-devices Camera"))
                    wprintf(L"%ls %ls %ls\n", sensor ? L"sensor" : L"video", name, link);
            }
        }
        return S_OK;
    }
    if (action == L"mirrors" || action == L"remove-mirrors")
    {
        DWORD enable = action == L"mirrors";
        auto link = previousBinding();
        if (enable && !isKiyo(link.c_str()))
            return E_INVALIDARG;
        HRESULT hr = mirrors(enable ? link.c_str() : nullptr);
        if (FAILED(hr))
        {
            if (enable)
                mirrors(nullptr);
            return hr;
        }
        return HRESULT_FROM_WIN32(RegSetKeyValueW(HKEY_CURRENT_USER, outputKey, L"Mirrors", REG_DWORD,
                                                  &enable, sizeof(enable)));
    }
    const bool legacy = action == L"remove-legacy";
    if (action != L"install" && action != L"remove" && !legacy)
        return E_INVALIDARG;
    if (legacy)
        return virtualRegistration(nullptr, true);
    if (action == L"remove")
    {
        if (mirrorsEnabled())
            TRY(manage(L"remove-mirrors"));
        TRY(virtualRegistration(nullptr));
        return rememberBinding(L"disabled");
    }
    ComPtr<IMFActivate> a;
    std::wstring link;
    TRY(findCamera(true, &a, link));
    return rebind(link, true);
}
int wmain(int argc, wchar_t **argv)
{
    if (argc != 2)
        return 2;
    CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION);
    HRESULT hr = manage(argv[1]);
    printf("Virtual Kiyo %08lx\n", hr);
    MFShutdown();
    CoUninitialize();
    if (FAILED(hr))
        return 1;
    // 0 ready, 1 error, 2 reconnect, 3 intentionally visible, 4 retry binding.
    if (wcscmp(argv[1], L"setup") == 0 || wcscmp(argv[1], L"inspect") == 0)
        return hr == S_OK ? 0 : int(hr) + 1;
    return 0;
}
