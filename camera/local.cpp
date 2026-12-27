#include "common.h"
HRESULT check(int height, int fps)
{
    HMODULE dll = LoadLibraryW(L"kiyo-source.dll");
    if (!dll)
        return HRESULT_FROM_WIN32(GetLastError());
    auto get = reinterpret_cast<decltype(&DllGetClassObject)>(GetProcAddress(dll, "DllGetClassObject"));
    if (!get)
        return E_FAIL;
    ComPtr<IClassFactory> factory;
    TRY(get(clsid, IID_PPV_ARGS(&factory)));
    ComPtr<IMFActivate> a, kiyo;
    std::wstring path;
    TRY(factory->CreateInstance(nullptr, IID_PPV_ARGS(&a)));
    TRY(findCamera(true, &kiyo, path));
    ComPtr<IMFCollection> list;
    TRY(MFCreateCollection(&list));
    TRY(list->AddElement(kiyo.Get()));
    TRY(a->SetString(clsid, path.c_str()));
    TRY(a->SetUnknown(MF_VIRTUALCAMERA_ASSOCIATED_CAMERA_SOURCES, list.Get()));
    ComPtr<IMFMediaSource> source;
    TRY(a->ActivateObject(IID_PPV_ARGS(&source)));
    ComPtr<IMFSourceReader> reader;
    TRY(MFCreateSourceReaderFromMediaSource(source.Get(), nullptr, &reader));
    constexpr auto video = MF_SOURCE_READER_FIRST_VIDEO_STREAM;
    for (int i = 0;; i++)
    {
        ComPtr<IMFMediaType> m;
        TRY(reader->GetNativeMediaType(video, i, &m));
        UINT32 w, h, f, d;
        GUID g{};
        TRY(m->GetGUID(MF_MT_SUBTYPE, &g));
        TRY(MFGetAttributeSize(m.Get(), MF_MT_FRAME_SIZE, &w, &h));
        TRY(MFGetAttributeRatio(m.Get(), MF_MT_FRAME_RATE, &f, &d));
        if (g == MFVideoFormat_NV12 && height == h && fps * d == f)
        {
            TRY(reader->SetCurrentMediaType(video, nullptr, m.Get()));
            break;
        }
    }
    puts("ready");
    fflush(stdout);
    for (int i = 0; i < 15; i++)
    {
        ComPtr<IMFSample> sample;
        DWORD flags = 0;
        TRY(reader->ReadSample(video, 0, nullptr, &flags, nullptr, &sample));
        if (!sample)
            return E_FAIL;
        DWORD size = 0;
        TRY(sample->GetTotalLength(&size));
        if (!i)
        {
            printf("NV12 %dp%d %lu bytes\n", height, fps, size);
            fflush(stdout);
        }
        if (size < height * (height * 16 / 9) * 3 / 2)
            return E_FAIL;
    }
    reader.Reset();
    a->ShutdownObject();
    return S_OK;
}
int main()
{
    CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION);
    HRESULT hr = check(720, 30);
    if (SUCCEEDED(hr))
        hr = check(720, 60);
    if (SUCCEEDED(hr))
        hr = check(1080, 30);
    printf("result %08lx\n", hr);
    fflush(stdout);
    MFShutdown();
    CoUninitialize();
    return FAILED(hr);
}
