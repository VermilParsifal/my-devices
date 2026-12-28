#pragma once
#include "../cover.h"

namespace kiyo
{
struct AiConfig
{
    DWORD version = 1, mode = 0, blur = 50, rgb = 0x00b140;
    DWORD zoom = 0, speed = 40, light = 0, away = 0;
    Cover background{};
    // Keep the V1 registry blob readable by older clients.
    DWORD quality = 1;
    bool valid() const
    {
        return version == 1 && quality <= 2 && mode <= 3 && blur <= 100 && rgb <= 0xffffff && zoom <= 100 &&
               speed <= 100 && light <= 100 && away <= 60 && !background.name[259] &&
               (mode != 2 || background.id != GUID_NULL);
    }
    bool active() const
    {
        return mode || zoom || light || away;
    }
};
constexpr DWORD aiV1Size = offsetof(AiConfig, quality);
static_assert(aiV1Size == 568 && sizeof(AiConfig) == 572);
inline HRESULT readAi(AiConfig &c)
{
    DWORD n = aiV1Size;
    auto e = RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, L"AiV1",
                          RRF_RT_REG_BINARY | RRF_SUBKEY_WOW6464KEY, nullptr, &c, &n);
    if (e == ERROR_FILE_NOT_FOUND)
    {
        c = {};
        e = ERROR_SUCCESS;
        n = aiV1Size;
    }
    if (e)
        return HRESULT_FROM_WIN32(e);
    DWORD size = sizeof(DWORD);
    DWORD level = 1;
    if (RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, L"RvmQuality",
                     RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY, nullptr, &level, &size) != ERROR_SUCCESS ||
        level > 2)
        level = 1;
    c.quality = level;
    return n == aiV1Size && c.valid() ? S_OK : E_INVALIDARG;
}
} // namespace kiyo
