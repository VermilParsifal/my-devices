#pragma once
#include "output.h"
#include <shlobj.h>
#include <string>
#include <vector>

namespace kiyo
{
struct Cover
{
    GUID id{};
    wchar_t name[260]{};
};
constexpr DWORD stillSize = 1920 * 1080 * 3 / 2;
inline std::wstring stillPath(GUID guid)
{
    wchar_t key[40]{};
    if (!StringFromGUID2(guid, key, 40))
        return {};
    PWSTR base = nullptr;
    if (FAILED(SHGetKnownFolderPath(FOLDERID_ProgramFiles, 0, nullptr, &base)))
        return {};
    std::wstring path = base;
    CoTaskMemFree(base);
    return path + L"\\my-devices\\Camera\\" + key + L".nv12";
}
inline Cover selectedCover()
{
    Cover c{};
    DWORD n = sizeof(c);
    if (RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, L"Cover", RRF_RT_REG_BINARY, nullptr, &c, &n) ||
        n != sizeof(c) || c.name[259])
        return {};
    return c;
}
inline bool covered()
{
    DWORD value = 0, n = sizeof(value);
    auto result = RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, L"CoverActive", RRF_RT_REG_DWORD, nullptr,
                               &value, &n);
    return result == ERROR_FILE_NOT_FOUND ? false : result || value;
}
struct Still
{
    GUID current{};
    std::vector<BYTE> pixels;
    bool active = false;
    bool available = false;
    void refresh(int w, int h, bool force = false)
    {
        active = force || covered();
        if (!active)
        {
            current = {};
            pixels.clear();
            available = false;
            return;
        }
        load(w, h, selectedCover().id);
    }
    void load(int w, int h, GUID next)
    {
        const size_t size = w * h * 3 / 2;
        if (next == current && pixels.size() == size)
            return;
        std::vector<BYTE> output(size, 128);
        std::fill_n(output.begin(), w * h, 16);
        available = false;
        if (next != GUID_NULL)
        {
            std::vector<BYTE> raw(stillSize);
            auto file = CreateFileW(stillPath(next).c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
                                    OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
            if (file != INVALID_HANDLE_VALUE)
            {
                DWORD read = 0;
                available = ReadFile(file, raw.data(), stillSize, &read, nullptr) && read == stillSize;
                CloseHandle(file);
            }
            if (available)
            {
                if (w == 1920 && h == 1080)
                    output.swap(raw);
                else
                    for (int y = 0; y < h + h / 2; y++)
                        for (int x = 0; x < w; x++)
                        {
                            int sx = x * 1920 / w;
                            if (y >= h)
                                sx = ((x & ~1) * 1920 / w & ~1) + (x & 1);
                            output[y * w + x] = raw[y * 1080 / h * 1920 + sx];
                        }
            }
        }
        current = next;
        pixels.swap(output);
    }
};
} // namespace kiyo
