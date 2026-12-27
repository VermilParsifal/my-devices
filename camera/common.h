#pragma once
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <ks.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <mferror.h>
#include <mfvirtualcamera.h>
#include <wrl.h>
#include <string>
#include <vector>
#include <cstdio>
#include "output.h"
using namespace Microsoft::WRL;
#define TRY(expr)                                                                                       \
    do                                                                                                  \
    {                                                                                                   \
        HRESULT result_ = (expr);                                                                       \
        if (FAILED(result_))                                                                            \
            return result_;                                                                             \
    } while (false)
constexpr GUID clsid = {0xe4be680d, 0x13f3, 0x4b56, {0x82, 0xc4, 0x15, 0x79, 0xf2, 0x68, 0xb9, 0x02}};
constexpr auto id = L"{E4BE680D-13F3-4B56-82C4-1579F268B902}";
constexpr auto title = L"Virtual Kiyo";
inline bool isKiyo(const wchar_t *link)
{
    return link && FindStringOrdinal(FIND_FROMSTART, link, -1, LR"(\\?\usb#vid_1532&pid_0e03&mi_00#)",
                                     -1, TRUE) == 0;
}
inline HRESULT devices(std::vector<ComPtr<IMFActivate>> &list, bool sensor = false)
{
    ComPtr<IMFAttributes> attr;
    TRY(MFCreateAttributes(&attr, 1));
    TRY(attr->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                      MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID));
    if (sensor)
        TRY(attr->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_CATEGORY, KSCATEGORY_SENSOR_CAMERA));
    IMFActivate **items = nullptr;
    UINT32 count = 0;
    TRY(MFEnumDeviceSources(attr.Get(), &items, &count));
    for (UINT32 i = 0; i < count; ++i)
    {
        ComPtr<IMFActivate> a;
        a.Attach(items[i]);
        list.push_back(a);
    }
    CoTaskMemFree(items);
    return S_OK;
}
inline HRESULT findCamera(bool physical, IMFActivate **out, std::wstring &link,
                          const std::wstring &wanted = title)
{
    std::vector<ComPtr<IMFActivate>> list;
    TRY(devices(list));
    if (physical)
        TRY(devices(list, true));
    ComPtr<IMFActivate> found;
    for (auto &a : list)
    {
        WCHAR name[512]{}, path[2048]{};
        if (FAILED(a->GetString(MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, name, 512, nullptr)) ||
            FAILED(a->GetString(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, path, 2048,
                                nullptr)))
            continue;
        if (physical ? isKiyo(path)
                     : (wcsstr(path, L"swd#vcamdevapi#") &&
                        (wanted == name || wcsstr(name, (wanted + L" (").c_str()) == name)))
        {
            if (found)
                return HRESULT_FROM_WIN32(ERROR_DUP_NAME);
            found = a;
            link = path;
        }
    }
    return found ? found.CopyTo(out) : HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
}
