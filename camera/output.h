#pragma once
#include <algorithm>

// One atomic DWORD, shared by the elevated UI and Windows Frame Server.
constexpr auto outputKey = LR"(SOFTWARE\my-devices\Virtual Kiyo)";
constexpr DWORD mirrorFlag = 4, monoFlag = 8;
constexpr std::pair<UINT32, UINT32> formats[] = {{1080, 30}, {720, 60}, {720, 30}};
inline DWORD outputSettings()
{
    DWORD settings = 0, size = sizeof(settings);
    if (RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, L"Output", RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
                     nullptr, &settings, &size) != ERROR_SUCCESS ||
        (settings & 3) >= 3 || settings > 15)
        return 0;
    return settings;
}
inline HRESULT saveOutput(DWORD value)
{
    if (value > 15 || (value & 3) >= 3)
        return E_INVALIDARG;
    return HRESULT_FROM_WIN32(
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, outputKey, L"Output", REG_DWORD, &value, sizeof(value)));
}
inline void transformNV12(BYTE *p, UINT32 width, UINT32 height, DWORD flags)
{
    if (flags & mirrorFlag)
    {
        for (UINT32 y = 0; y < height; y++)
        {
            auto row = p + y * width;
            std::reverse(row, row + width);
        }
    }
    auto uv = p + width * height;
    if (flags & monoFlag)
        memset(uv, 128, width * height / 2);
    else if (flags & mirrorFlag)
    {
        for (UINT32 y = 0; y < height / 2; y++)
        {
            auto row = uv + y * width;
            for (UINT32 x = 0; x < width / 2; x += 2)
            {
                std::swap(row[x], row[width - x - 2]);
                std::swap(row[x + 1], row[width - x - 1]);
            }
        }
    }
}
