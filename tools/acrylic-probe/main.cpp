// Manual, standalone test. No other application's windows are modified.
#define NOMINMAX
#include <windows.h>
#include <windows.ui.xaml.hosting.desktopwindowxamlsource.h>
#undef GetCurrentTime
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.UI.Xaml.Hosting.h>
#include <winrt/Windows.UI.Xaml.Controls.h>
#include <winrt/Windows.UI.Xaml.Media.h>
#include <winrt/Windows.UI.Xaml.h>
#include <winrt/Windows.UI.h>
#include <cstdio>
#include <vector>
#include <chrono>
using namespace winrt;
using namespace Windows::UI::Xaml;
using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;

static void pump() {
    MSG msg;
    while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}
struct Sample { long long ms; COLORREF left, right; };

int main(int argc, char**) try {
    init_apartment(apartment_type::single_threaded);
    auto manager = Hosting::WindowsXamlManager::InitializeForCurrentThread();
    constexpr int width = 300, height = 120;
    RECT work{};
    check_bool(SystemParametersInfoW(SPI_GETWORKAREA, 0, &work, 0));
    int x = work.right - width - 24, y = work.bottom - height - 24;
    HWND host = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        L"STATIC", L"", WS_POPUP | WS_CLIPCHILDREN, x, y, width, height,
        nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
    check_bool(host != nullptr);
    Hosting::DesktopWindowXamlSource island;
    auto native = island.as<IDesktopWindowXamlSourceNative>();
    check_hresult(native->AttachToWindow(host));
    HWND child{};
    check_hresult(native->get_WindowHandle(&child));
    check_bool(SetWindowPos(child, nullptr, 0, 0, width, height, SWP_SHOWWINDOW | SWP_NOACTIVATE));
    Controls::Grid root;
    root.Background(Media::SolidColorBrush({255, 24, 110, 153}));
    Controls::Border right;
    right.HorizontalAlignment(HorizontalAlignment::Right);
    right.Width(width / (2.0 * GetDpiForWindow(host) / 96.0));
    right.Background(Media::SolidColorBrush({255, 162, 77, 32}));
    root.Children().Append(right);
    Controls::Border plate;
    root.Children().Append(plate);
    island.Content(root);
    for (int run = 0; run < 3; ++run) {
        Media::AcrylicBrush glass;
        glass.BackgroundSource(Media::AcrylicBackgroundSource::Backdrop);
        glass.TintColor({255, 20, 26, 36});
        glass.TintOpacity(0.25);
        glass.FallbackColor({255, 35, 46, 58});
        bool late = run == 1;
        if (late) plate.Background(Media::SolidColorBrush({255, 65, 65, 65}));
        else plate.Background(glass);
        std::vector<Sample> samples;
        if (!run && argc > 1) {
            root.UpdateLayout();
            auto until = Clock::now() + 350ms;
            while (Clock::now() < until) { pump(); Sleep(2); }
        }
        auto start = Clock::now();
        ShowWindow(host, SW_SHOWNOACTIVATE);
        while (Clock::now() - start < 650ms) {
            pump();
            if (late && Clock::now() - start >= 150ms) {
                plate.Background(glass);
                late = false;
            }
            HDC dc = GetDC(nullptr);
            auto a = GetPixel(dc, x + 68, y + 60);
            auto b = GetPixel(dc, x + 232, y + 60);
            ReleaseDC(nullptr, dc);
            samples.push_back({std::chrono::duration_cast<std::chrono::milliseconds>(
                Clock::now() - start).count(), a, b});
            Sleep(2);
        }
        ShowWindow(host, SW_HIDE);
        pump();
        Sleep(90);
        printf("run %d samples %zu\n", run, samples.size());
        COLORREF a = CLR_INVALID, b = CLR_INVALID;
        for (auto s : samples) {
            if (s.left != a || s.right != b)
                printf("%lld ms BGR %06lx %06lx\n", s.ms, s.left, s.right);
            a = s.left; b = s.right;
        }
    }
    island.Close();
    DestroyWindow(host);
    manager.Close();
    pump();
    return 0;
} catch (hresult_error const& ex) {
    fwprintf(stderr, L"%08x %ls\n", unsigned(ex.code()), ex.message().c_str());
    return 1;
}
