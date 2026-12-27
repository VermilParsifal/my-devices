#pragma once
#include "output.h"
#include <sddl.h>
#include <aclapi.h>

// A short-lived preview surface created by the elevated UI while comparison or local preview is active.
// No full frames or unfiltered data go into shared output samples or the registry.
namespace kiyo
{
struct Preview
{
    volatile LONG busy, ready;
    BYTE pixels[800 * 450 * 3 / 2];
};
struct Surface
{
    HANDLE file = nullptr;
    Preview *view = nullptr;
    ~Surface()
    {
        if (view)
            UnmapViewOfFile(view);
        if (file)
            CloseHandle(file);
    }
    bool map()
    {
        if (file)
            view = static_cast<Preview *>(MapViewOfFile(file, FILE_MAP_WRITE, 0, 0, sizeof(Preview)));
        return view != nullptr;
    }
};
inline std::wstring surfaceName(const GUID &id)
{
    WCHAR text[40]{};
    StringFromGUID2(id, text, 40);
    return std::wstring(L"Global\\my-devices-Kiyo-") + text;
}
struct Compare : Surface
{
    const wchar_t *value = L"Compare";
    GUID id{};
    bool init(const wchar_t *entry = L"Compare")
    {
        value = entry;
        if (FAILED(CoCreateGuid(&id)))
            return false;
        PSECURITY_DESCRIPTOR sd = nullptr;
        if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
                L"O:BAD:P(A;;GA;;;BA)(A;;GA;;;LS)(A;;GA;;;SY)", SDDL_REVISION_1, &sd, nullptr))
            return false;
        SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
        file = CreateFileMappingW(INVALID_HANDLE_VALUE, &sa, PAGE_READWRITE, 0, sizeof(Preview),
                                  surfaceName(id).c_str());
        DWORD error = GetLastError();
        LocalFree(sd);
        if (error == ERROR_ALREADY_EXISTS || !map())
            return false;
        return RegSetKeyValueW(HKEY_LOCAL_MACHINE, outputKey, value, REG_BINARY, &id, sizeof(id)) ==
               ERROR_SUCCESS;
    }
    ~Compare()
    {
        if (view)
        {
            GUID active{};
            DWORD size = sizeof(active);
            if (!RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, value, RRF_RT_REG_BINARY, nullptr, &active,
                              &size) &&
                active == id)
                RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, outputKey, value);
            if (!InterlockedExchange(&view->busy, 1))
                SecureZeroMemory(view->pixels, sizeof(view->pixels));
        }
    }
};

struct Publisher
{
    std::wstring key;
    void refresh(const wchar_t *entry = L"Compare")
    {
        GUID id{};
        DWORD size = sizeof(id);
        if (RegGetValueW(HKEY_LOCAL_MACHINE, outputKey, entry, RRF_RT_REG_BINARY | RRF_SUBKEY_WOW6464KEY,
                         nullptr, &id, &size) == ERROR_SUCCESS &&
            size == sizeof(id))
            key = surfaceName(id);
        else
            key.clear();
    }
    bool connect(Surface &channel)
    {
        if (key.empty())
            return false;

        channel.file = OpenFileMappingW(FILE_MAP_WRITE | READ_CONTROL, FALSE, key.c_str());
        if (!channel.file)
        {
            key.clear();
            return false;
        }
        PSID owner = nullptr;
        PSECURITY_DESCRIPTOR sd = nullptr;
        if (GetSecurityInfo(channel.file, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, &owner, nullptr,
                            nullptr, nullptr, &sd) != ERROR_SUCCESS)
            return false;
        bool allowed = owner && IsWellKnownSid(owner, WinBuiltinAdministratorsSid);
        LocalFree(sd);
        return allowed && channel.map();
    }
    bool privatePreview()
    {
        refresh(L"LocalPreview");
        Surface channel;
        if (connect(channel))
            return true;
        key.clear();
        return false;
    }
    void send(const BYTE *src, int w, int h)
    {
        Surface channel;
        if (!connect(channel))
            return;
        auto v = channel.view;
        if (InterlockedExchange(&v->busy, 1))
            return;
        BYTE *dst = v->pixels;
        for (int y = 0; y < 450; y++)
        {
            auto row = src + (y * h / 450) * w;
            for (int x = 0; x < 800; x++)
                *dst++ = row[x * w / 800];
        }
        for (int y = 0; y < 225; y++)
        {
            auto row = src + (h + y * h / 450) * w;
            for (int x = 0; x < 800; x += 2)
            {
                int i = (x * w / 800) & ~1;
                *dst++ = row[i];
                *dst++ = row[i + 1];
            }
        }
        InterlockedExchange(&v->ready, LONG(GetTickCount() | 1));
        InterlockedExchange(&v->busy, 0);
    }
};
} // namespace kiyo
