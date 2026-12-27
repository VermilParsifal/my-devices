#include "common.h"
struct Client
{
    ComPtr<IMFMediaSource> source;
    ComPtr<IMFSourceReader> reader;
    ~Client()
    {
        if (source)
            source->Shutdown();
    }
    HRESULT open(bool physical, UINT32 height, UINT32 rate, bool shared = false,
                 const std::wstring &name = title)
    {
        ComPtr<IMFActivate> a;
        std::wstring path;
        TRY(findCamera(physical, &a, path, name));
        if (shared)
            TRY(a->SetUINT32(MF_DEVSOURCE_ATTRIBUTE_FRAMESERVER_SHARE_MODE, 1));
        TRY(a->ActivateObject(IID_PPV_ARGS(&source)));
        TRY(MFCreateSourceReaderFromMediaSource(source.Get(), nullptr, &reader));
        if (shared)
            return S_OK;
        for (DWORD i = 0;; i++)
        {
            ComPtr<IMFMediaType> type;
            TRY(reader->GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM, i, &type));
            GUID g{};
            UINT32 w, h, f, d;
            TRY(type->GetGUID(MF_MT_SUBTYPE, &g));
            TRY(MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &w, &h));
            TRY(MFGetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, &f, &d));
            if (g == MFVideoFormat_NV12 && h == height && w == height * 16 / 9 && f == rate * d)
            {
                return reader->SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM, nullptr,
                                                   type.Get());
            }
        }
    }
    HRESULT read()
    {
        for (int i = 0; i < 10; i++)
        {
            DWORD flags = 0;
            ComPtr<IMFSample> sample;
            TRY(reader->ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, nullptr, &flags, nullptr,
                                   &sample));
            if (sample)
            {
                DWORD size = 0;
                TRY(sample->GetTotalLength(&size));
                return size ? S_OK : E_FAIL;
            }
        }
        return E_FAIL;
    }
};
HRESULT test(bool physical, int height, int fps, bool reverse)
{
    Client a;
    TRY(a.open(physical, height, fps, reverse));
    TRY(a.read());
    puts("client 1 streaming");
    fflush(stdout);
    {
        Client b;
        TRY(b.open(physical, height, fps, !reverse));
        TRY(b.read());
        puts("client 2 streaming");
        fflush(stdout);
        auto start = GetTickCount64();
        for (int i = 0; i < 60; i++)
        {
            TRY(a.read());
            if (i % 10 == 0)
                TRY(b.read());
        }
        printf("60 reads in %llu ms, 6 slow reads\n", GetTickCount64() - start);
    }
    TRY(a.read());
    puts("client 1 resumed");
    return S_OK;
}
HRESULT independent()
{
    auto [height, rate] = formats[outputSettings() & 3];
    Client third;
    {
        Client second;
        {
            Client first;
            TRY(first.open(false, height, rate));
            TRY(first.read());
            puts("first active");
            fflush(stdout);
            TRY(second.open(false, height, rate, false, L"Virtual Kiyo 2"));
            TRY(second.read());
            puts("second active");
            fflush(stdout);
            TRY(third.open(false, height, rate, false, L"Virtual Kiyo 3"));
            TRY(third.read());
            puts("third active");
            fflush(stdout);
            for (int i = 0; i < 60; i++)
            {
                TRY(first.read());
                TRY(second.read());
                TRY(third.read());
            }
        }
        for (int i = 0; i < 15; i++)
        {
            TRY(second.read());
            TRY(third.read());
        }
    }
    for (int i = 0; i < 15; i++)
        TRY(third.read());
    puts("three controllers OK; remaining outputs survived");
    return S_OK;
}
// Observe one already-open stream across a real lock or USB cycle.
// Only transitions and counts are printed. The previous sample is compared only in memory.
HRESULT recovery(int output, int seconds)
{
    if (output < 1 || output > 3 || seconds < 1 || seconds > 180)
        return E_INVALIDARG;
    auto [height, rate] = formats[outputSettings() & 3];
    Client client;
    TRY(client.open(false, height, rate, false,
                    output == 1 ? title : output == 2 ? L"Virtual Kiyo 2" : L"Virtual Kiyo 3"));
    const DWORD y = height * 16 / 9 * height;
    const auto start = GetTickCount64();
    int previous = -1, count = 0, phase = 0;
    std::vector<BYTE> last(y * 3 / 2);
    unsigned changes = 0, resumed = 0;
    while (GetTickCount64() - start < seconds * 1000ULL)
    {
        DWORD flags = 0;
        ComPtr<IMFSample> sample;
        TRY(client.reader->ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, nullptr, &flags,
                                      nullptr, &sample));
        if (flags & (MF_SOURCE_READERF_ERROR | MF_SOURCE_READERF_ENDOFSTREAM))
            return E_FAIL;
        if (!sample)
            continue;
        ComPtr<IMFMediaBuffer> data;
        TRY(sample->ConvertToContiguousBuffer(&data));
        DWORD size;
        BYTE *p;
        TRY(data->Lock(&p, nullptr, &size));
        bool black = size == y * 3 / 2 &&
                     std::all_of(p, p + y, [](BYTE v) { return v == 16; }) &&
                     std::all_of(p + y, p + size, [](BYTE v) { return v == 128; });
        if (size == last.size() && !black && phase == 3)
        {
            if (resumed && memcmp(p, last.data(), size))
                ++changes;
            memcpy(last.data(), p, size);
            ++resumed;
        }
        TRY(data->Unlock());
        if (size != y * 3 / 2)
            return MF_E_INVALIDMEDIATYPE;
        if (previous != int(black))
        {
            previous = black;
            printf("%llu ms %s frame %d\n", GetTickCount64() - start,
                   black ? "black" : "nonblack", count);
            fflush(stdout);
            if (phase < 3 && black == (phase == 1))
                ++phase;
        }
        ++count;
        if (phase == 3 && resumed >= rate * 15)
        {
            printf("resumed %u frames, %u changes\n", resumed, changes);
            return changes ? S_OK : E_FAIL;
        }
    }
    return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
}
int main(int argc, char **argv)
{
    CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION);
    const bool recover = argc == 4 && !strcmp(argv[1], "recovery");
    if (recover || (argc == 2 && std::string(argv[1]) == "independent"))
    {
        auto hr = recover ? recovery(atoi(argv[2]), atoi(argv[3])) : independent();
        printf("result %08lx\n", hr);
        MFShutdown();
        CoUninitialize();
        return FAILED(hr);
    }
    auto [height, fps] = formats[outputSettings() & 3];
    HRESULT hr = test(argc > 1 && !strcmp(argv[1], "physical"), argc > 2 ? atoi(argv[2]) : height,
                      argc > 3 ? atoi(argv[3]) : fps, argc > 4);
    printf("result %08lx\n", hr);
    MFShutdown();
    CoUninitialize();
    return FAILED(hr);
}
