#include "binding.h"
HRESULT manage(const std::wstring &action)
{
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
    return FAILED(hr);
}
