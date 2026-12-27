#include "common.h"
HRESULT manage(const std::wstring &action)
{
    if (action == L"status")
    {
        ComPtr<IMFActivate> found;
        std::wstring link;
        return findCamera(false, &found, link);
    }
    if (action != L"install" && action != L"remove")
        return E_INVALIDARG;
    ComPtr<IMFVirtualCamera> camera;
    TRY(MFCreateVirtualCamera(MFVirtualCameraType_SoftwareCameraSource, MFVirtualCameraLifetime_System,
                              MFVirtualCameraAccess_CurrentUser, title, id, nullptr, 0, &camera));
    HRESULT hr;
    if (action == L"remove")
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
    printf("my-devices camera %08lx\n", hr);
    MFShutdown();
    CoUninitialize();
    return FAILED(hr);
}
