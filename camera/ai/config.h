#pragma once
#include "../cover.h"

namespace kiyo
{
struct AiConfig
{
    DWORD version = 1, mode = 0, blur = 50, rgb = 0x00b140;
    DWORD zoom = 0, speed = 40, light = 0, away = 0;
    Cover background{};
    bool valid() const
    {
        return version == 1 && mode <= 3 && blur <= 100 && rgb <= 0xffffff && zoom <= 100 &&
               speed <= 100 && light <= 100 && away <= 60 && !background.name[259] &&
               (mode != 2 || background.id != GUID_NULL);
    }
    bool active() const
    {
        return mode || zoom || light || away;
    }
};
static_assert(sizeof(AiConfig) == 568);
inline HRESULT readAi(AiConfig &c)
{
    DWORD n = sizeof(c);
    auto e = RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, L"AiV1",
                          RRF_RT_REG_BINARY | RRF_SUBKEY_WOW6464KEY, nullptr, &c, &n);
    if (e == ERROR_FILE_NOT_FOUND)
    {
        c = {};
        return S_OK;
    }
    if (e)
        return HRESULT_FROM_WIN32(e);
    return n == sizeof(c) && c.valid() ? S_OK : E_INVALIDARG;
}
} // namespace kiyo
