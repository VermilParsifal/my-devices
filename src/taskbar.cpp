// Native helpers for my-devices launcher and built-in XAML styling engine. See docs/taskbar.md.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <dwmapi.h>
#include <shellapi.h>
#include <sddl.h>
#include <aclapi.h>
#include <tlhelp32.h>
#include <string>

extern "C" HANDLE launch_dashboard(const wchar_t *exe, const wchar_t *args) {
    SHELLEXECUTEINFOW info{};
    info.cbSize = sizeof(info);
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = L"runas";
    info.lpFile = exe;
    info.lpParameters = args;
    info.nShow = SW_SHOWNORMAL;
    return ShellExecuteExW(&info) ? info.hProcess : nullptr;
}

extern "C" BOOL taskbar_cloaked(HWND h) {
    DWORD value = 0;
    return SUCCEEDED(DwmGetWindowAttribute(h, DWMWA_CLOAKED, &value, sizeof(value))) && value;
}

extern "C" BOOL taskbar_saving() {
    SYSTEM_POWER_STATUS power{};
    return GetSystemPowerStatus(&power) && (power.SystemStatusFlag & 1);
}

extern "C" BOOL taskbar_set_wca(HWND hwnd, int state, int flags, UINT color) {
    if (!hwnd) return FALSE;
    struct AccentPolicy {
        int AccentState;
        int AccentFlags;
        UINT GradientColor;
        int AnimationId;
    };
    struct WindowCompositionAttributeData {
        int Attribute;
        PVOID Data;
        SIZE_T SizeOfData;
    };
    using SetWcaFn = BOOL(WINAPI *)(HWND, WindowCompositionAttributeData *);
    static HMODULE user32 = GetModuleHandleW(L"user32.dll");
    static auto set_wca = user32
        ? reinterpret_cast<SetWcaFn>(GetProcAddress(user32, "SetWindowCompositionAttribute"))
        : nullptr;
    if (!set_wca) return FALSE;
    AccentPolicy pol{state, flags, color, 0};
    WindowCompositionAttributeData data{19 /* WCA_ACCENT_POLICY */, &pol, sizeof(pol)};
    return set_wca(hwnd, &data);
}

// {6F2A74E8-9D1C-4B5A-8E02-5C31B9D4A1F7}
static const CLSID CLSID_ShellStylerTap = {
    0x6f2a74e8, 0x9d1c, 0x4b5a, {0x8e, 0x02, 0x5c, 0x31, 0xb9, 0xd4, 0xa1, 0xf7}
};

extern "C" HRESULT xaml_styler_connect(DWORD pid, const wchar_t *dll_path, const wchar_t *pipe_name) {
    static HMODULE xaml = LoadLibraryExW(L"Windows.UI.Xaml.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!xaml) return HRESULT_FROM_WIN32(GetLastError());
    using InitFn = HRESULT(WINAPI *)(LPCWSTR, DWORD, LPCWSTR, LPCWSTR, CLSID, LPCWSTR);
    static auto init = reinterpret_cast<InitFn>(GetProcAddress(xaml, "InitializeXamlDiagnosticsEx"));
    if (!init) return E_NOINTERFACE;
    return init(L"VisualDiagConnection1", pid, L"C:\\Windows\\System32\\Windows.UI.Xaml.dll",
                dll_path, CLSID_ShellStylerTap, pipe_name);
}

extern "C" HANDLE xaml_styler_create_pipe(const wchar_t *pipe_name) {
    HANDLE token = nullptr;
    std::wstring sddl = L"D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AC)";
    if (OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) {
        DWORD need = 0;
        GetTokenInformation(token, TokenUser, nullptr, 0, &need);
        if (need > 0) {
            std::string buf(need, '\0');
            if (GetTokenInformation(token, TokenUser, buf.data(), need, &need)) {
                auto *user = reinterpret_cast<TOKEN_USER *>(buf.data());
                LPWSTR sid_str = nullptr;
                if (ConvertSidToStringSidW(user->User.Sid, &sid_str) && sid_str) {
                    sddl = L"D:(A;;GA;;;" + std::wstring(sid_str) + L")(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AC)";
                    LocalFree(sid_str);
                }
            }
        }
        CloseHandle(token);
    }
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(), SDDL_REVISION_1, &sd, nullptr)) {
        return INVALID_HANDLE_VALUE;
    }
    SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
    HANDLE pipe = CreateNamedPipeW(
        pipe_name,
        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
        1,
        16384,
        16384,
        0,
        &sa);
    LocalFree(sd);
    return pipe;
}

