#define main clients_main
#include "check.cpp"
#undef main
#include "../camera/effects.h"
#include <psapi.h>
#include <pdh.h>
#include <pdhmsg.h>
#include <chrono>
#include <map>
#include <cstring>
using Clock = std::chrono::steady_clock;
double ms(Clock::time_point t)
{
    return std::chrono::duration<double, std::milli>(Clock::now() - t).count();
}
HRESULT client(int id, int seconds)
{
    auto [h, f] = formats[outputSettings() & 3];
    Client c;
    auto boot = Clock::now();
    TRY(c.open(false, h, f, false, id == 2 ? L"Virtual Kiyo 2" : id == 3 ? L"Virtual Kiyo 3" : title));
    TRY(c.read());
    ComPtr<IMFMediaType> type;
    TRY(c.reader->GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM, &type));
    UINT32 x, y, num, den;
    GUID g;
    TRY(MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &x, &y));
    TRY(type->GetGUID(MF_MT_SUBTYPE, &g));
    TRY(MFGetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, &num, &den));
    if (y != h || x != y * 16 / 9 || g != MFVideoFormat_NV12 || num != den * f)
        return E_INVALIDARG;
    printf("ready,%u,%u,%.1f\n", h, f, ms(boot));
    fflush(stdout);
    auto start = Clock::now(), last = start;
    std::vector<BYTE> prev(x * y * 3 / 2);
    int frame = 0;
    while (ms(start) < 1000 * seconds)
    {
        DWORD flags = 0;
        ComPtr<IMFSample> s;
        TRY(c.reader->ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, nullptr, &flags, nullptr, &s));
        if (!s)
            return E_UNEXPECTED;
        auto now = Clock::now();
        double elapsed = ms(start), gap = ms(last);
        last = now;
        ComPtr<IMFMediaBuffer> b;
        TRY(s->ConvertToContiguousBuffer(&b));
        BYTE *d;
        DWORD n;
        TRY(b->Lock(&d, nullptr, &n));
        if (n != prev.size())
        {
            b->Unlock();
            return E_UNEXPECTED;
        }
        bool same = frame && !memcmp(prev.data(), d, n);
        memcpy(prev.data(), d, n);
        b->Unlock();
        printf("%llu,%.3f,%.3f,%d\n", GetTickCount64(), elapsed, gap, int(same));
        if (++frame % 30 == 0)
            fflush(stdout);
    }
    return S_OK;
}
double fileTime(FILETIME f)
{
    ULARGE_INTEGER a;
    a.LowPart = f.dwLowDateTime;
    a.HighPart = f.dwHighDateTime;
    return a.QuadPart / 1e7;
}
int monitor(int argc, char **args)
{
    PDH_HQUERY query{};
    PDH_HCOUNTER gpu{};
    PdhOpenQueryW(nullptr, 0, &query);
    auto error = PdhAddEnglishCounterW(query, LR"(\GPU Engine(*)\Utilization Percentage)", 0, &gpu);
    std::map<int, HANDLE> handles;
    for (int i = 3; i < argc; i++)
    {
        int id = atoi(args[i]);
        handles[id] = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, FALSE, id);
        if (!handles[id])
            handles[id] = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, id);
    }
    printf("tick,pid,cpu,mem,gpu,sys,idle,ai\n");
    for (int i = 0; i <= atoi(args[2]); i++)
    {
        if (i)
            Sleep(980);
        PdhCollectQueryData(query);
        std::map<int, double> g;
        DWORD bytes = 0, count = 0;
        if (!error &&
            PdhGetFormattedCounterArrayW(gpu, PDH_FMT_DOUBLE, &bytes, &count, nullptr) == PDH_MORE_DATA)
        {
            std::vector<BYTE> buf(bytes);
            auto items = (PDH_FMT_COUNTERVALUE_ITEM_W *)buf.data();
            if (!PdhGetFormattedCounterArrayW(gpu, PDH_FMT_DOUBLE, &bytes, &count, items))
                for (DWORD j = 0; j < count; j++)
                {
                    auto name = items[j].szName;
                    int pid = 0;
                    if (swscanf_s(name, L"pid_%d_", &pid) == 1 && wcsstr(name, L"engtype_3D") &&
                        items[j].FmtValue.CStatus <= 1)
                        g[pid] += items[j].FmtValue.doubleValue;
                }
        }
        FILETIME a, k, u, b;
        GetSystemTimes(&a, &k, &u);
        double sys = fileTime(k) + fileTime(u), idle = fileTime(a);
        auto tick = GetTickCount64();
        auto evt = OpenEventW(SYNCHRONIZE, FALSE, LR"(Global\MyDevicesKiyoAI-0E03)");
        bool active = evt && WaitForSingleObject(evt, 0) == WAIT_OBJECT_0;
        if (evt)
            CloseHandle(evt);
        for (auto [id, p] : handles)
        {
            if (!p || !GetProcessTimes(p, &a, &b, &k, &u))
                continue;
            PROCESS_MEMORY_COUNTERS_EX2 m{};
            m.cb = sizeof(m);
            GetProcessMemoryInfo(p, (PROCESS_MEMORY_COUNTERS *)&m, sizeof(m));
            printf("%llu,%d,%.5f,%.2f,%.3f,%.4f,%.4f,%d\n", tick, id, fileTime(k) + fileTime(u),
                   m.PrivateWorkingSetSize / 1048576., g.count(id) ? g[id] : -1, sys, idle, active);
        }
        fflush(stdout);
    }
    return 0;
}
int main(int argc, char **args)
{
    if (argc < 3)
        return 1;
    if (!strcmp(args[1], "mon"))
        return monitor(argc, args);
    CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION);
    HRESULT hr = client(atoi(args[1]), atoi(args[2]));
    printf("hr,%08lx\n", hr);
    MFShutdown();
    CoUninitialize();
    return FAILED(hr);
}
