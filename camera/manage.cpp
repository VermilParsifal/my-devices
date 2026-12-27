#include "common.h"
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
    const bool legacy = action == L"remove-legacy";
    if (action != L"install" && action != L"remove" && !legacy)
        return E_INVALIDARG;
    ComPtr<IMFVirtualCamera> camera;
    TRY(MFCreateVirtualCamera(MFVirtualCameraType_SoftwareCameraSource, MFVirtualCameraLifetime_System,
                              MFVirtualCameraAccess_CurrentUser, legacy ? L"my-devices Camera" : title,
                              id, nullptr, 0, &camera));
    HRESULT hr;
    if (action == L"remove" || legacy)
        hr = camera->Remove();
    else
    {
        ComPtr<IMFActivate> a;
        std::wstring link;
        hr = findCamera(true, &a, link);
        if (SUCCEEDED(hr))
            hr = camera->SetString(clsid, link.c_str());
        if (SUCCEEDED(hr))
            hr = camera->AddDeviceSourceInfo(link.c_str());
        if (SUCCEEDED(hr))
            hr = camera->Start(nullptr);
    }
    camera->Shutdown();
    return hr;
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
