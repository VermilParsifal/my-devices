#include "style-rules.h"
#include <windows.ui.xaml.hosting.desktopwindowxamlsource.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <chrono>

#define CHECK(expr) do { if (!(expr)) { printf("FAIL line %d %s\n", __LINE__, #expr); return 1; } } while (0)
static void pump() {
    MSG msg;
    while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

int main() try {
    winrt::init_apartment(winrt::apartment_type::single_threaded);
    auto manager = hosting::WindowsXamlManager::InitializeForCurrentThread();
    HWND host = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, L"STATIC", L"",
        WS_POPUP, 0, 0, 320, 200, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
    CHECK(host && !IsWindowVisible(host));
    hosting::DesktopWindowXamlSource island;
    auto native = island.as<IDesktopWindowXamlSourceNative>();
    winrt::check_hresult(native->AttachToWindow(host));
    controls::Grid root;
    island.Content(root);
    struct Case { const char *process, *name, *group; bool grid; };
    const Case cases[] = {
        {"startmenuexperiencehost.exe", "AcrylicBorder", "start"},
        {"searchhost.exe", "TaskbarSearchBackground", "search"},
        {"shellhost.exe", "ControlCenterRegion", "quick_settings", true},
        {"shellexperiencehost.exe", "NotificationCenterGrid", "notifications", true},
        {"shellexperiencehost.exe", "ToastBackgroundBorder", "notifications"},
        {"shellexperiencehost.exe", "CalendarCenterGrid", "calendar", true},
        {"shellexperiencehost.exe", "JumpListRestyledAcrylic", "taskbar_menu"},
        {"explorer.exe", "OverflowFlyoutBackgroundBorder", "tray_overflow"},
        {"explorer.exe", "OverlayPanel", "input_switcher", true}
    };
    auto begin = std::chrono::steady_clock::now();
    int passes = 0;
    for (const auto& c : cases) {
        std::unordered_map<InstanceHandle, NodeInfo> nodes;
        nodes[1] = {0, "InputSwitcher", ""};
        NodeInfo node{1, c.grid ? "Grid" : "Border", c.name};
        auto match = Classify(c.process, nodes, 2, node);
        CHECK(match.size() == 1 && match[0].group == c.group && match[0].role == GroupRole::Main);
        xaml::FrameworkElement fe{nullptr};
        if (c.grid) fe = controls::Grid{}; else fe = controls::Border{};
        auto bg = GetTargetProperty(fe, TargetProp::Background);
        auto stroke = c.grid ? controls::Grid::BorderBrushProperty() : controls::Border::BorderBrushProperty();
        media::SolidColorBrush original({255,31,32,33}), outline({255,99,97,96});
        fe.SetValue(bg, original);
        fe.SetValue(stroke, outline);
        auto e = std::make_shared<SavedElement>();
        e->ref = winrt::make_weak(fe);
        e->group = c.group;
        e->name = c.name;
        for (int i = 0; i < 12; ++i) {
            root.Children().Append(fe);
            pump();
            for (int mode : {1,2,3,4}) {
                StyleSpec s{mode,0x34203040,mode == 3 ? 9.f : 0.f,true};
                ApplyToElement(e,s);
                auto brush = fe.GetValue(bg);
                CHECK(brush != original);
                if (mode == 3) CHECK(brush.try_as<media::XamlCompositionBrushBase>());
                if (mode == 4) CHECK(brush.try_as<media::AcrylicBrush>());
                s.line = false;
                ApplyToElement(e,s);
                CHECK(fe.GetValue(bg) == brush);
                CHECK(fe.GetValue(stroke).as<media::SolidColorBrush>().Color().A == 0);
                s.line = true;
                ApplyToElement(e,s);
                CHECK(fe.GetValue(bg) == brush && fe.GetValue(stroke) == outline);
                ++passes;
            }
            for (int fade : {0,10,20}) {
                ApplyToElement(e, {4,0,float(fade),false});
                CHECK(fe.GetValue(bg).as<media::AcrylicBrush>().Opacity() == 1.0 - fade/20.0);
            }
            auto installed = fe.GetValue(bg);
            fe.SetValue(bg, original);
            CHECK(e->repairPending);
            pump();
            CHECK(fe.GetValue(bg) == installed);
            fe.SetValue(bg, original);
            ApplyToElement(e,{});
            pump();
            CHECK(!e->watching && fe.GetValue(bg) == original && fe.GetValue(stroke) == outline);
            root.Children().Clear();
            pump();
        }
    }
    for (bool start : {true,false}) {
        std::unordered_map<InstanceHandle, NodeInfo> nodes;
        const char* proc = start ? "startmenuexperiencehost.exe" : "searchhost.exe";
        nodes[1] = start ? NodeInfo{0,"StartMenu.SearchBoxToggleButton","SearchBoxToggleButton"}
                         : NodeInfo{0,"Cortana.UI.Views.CortanaRichSearchBox","SearchTextBox"};
        nodes[2] = {1,"Grid",""};
        auto match = Classify(proc, nodes, 3, {2,"Border","BorderElement"});
        CHECK(match.size()==1 && match[0].role==GroupRole::OverlayClear);
        CHECK(Classify(proc,nodes,4,{0,"Border","BorderElement"}).empty());
        for (bool light : {true,false}) {
            root.RequestedTheme(light ? xaml::ElementTheme::Light : xaml::ElementTheme::Dark);
            root.Background(media::SolidColorBrush(light ? wui::Color{255,244,244,244} : wui::Color{255,17,17,17}));
            controls::Border field;
            root.Children().Append(field);
            media::SolidColorBrush gray({255,80,80,80});
            field.Background(gray);
            auto e = std::make_shared<SavedElement>();
            e->ref = winrt::make_weak(field.as<xaml::FrameworkElement>());
            e->group = match[0].group;
            e->role = match[0].role;
            for (int mode : {4,2,3,1}) {
                ApplyToElement(e,{mode,0,0.f,true});
                field.Background(gray);
                pump();
                CHECK(field.Background().as<media::SolidColorBrush>().Color().A == 0);
            }
            ApplyToElement(e,{});
            CHECK(field.Background()==gray);
            root.Children().Clear();
        }
    }
    {
        std::unordered_map<InstanceHandle,NodeInfo> nodes;
        nodes[1] = {0,"Grid","L1Grid"};
        nodes[2] = {1,"Grid","ToggleContainer"};
        auto inner = Classify("shellhost.exe",nodes,3,{1,"Border",""});
        CHECK(inner.size()==1 && inner[0].role==GroupRole::OverlayClear);
        CHECK(Classify("shellhost.exe",nodes,4,{2,"Border",""}).empty());
        auto old = Classify("shellhost.exe",nodes,5,{0,"Border","RootGridBorder"});
        CHECK(old.size()==1 && old[0].role==GroupRole::OverlayClear);
    }
    // Taskbar fill and top stroke are different rectangles. Verify both
    // after repeated changes, including a simulated shell brush reset.
    for (const bool stroke : {false,true}) {
        std::unordered_map<InstanceHandle, NodeInfo> nodes;
        nodes[1] = {0, "Taskbar.TaskbarFrame", ""};
        nodes[2] = {1, "Taskbar.TaskbarBackground", ""};
        NodeInfo n{2, "Rectangle", stroke ? "BackgroundStroke" : "BackgroundFill"};
        auto match = Classify("explorer.exe", nodes, 3, n);
        CHECK(match.size() == 1 && match[0].group == "taskbar");
        shapes::Rectangle rect;
        media::SolidColorBrush original({255,42,43,44});
        rect.Fill(original);
        root.Children().Append(rect);
        auto e = std::make_shared<SavedElement>();
        e->ref = winrt::make_weak(rect.as<xaml::FrameworkElement>());
        e->group = match[0].group;
        e->prop = match[0].prop;
        e->role = match[0].role;
        for (int i=0; i<12; ++i) {
            for (int mode : {1,2,3,4}) {
                StyleSpec s{mode,0x34203040,mode == 3 ? 9.f : 0.f,false};
                ApplyToElement(e,s);
                CHECK(rect.Fill() != original);
                rect.Fill(original);
                ApplyToElement(e,s);
                CHECK(rect.Fill() != original);
                s.line = true;
                ApplyToElement(e,s);
                CHECK((rect.Fill() == original) == stroke);
                ApplyToElement(e,{});
                CHECK(rect.Fill() == original);
                pump();
                ++passes;
            }
        }
        root.Children().Clear();
    }
    for (auto hostName : {"explorer.exe","shellhost.exe","shellexperiencehost.exe"}) {
        std::unordered_map<InstanceHandle,NodeInfo> nodes;
        nodes[1] = {0,"MenuFlyoutPresenter",""};
        auto match = Classify(hostName, nodes, 2, {1,"Border",""});
        CHECK(match.size() == 1);
        CHECK(match[0].group == (std::string(hostName) == "explorer.exe" ? "menu_flyout_auto" : "taskbar_menu"));
        CHECK(Classify(hostName, nodes, 3, {0,"Border",""}).empty());
    }
    printf("%d style cycles, %lld ms, composition errors %ld\n", passes,
        std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now()-begin).count(),
        g_fxErr.load());
    CHECK(!g_fxErr.load() && !IsWindowVisible(host));
    island.Close();
    DestroyWindow(host);
    manager.Close();
    pump();
    return 0;
} catch (winrt::hresult_error const& e) {
    fwprintf(stderr, L"%08x %ls\n", unsigned(e.code()), e.message().c_str());
    return 1;
}