extern "C" BOOL xaml_styler_grant_package_rx(const wchar_t *path) {
    PSID ac = nullptr;
    if (!ConvertStringSidToSidW(L"S-1-15-2-1", &ac)) return FALSE;
    PACL old_acl = nullptr, new_acl = nullptr;
    PSECURITY_DESCRIPTOR sd = nullptr;
    BOOL ok = FALSE;
    if (GetNamedSecurityInfoW(path, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION,
                              nullptr, nullptr, &old_acl, nullptr, &sd) == ERROR_SUCCESS) {
        EXPLICIT_ACCESSW ea{};
        ea.grfAccessPermissions = GENERIC_READ | GENERIC_EXECUTE;
        ea.grfAccessMode = GRANT_ACCESS;
        ea.grfInheritance = NO_INHERITANCE;
        ea.Trustee.TrusteeForm = TRUSTEE_IS_SID;
        ea.Trustee.TrusteeType = TRUSTEE_IS_WELL_KNOWN_GROUP;
        ea.Trustee.ptstrName = reinterpret_cast<LPWSTR>(ac);
        if (SetEntriesInAclW(1, &ea, old_acl, &new_acl) == ERROR_SUCCESS) {
            ok = SetNamedSecurityInfoW(const_cast<LPWSTR>(path), SE_FILE_OBJECT,
                                       DACL_SECURITY_INFORMATION, nullptr, nullptr,
                                       new_acl, nullptr) == ERROR_SUCCESS;
            LocalFree(new_acl);
        }
        LocalFree(sd);
    }
    LocalFree(ac);
    return ok;
}

extern "C" DWORD xaml_styler_find_pid(const wchar_t *exe_name) {
    HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (snap == INVALID_HANDLE_VALUE) return 0;
    PROCESSENTRY32W entry{};
    entry.dwSize = sizeof(entry);
    DWORD found = 0;
    if (Process32FirstW(snap, &entry)) {
        DWORD my_session = 0;
        ProcessIdToSessionId(GetCurrentProcessId(), &my_session);
        do {
            if (_wcsicmp(entry.szExeFile, exe_name) == 0) {
                DWORD sess = 0;
                if (ProcessIdToSessionId(entry.th32ProcessID, &sess) && sess == my_session) {
                    found = entry.th32ProcessID;
                    break;
                }
            }
        } while (Process32NextW(snap, &entry));
    }
    CloseHandle(snap);
    return found;
}

extern "C" BOOL xaml_styler_pipe_accept(HANDLE pipe, DWORD timeout_ms) {
    OVERLAPPED ov{};
    ov.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!ov.hEvent) return FALSE;
    BOOL ok = ConnectNamedPipe(pipe, &ov);
    if (!ok) {
        DWORD err = GetLastError();
        if (err == ERROR_PIPE_CONNECTED) {
            ok = TRUE;
        } else if (err == ERROR_IO_PENDING) {
            DWORD wait = WaitForSingleObject(ov.hEvent, timeout_ms);
            if (wait == WAIT_OBJECT_0) {
                DWORD dummy = 0;
                ok = GetOverlappedResult(pipe, &ov, &dummy, FALSE);
            } else {
                CancelIoEx(pipe, &ov);
                ok = FALSE;
            }
        }
    }
    CloseHandle(ov.hEvent);
    return ok;
}

extern "C" int xaml_styler_pipe_read(HANDLE pipe, char *buf, DWORD cap, DWORD timeout_ms) {
    OVERLAPPED ov{};
    ov.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!ov.hEvent) return -1;
    DWORD got = 0;
    BOOL ok = ReadFile(pipe, buf, cap, &got, &ov);
    if (!ok) {
        DWORD err = GetLastError();
        if (err == ERROR_IO_PENDING) {
            DWORD wait = WaitForSingleObject(ov.hEvent, timeout_ms);
            if (wait == WAIT_OBJECT_0) {
                ok = GetOverlappedResult(pipe, &ov, &got, FALSE);
            } else {
                CancelIoEx(pipe, &ov);
                CloseHandle(ov.hEvent);
                return 0;
            }
        } else {
            CloseHandle(ov.hEvent);
            return -1;
        }
    }
    CloseHandle(ov.hEvent);
    return ok ? static_cast<int>(got) : -1;
}

extern "C" BOOL xaml_styler_pipe_write(HANDLE pipe, const char *buf, DWORD len, DWORD timeout_ms) {
    DWORD off = 0;
    while (off < len) {
        OVERLAPPED ov{};
        ov.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!ov.hEvent) return FALSE;
        DWORD sent = 0;
        BOOL ok = WriteFile(pipe, buf + off, len - off, &sent, &ov);
        if (!ok) {
            DWORD err = GetLastError();
            if (err == ERROR_IO_PENDING) {
                DWORD wait = WaitForSingleObject(ov.hEvent, timeout_ms);
                if (wait == WAIT_OBJECT_0) {
                    ok = GetOverlappedResult(pipe, &ov, &sent, FALSE);
                } else {
                    CancelIoEx(pipe, &ov);
                    ok = FALSE;
                }
            }
        }
        CloseHandle(ov.hEvent);
        if (!ok || sent == 0) return FALSE;
        off += sent;
    }
    return TRUE;
}
