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
    ComPtr<IMFMediaType> extra;
    if (SUCCEEDED(reader->GetNativeMediaType(video, 1, &extra)))
        return E_UNEXPECTED;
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
    BYTE sample[12] = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11};
    transformNV12(sample, 4, 2, mirrorFlag);
    BYTE expected[12] = {3, 2, 1, 0, 7, 6, 5, 4, 10, 11, 8, 9};
    if (memcmp(sample, expected, 12))
        return 2;
    transformNV12(sample, 4, 2, monoFlag);
    for (int i = 8; i < 12; i++)
        if (sample[i] != 128)
            return 3;
    auto [h, f] = formats[outputSettings() & 3];
    HRESULT hr = check(h, f);
    printf("result %08lx\n", hr);
    fflush(stdout);
    MFShutdown();
    CoUninitialize();
    return FAILED(hr);
}
