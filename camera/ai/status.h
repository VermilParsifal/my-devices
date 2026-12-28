#pragma once
#include <windows.h>
#include <sddl.h>
namespace kiyo
{
// Read-only for the elevated UI. No image data or face coordinates are published.
constexpr auto statsName = LR"(Global\MyDevicesKiyoAIStats-0E03-v1)";
enum AiFlags : DWORD
{
    MaskLoaded = 1,
    FaceLoaded = 2,
    FaceFound = 4,
    AutoCover = 8,
    Failed = 16,
    Running = 32,
    BodyHeld = 64,
    PalmLoaded = 128,
    PalmFound = 256,
    TorsoFound = 512
};
struct AiStats
{
    ULONGLONG tick;
    DWORD flags, jobs, micros, zoom, maskPixels, removedPixels;
};
struct Page
{
    volatile LONG sequence;
    AiStats stats;
};
struct StatsWriter
{
    HANDLE file = nullptr;
    Page *page = nullptr;
    StatsWriter()
    {
        PSECURITY_DESCRIPTOR sd = nullptr;
        if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
                L"D:P(A;;GA;;;LS)(A;;GA;;;SY)(A;;GR;;;BA)", SDDL_REVISION_1, &sd, nullptr))
            return;
        SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
        file =
            CreateFileMappingW(INVALID_HANDLE_VALUE, &sa, PAGE_READWRITE, 0, sizeof(Page), statsName);
        LocalFree(sd);
        if (file)
            page = static_cast<Page *>(MapViewOfFile(file, FILE_MAP_WRITE, 0, 0, sizeof(Page)));
    }
    StatsWriter(const StatsWriter &) = delete;
    void publish(AiStats s)
    {
        if (!page)
            return;
        InterlockedIncrement(&page->sequence);
        page->stats = s;
        InterlockedIncrement(&page->sequence);
    }
    ~StatsWriter()
    {
        publish({});
        if (page)
            UnmapViewOfFile(page);
        if (file)
            CloseHandle(file);
    }
};
inline bool readStats(AiStats &s)
{
    auto f = OpenFileMappingW(FILE_MAP_READ, FALSE, statsName);
    if (!f)
        return false;
    auto p = static_cast<const Page *>(MapViewOfFile(f, FILE_MAP_READ, 0, 0, sizeof(Page)));
    bool ok = false;
    if (p)
    {
        for (int i = 0; i < 5; i++)
        {
            LONG before = p->sequence;
            if (before & 1)
                continue;
            MemoryBarrier();
            auto snapshot = p->stats;
            MemoryBarrier();
            if (before == p->sequence)
            {
                s = snapshot;
                ok = true;
                break;
            }
        }
        UnmapViewOfFile(p);
    }
    CloseHandle(f);
    return ok;
}
} // namespace kiyo
