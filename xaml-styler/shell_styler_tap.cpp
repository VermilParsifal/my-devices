#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <olectl.h>
#include <ocidl.h>
#include <xamlom.h>
#include <d2d1effects.h>
#include <d2d1_1.h>
#include <sddl.h>
#include <windows.graphics.effects.interop.h>

#ifdef GetCurrentTime
#undef GetCurrentTime
#endif
#include <winrt/base.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Numerics.h>
#include <winrt/Windows.Graphics.Effects.h>
#include <winrt/Windows.UI.h>
#include <winrt/Windows.UI.Composition.h>
#include <winrt/Windows.UI.Core.h>
#include <winrt/Windows.UI.Xaml.h>
#include <winrt/Windows.UI.Xaml.Controls.h>
#include <winrt/Windows.UI.Xaml.Hosting.h>
#include <winrt/Windows.UI.Xaml.Media.h>
#include <winrt/Windows.UI.Xaml.Shapes.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwchar>
#include <mutex>
#include <sstream>
#include <string>
#include <unordered_map>
#include <vector>

#pragma comment(lib, "advapi32.lib")
#pragma comment(lib, "dxguid.lib")
#pragma comment(lib, "ole32.lib")
#pragma comment(lib, "oleaut32.lib")
#pragma comment(lib, "runtimeobject.lib")
#pragma comment(lib, "user32.lib")
#pragma comment(lib, "windowsapp.lib")

namespace wf = winrt::Windows::Foundation;
namespace wge = winrt::Windows::Graphics::Effects;
namespace wui = winrt::Windows::UI;
namespace comp = winrt::Windows::UI::Composition;
namespace core = winrt::Windows::UI::Core;
namespace xaml = winrt::Windows::UI::Xaml;
namespace controls = winrt::Windows::UI::Xaml::Controls;
namespace hosting = winrt::Windows::UI::Xaml::Hosting;
namespace media = winrt::Windows::UI::Xaml::Media;
namespace shapes = winrt::Windows::UI::Xaml::Shapes;

// {6F2A74E8-9D1C-4B5A-8E02-5C31B9D4A1F7}
static const CLSID CLSID_ShellStylerTap = {
    0x6f2a74e8, 0x9d1c, 0x4b5a, {0x8e, 0x02, 0x5c, 0x31, 0xb9, 0xd4, 0xa1, 0xf7}
};

static std::atomic<long> g_refs{0};
static std::atomic<long> g_fxOk{0};
static std::atomic<long> g_fxErr{0};
static std::mutex g_fxErrMu;
static std::string g_lastFxErr;
static HMODULE g_mod = nullptr;

static void RecordFxErr(std::string const& msg) {
    g_fxErr.fetch_add(1);
    std::lock_guard lock(g_fxErrMu);
    g_lastFxErr = msg;
}

// ---- Minimal D2D1 Composition Effects (no Win2D dependency) ----

// A zero tint means uncoloured glass, never an invisible fallback.
// Blend the chosen tint over a neutral system surface for reduced transparency.
static wui::Color MenuFallback(wui::Color tint, bool light) {
    const unsigned base = light ? 243 : 39;
    auto mix = [&](unsigned c) {
        return static_cast<uint8_t>((base * (255 - tint.A) + c * tint.A + 127) / 255);
    };
    return {255, mix(tint.R), mix(tint.G), mix(tint.B)};
}

namespace fx {
using InteropBase = ::ABI::Windows::Graphics::Effects::IGraphicsEffectD2D1Interop;
using PropMapping = ::ABI::Windows::Graphics::Effects::GRAPHICS_EFFECT_PROPERTY_MAPPING;
using AbiPropValue = ::ABI::Windows::Foundation::IPropertyValue;
using AbiEffectSource = ::ABI::Windows::Graphics::Effects::IGraphicsEffectSource;
static constexpr PropMapping PropMapping_Direct =
    ::ABI::Windows::Graphics::Effects::GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;

static wf::IPropertyValue MakeFloat(float v) {
    return wf::PropertyValue::CreateSingle(v).as<wf::IPropertyValue>();
}
static wf::IPropertyValue MakeUInt(uint32_t v) {
    return wf::PropertyValue::CreateUInt32(v).as<wf::IPropertyValue>();
}
static wf::IPropertyValue MakeFloat4(float x, float y, float z, float w) {
    std::array<float, 4> arr{x, y, z, w};
    return wf::PropertyValue::CreateSingleArray(arr).as<wf::IPropertyValue>();
}

struct BlurEffect : winrt::implements<BlurEffect, wge::IGraphicsEffect, wge::IGraphicsEffectSource, InteropBase> {
    winrt::hstring name{L"Blur"};
    float amount = 12.f;
    wge::IGraphicsEffectSource source{nullptr};

    winrt::hstring Name() const { return name; }
    void Name(winrt::hstring const& v) { name = v; }

    HRESULT STDMETHODCALLTYPE GetEffectId(GUID* id) noexcept override {
        if (!id) return E_POINTER;
        *id = CLSID_D2D1GaussianBlur;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetNamedPropertyMapping(LPCWSTR propName, UINT* index, PropMapping* mapping) noexcept override {
        if (!propName || !index || !mapping) return E_POINTER;
        if (_wcsicmp(propName, L"BlurAmount") == 0) {
            *index = D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION;
            *mapping = PropMapping_Direct;
            return S_OK;
        }
        return E_INVALIDARG;
    }
    HRESULT STDMETHODCALLTYPE GetPropertyCount(UINT* count) noexcept override {
        if (!count) return E_POINTER;
        *count = 3;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetProperty(UINT index, AbiPropValue** value) noexcept override try {
        if (!value) return E_POINTER;
        *value = nullptr;
        wf::IPropertyValue pv{nullptr};
        switch (index) {
            case D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION: pv = MakeFloat(amount); break;
            case D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION: pv = MakeUInt(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED); break;
            case D2D1_GAUSSIANBLUR_PROP_BORDER_MODE: pv = MakeUInt(D2D1_BORDER_MODE_HARD); break;
            default: return E_INVALIDARG;
        }
        *value = reinterpret_cast<AbiPropValue*>(winrt::detach_abi(pv));
        return S_OK;
    } catch (...) { return E_FAIL; }
    HRESULT STDMETHODCALLTYPE GetSource(UINT index, AbiEffectSource** src) noexcept override try {
        if (!src) return E_POINTER;
        *src = nullptr;
        if (index != 0 || !source) return E_INVALIDARG;
        auto copy = source;
        *src = reinterpret_cast<AbiEffectSource*>(winrt::detach_abi(copy));
        return S_OK;
    } catch (...) { return E_FAIL; }
    HRESULT STDMETHODCALLTYPE GetSourceCount(UINT* count) noexcept override {
        if (!count) return E_POINTER;
        *count = 1;
        return S_OK;
    }
};

struct FloodEffect : winrt::implements<FloodEffect, wge::IGraphicsEffect, wge::IGraphicsEffectSource, InteropBase> {
    winrt::hstring name{L"Flood"};
    wui::Color color{0, 0, 0, 0};

    winrt::hstring Name() const { return name; }
    void Name(winrt::hstring const& v) { name = v; }

    HRESULT STDMETHODCALLTYPE GetEffectId(GUID* id) noexcept override {
        if (!id) return E_POINTER;
        *id = CLSID_D2D1Flood;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetNamedPropertyMapping(LPCWSTR propName, UINT* index, PropMapping* mapping) noexcept override {
        if (!propName || !index || !mapping) return E_POINTER;
        if (_wcsicmp(propName, L"Color") == 0) {
            *index = D2D1_FLOOD_PROP_COLOR;
            *mapping = PropMapping_Direct;
            return S_OK;
        }
        return E_INVALIDARG;
    }
    HRESULT STDMETHODCALLTYPE GetPropertyCount(UINT* count) noexcept override {
        if (!count) return E_POINTER;
        *count = 1;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetProperty(UINT index, AbiPropValue** value) noexcept override try {
        if (!value || index != 0) return E_INVALIDARG;
        // Windows.UI.Composition applies premultiplication for SourceOver; pass straight RGBA.
        auto pv = MakeFloat4(color.R / 255.f, color.G / 255.f, color.B / 255.f, color.A / 255.f);
        *value = reinterpret_cast<AbiPropValue*>(winrt::detach_abi(pv));
        return S_OK;
    } catch (...) { return E_FAIL; }
    HRESULT STDMETHODCALLTYPE GetSource(UINT, AbiEffectSource** src) noexcept override {
        if (src) *src = nullptr;
        return E_INVALIDARG;
    }
    HRESULT STDMETHODCALLTYPE GetSourceCount(UINT* count) noexcept override {
        if (!count) return E_POINTER;
        *count = 0;
        return S_OK;
    }
};

struct CompositeEffect : winrt::implements<CompositeEffect, wge::IGraphicsEffect, wge::IGraphicsEffectSource, InteropBase> {
    winrt::hstring name{L"Composite"};
    std::vector<wge::IGraphicsEffectSource> sources;

    winrt::hstring Name() const { return name; }
    void Name(winrt::hstring const& v) { name = v; }

    HRESULT STDMETHODCALLTYPE GetEffectId(GUID* id) noexcept override {
        if (!id) return E_POINTER;
        *id = CLSID_D2D1Composite;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetNamedPropertyMapping(LPCWSTR, UINT*, PropMapping*) noexcept override {
        return E_INVALIDARG;
    }
    HRESULT STDMETHODCALLTYPE GetPropertyCount(UINT* count) noexcept override {
        if (!count) return E_POINTER;
        *count = 1;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetProperty(UINT index, AbiPropValue** value) noexcept override try {
        if (!value || index != 0) return E_INVALIDARG;
        auto pv = MakeUInt(D2D1_COMPOSITE_MODE_SOURCE_OVER);
        *value = reinterpret_cast<AbiPropValue*>(winrt::detach_abi(pv));
        return S_OK;
    } catch (...) { return E_FAIL; }
    HRESULT STDMETHODCALLTYPE GetSource(UINT index, AbiEffectSource** src) noexcept override try {
        if (!src) return E_POINTER;
        *src = nullptr;
        if (index >= sources.size()) return E_INVALIDARG;
        auto copy = sources[index];
        *src = reinterpret_cast<AbiEffectSource*>(winrt::detach_abi(copy));
        return S_OK;
    } catch (...) { return E_FAIL; }
    HRESULT STDMETHODCALLTYPE GetSourceCount(UINT* count) noexcept override {
        if (!count) return E_POINTER;
        *count = static_cast<UINT>(sources.size());
        return S_OK;
    }
};

struct BackdropBlurBrush : media::XamlCompositionBrushBaseT<BackdropBlurBrush> {
    comp::Compositor compositor_{nullptr};
    wui::Color tint_{0, 0, 0, 0};
    float blur_{12.f};

    BackdropBlurBrush(comp::Compositor const& c, wui::Color tint, float blur, wui::Color fallback)
        : compositor_(c), tint_(tint), blur_(std::clamp(blur, 0.f, 250.f)) {
        FallbackColor(fallback);
    }

    void OnConnected() {
        try {
            if (!compositor_) return;
            auto backdrop = compositor_.CreateBackdropBrush();
            auto flood = winrt::make_self<FloodEffect>();
            flood->color = tint_;

            if (blur_ <= 0.1f) {
                auto compFx = winrt::make_self<CompositeEffect>();
                compFx->sources.push_back(comp::CompositionEffectSourceParameter{L"Backdrop"});
                compFx->sources.push_back(flood.as<wge::IGraphicsEffectSource>());
                auto factory = compositor_.CreateEffectFactory(compFx.as<wge::IGraphicsEffect>());
                auto brush = factory.CreateBrush();
                brush.SetSourceParameter(L"Backdrop", backdrop);
                CompositionBrush(brush);
                return;
            }

            auto blurFx = winrt::make_self<BlurEffect>();
            blurFx->amount = blur_;
            blurFx->source = comp::CompositionEffectSourceParameter{L"Backdrop"};

            auto compFx = winrt::make_self<CompositeEffect>();
            compFx->sources.push_back(blurFx.as<wge::IGraphicsEffectSource>());
            compFx->sources.push_back(flood.as<wge::IGraphicsEffectSource>());

            auto factory = compositor_.CreateEffectFactory(compFx.as<wge::IGraphicsEffect>());
            auto brush = factory.CreateBrush();
            brush.SetSourceParameter(L"Backdrop", backdrop);
            CompositionBrush(brush);
            g_fxOk.fetch_add(1);
        } catch (winrt::hresult_error const& e) {
            char buf[160];
            snprintf(buf, sizeof(buf), "hr=0x%08lX", static_cast<unsigned long>(e.code().value));
            RecordFxErr(buf);
            try {
                CompositionBrush(compositor_.CreateColorBrush(FallbackColor()));
            } catch (...) {}
        } catch (...) {
            RecordFxErr("unknown");
            try {
                CompositionBrush(compositor_.CreateColorBrush(FallbackColor()));
            } catch (...) {}
        }
    }

    void OnDisconnected() {
        try {
            if (auto b = CompositionBrush()) {
                CompositionBrush(nullptr);
                b.Close();
            }
        } catch (...) {}
    }
};
} // namespace fx

// ---- Style model & rules ----

struct StyleSpec {
    // 0=normal, 1=opaque, 2=clear, 3=blur, 4=acrylic
    int mode = 0;
    // Packed 0xAARRGGBB
    uint32_t argb = 0;
    float radius = 9.f;
    bool line = false;

    bool operator==(StyleSpec const& o) const {
        return mode == o.mode && argb == o.argb && radius == o.radius && line == o.line;
    }
    wui::Color color() const {
        return wui::Color{
            static_cast<uint8_t>((argb >> 24) & 0xFF),
            static_cast<uint8_t>((argb >> 16) & 0xFF),
            static_cast<uint8_t>((argb >> 8) & 0xFF),
            static_cast<uint8_t>(argb & 0xFF),
        };
    }
};

enum class GroupRole : uint8_t {
    Main,
    OverlayClear, // Secondary tint/layer border cleared to Transparent when styled
    StrokeLine,   // Taskbar top border stroke controlled by StyleSpec.line
};

enum class TargetProp : uint8_t {
    Background, // Control / Border / Panel
    Fill,       // Shape / Rectangle
};

struct NodeInfo {
    InstanceHandle parent = 0;
    std::string type;
    std::string name;
};

struct Match {
    std::string group;
    GroupRole role = GroupRole::Main;
    TargetProp prop = TargetProp::Background;
};

struct SavedElement {
    winrt::weak_ref<xaml::FrameworkElement> ref;
    core::CoreDispatcher dispatcher{nullptr};
    std::string group;
    std::string type;
    std::string name;
    GroupRole role = GroupRole::Main;
    TargetProp prop = TargetProp::Background;
    wf::IInspectable installed{nullptr};
    bool hasOriginal = false;
    std::atomic<uint64_t> revision{0};
    int64_t backgroundToken = 0;
    bool watching = false;
    bool writing = false;
    bool repairPending = false;
    ULONGLONG repairWindow = 0;
    unsigned repairs = 0;
    bool borderHidden = false;
    bool borderUnset = false;
    wf::IInspectable originalBorder{nullptr};
    bool originalUnset = false;
    wf::IInspectable originalValue{nullptr};
    std::atomic_bool appliedNonNormal{false};
    StyleSpec lastStyle{};
};

static std::string Narrow(const wchar_t* ws) {
    if (!ws || !*ws) return "";
    int n = WideCharToMultiByte(CP_UTF8, 0, ws, -1, nullptr, 0, nullptr, nullptr);
    if (n <= 1) return "";
    std::string out(n - 1, '\0');
    WideCharToMultiByte(CP_UTF8, 0, ws, -1, out.data(), n, nullptr, nullptr);
    return out;
}

static std::string ExeBaseName() {
    wchar_t buf[MAX_PATH]{};
    DWORD n = GetModuleFileNameW(nullptr, buf, MAX_PATH);
    if (!n) return "";
    std::string s = Narrow(buf);
    auto pos = s.find_last_of("\\/");
    if (pos != std::string::npos) s = s.substr(pos + 1);
    for (auto& c : s) c = static_cast<char>(tolower(static_cast<unsigned char>(c)));
    return s;
}

static bool EndsWith(std::string const& s, std::string_view suffix) {
    return s.size() >= suffix.size() &&
           s.compare(s.size() - suffix.size(), suffix.size(), suffix) == 0;
}

static bool Contains(std::string const& s, std::string_view sub) {
    return s.find(sub) != std::string::npos;
}

static bool HasAncestor(
    const std::unordered_map<InstanceHandle, NodeInfo>& nodes,
    InstanceHandle h,
    std::string_view typeSub,
    std::string_view nameEq = {},
    int maxDepth = 16) {
    InstanceHandle cur = h;
    for (int i = 0; i < maxDepth && cur != 0; ++i) {
        auto it = nodes.find(cur);
        if (it == nodes.end()) break;
        if (Contains(it->second.type, typeSub) &&
            (nameEq.empty() || it->second.name == nameEq)) {
            return true;
        }
        cur = it->second.parent;
    }
    return false;
}

static std::string BuildPath(
    const std::unordered_map<InstanceHandle, NodeInfo>& nodes,
    InstanceHandle h,
    int maxDepth = 6) {
    std::vector<std::string> parts;
    InstanceHandle cur = h;
    for (int i = 0; i < maxDepth && cur != 0; ++i) {
        auto it = nodes.find(cur);
        if (it == nodes.end()) break;
        std::string p = it->second.type;
        if (!it->second.name.empty()) {
            p.push_back('#');
            p += it->second.name;
        }
        parts.push_back(std::move(p));
        cur = it->second.parent;
    }
    std::string out;
    for (auto it = parts.rbegin(); it != parts.rend(); ++it) {
        if (!out.empty()) out += " > ";
        out += *it;
    }
    return out;
}

static bool HasLiveAncestor(
    xaml::DependencyObject const& start,
    std::string_view typeSub,
    std::string_view nameEq = {},
    int maxDepth = 12) {
    try {
        auto cur = media::VisualTreeHelper::GetParent(start);
        for (int i = 0; i < maxDepth && cur; ++i) {
            std::string t = Narrow(winrt::get_class_name(cur).c_str());
            if (Contains(t, typeSub)) {
                if (nameEq.empty()) return true;
                if (auto fe = cur.try_as<xaml::FrameworkElement>();
                    fe && Narrow(fe.Name().c_str()) == nameEq) return true;
            }
            cur = media::VisualTreeHelper::GetParent(cur);
        }
    } catch (...) {}
    return false;
}

static bool HasAncestorEither(
    const std::unordered_map<InstanceHandle, NodeInfo>& nodes,
    InstanceHandle parentHandle,
    xaml::DependencyObject const* liveObj,
    std::string_view typeSub,
    std::string_view nameEq = {},
    int maxDepth = 12) {
    if (HasAncestor(nodes, parentHandle, typeSub, nameEq, maxDepth)) return true;
    if (liveObj && *liveObj) return HasLiveAncestor(*liveObj, typeSub, nameEq, maxDepth);
    return false;
}

static std::vector<Match> Classify(
    std::string const& proc,
    const std::unordered_map<InstanceHandle, NodeInfo>& nodes,
    InstanceHandle h,
    NodeInfo const& info,
    xaml::DependencyObject const* liveObj = nullptr) {
    std::vector<Match> out;
    const std::string& t = info.type;
    const std::string& n = info.name;

    if (proc == "startmenuexperiencehost.exe") {
        // On AdviseVisualTreeChange rel.Parent may be 0; these names are unique in StartMenu.
        if (n == "BorderElement" && EndsWith(t, "Border") &&
            HasAncestorEither(nodes, info.parent, liveObj, "SearchBoxToggleButton", "SearchBoxToggleButton", 3)) {
            out.push_back({"start", GroupRole::OverlayClear, TargetProp::Background});
        } else if (n == "AcrylicBorder" && EndsWith(t, "Border")) {
            out.push_back({"start", GroupRole::Main, TargetProp::Background});
        } else if (n == "AcrylicOverlay" && EndsWith(t, "Border")) {
            out.push_back({"start", GroupRole::OverlayClear, TargetProp::Background});
        }
        return out;
    }

    if (proc == "searchhost.exe") {
        if (n == "BorderElement" && EndsWith(t, "Border") &&
            HasAncestorEither(nodes, info.parent, liveObj, "CortanaRichSearchBox", "SearchTextBox", 3)) {
            out.push_back({"search", GroupRole::OverlayClear, TargetProp::Background});
        } else if ((n == "AppBorder" || n == "AccentAppBorder" || n == "TaskbarSearchBackground") && EndsWith(t, "Border")) {
            out.push_back({"search", GroupRole::Main, TargetProp::Background});
        } else if ((n == "LayerBorder" || n == "AccentLayerBorder") && EndsWith(t, "Border")) {
            out.push_back({"search", GroupRole::OverlayClear, TargetProp::Background});
        }
        return out;
    }

    if (proc == "shellexperiencehost.exe" || proc == "shellhost.exe") {
        // Pinned application jump lists have a full surface and two inset
        // layers. Clear the insets to avoid darkening the lower commands.
        if (EndsWith(t, "Border") && n == "JumpListRestyledAcrylic") {
            out.push_back({"taskbar_menu", GroupRole::Main, TargetProp::Background});
            return out;
        }
        if (EndsWith(t, "Border") && (n == "JumpListAcrylic" ||
            (n == "SystemItemsAcrylic" && HasAncestorEither(nodes, info.parent, liveObj,
                "TaskbarJumpListFrame", {}, 5)))) {
            out.push_back({"taskbar_menu", GroupRole::OverlayClear, TargetProp::Background});
            return out;
        }
        // Taskbar flyouts can also belong to the control/notification host.
        if (EndsWith(t, "Border") && (n.empty() || n == "LayoutRoot" || n == "BackgroundBorder") &&
            HasAncestorEither(nodes, info.parent, liveObj, "MenuFlyoutPresenter", {}, 2)) {
            out.push_back({"taskbar_menu", GroupRole::Main, TargetProp::Background});
            return out;
        }
        // Notification Center (Win+N) & floating toasts
        if (n == "NotificationCenterGrid" && (EndsWith(t, "Grid") || EndsWith(t, "Border"))) {
            out.push_back({"notifications", GroupRole::Main, TargetProp::Background});
        } else if (n == "NotificationCenterTopBanner" && (EndsWith(t, "Grid") || EndsWith(t, "Border"))) {
            out.push_back({"notifications", GroupRole::OverlayClear, TargetProp::Background});
        } else if (n == "MainGrid" && HasAncestorEither(nodes, info.parent, liveObj, "NotificationCenterView", {}, 4)) {
            out.push_back({"notifications", GroupRole::OverlayClear, TargetProp::Background});
        } else if ((n == "MainGrid" || n == "RevealGrid") && EndsWith(t, "Grid") &&
                   HasAncestorEither(nodes, info.parent, liveObj, "FlexibleToastView", {}, 3)) {
            out.push_back({"notifications", GroupRole::OverlayClear, TargetProp::Background});
        } else if (Contains(t, "FlexibleToastView") && n.rfind("Flexible", 0) == 0) {
            out.push_back({"notifications", GroupRole::OverlayClear, TargetProp::Background});
        } else if ((n == "ToastBackgroundBorder" || n == "ToastBackgroundBorder2") && EndsWith(t, "Border")) {
            out.push_back({"notifications", GroupRole::Main, TargetProp::Background});
        }
        // Calendar (click clock/date)
        else if (n == "CalendarCenterGrid" && (EndsWith(t, "Grid") || EndsWith(t, "Border"))) {
            out.push_back({"calendar", GroupRole::Main, TargetProp::Background});
        } else if ((n == "CalendarHeaderMinimizedOverlay" && EndsWith(t, "Border")) ||
                   (n == "CalendarControlScrollViewer" && EndsWith(t, "ScrollViewer")) ||
                   (n == "FocusGrid" && HasAncestorEither(nodes, info.parent, liveObj, "FocusSessionControl", {}, 3))) {
            out.push_back({"calendar", GroupRole::OverlayClear, TargetProp::Background});
        } else if (n == "CalendarControl" && Contains(t, "CalendarView")) {
            out.push_back({"calendar", GroupRole::OverlayClear, TargetProp::Background});
        } else if (n == "BackgroundLayer" && EndsWith(t, "Border") &&
                   HasAncestorEither(nodes, info.parent, liveObj, "CalendarView", "CalendarControl", 8)) {
            out.push_back({"calendar", GroupRole::OverlayClear, TargetProp::Background});
        }
        // Quick Settings (Win+A) + Media card (ShellHost.exe on 24H2+/26H2)
        else if (n == "ControlCenterRegion" && EndsWith(t, "Grid")) {
            out.push_back({"quick_settings", GroupRole::Main, TargetProp::Background});
        } else if ((EndsWith(t, "Border") && HasAncestorEither(nodes, info.parent, liveObj, "Grid", "L1Grid", 1)) ||
                   (n == "MediaTransportControlsRoot" && (EndsWith(t, "Grid") || EndsWith(t, "Border")))) {
            out.push_back({"quick_settings", GroupRole::OverlayClear, TargetProp::Background});
        } else if (n == "RootGridBorder" && EndsWith(t, "Border")) {
            // Unique to ControlCenterView in ShellHost.exe / ShellExperienceHost.exe
            if (proc == "shellhost.exe" ||
                HasAncestorEither(nodes, info.parent, liveObj, "ControlCenterView", {}, 6)) {
                out.push_back({"quick_settings", GroupRole::OverlayClear, TargetProp::Background});
            }
        } else if (n == "MediaTransportControlsRegion" && (EndsWith(t, "Grid") || EndsWith(t, "Border"))) {
            out.push_back({"quick_settings", GroupRole::Main, TargetProp::Background});
        }
        return out;
    }

    if (proc == "explorer.exe") {
        // Taskbar background & top line (strictly inside TaskbarFrame, skip HoverFlyout previews)
        if (n == "BackgroundFill" && EndsWith(t, "Rectangle") &&
            HasAncestorEither(nodes, info.parent, liveObj, "Taskbar.TaskbarBackground", {}, 4) &&
            HasAncestorEither(nodes, info.parent, liveObj, "Taskbar.TaskbarFrame", {}, 8)) {
            out.push_back({"taskbar", GroupRole::Main, TargetProp::Fill});
        } else if (n == "BackgroundStroke" && EndsWith(t, "Rectangle") &&
                   HasAncestorEither(nodes, info.parent, liveObj, "Taskbar.TaskbarBackground", {}, 4) &&
                   HasAncestorEither(nodes, info.parent, liveObj, "Taskbar.TaskbarFrame", {}, 8)) {
            out.push_back({"taskbar", GroupRole::StrokeLine, TargetProp::Fill});
        }
        // Hidden tray icons overflow (#6)
        else if (n == "OverflowRootGrid" && EndsWith(t, "Grid") &&
                 HasAncestorEither(nodes, info.parent, liveObj, "NotificationAreaOverflow", {}, 2)) {
            out.push_back({"tray_overflow", GroupRole::OverlayClear, TargetProp::Background});
        } else if (n == "OverflowFlyoutBackgroundBorder" && EndsWith(t, "Border")) {
            out.push_back({"tray_overflow", GroupRole::Main, TargetProp::Background});
        }
        // Input switcher Win+Space (#9)
        else if (n == "FlatContent" && EndsWith(t, "ContentControl") &&
                 HasAncestorEither(nodes, info.parent, liveObj, "InputSwitcher", {}, 6)) {
            out.push_back({"input_switcher", GroupRole::OverlayClear, TargetProp::Background});
        } else if (n == "OverlayPanel" && EndsWith(t, "Grid") &&
                   HasAncestorEither(nodes, info.parent, liveObj, "InputSwitcher", {}, 6)) {
            out.push_back({"input_switcher", GroupRole::Main, TargetProp::Background});
        } else if (EndsWith(t, "Grid") && n.empty() &&
                   HasAncestorEither(nodes, info.parent, liveObj, "ContentControl", "FlatContent", 2) &&
                   HasAncestorEither(nodes, info.parent, liveObj, "InputSwitcher", {}, 5)) {
            out.push_back({"input_switcher", GroupRole::OverlayClear, TargetProp::Background});
        }
        // CommandBarFlyout (modern desktop / explorer context menu #10 if hosted in Windows.UI.Xaml)
        else if (EndsWith(t, "Border") &&
                 (HasAncestorEither(nodes, info.parent, liveObj, "CommandBarFlyoutCommandBar", {}, 5) ||
                  HasAncestorEither(nodes, info.parent, liveObj, "CommandBarOverflowPresenter", {}, 4))) {
            if (n == "LayoutRoot" || n == "BackgroundBorder" || n == "ContentBorder" || n.empty()) {
                out.push_back({"desktop_menu", GroupRole::Main, TargetProp::Background});
            }
        }
        // MenuFlyoutPresenter inner Border (#7 taskbar menu, #8 Win+X menu, submenus)
        else if (EndsWith(t, "Border") &&
                 HasAncestorEither(nodes, info.parent, liveObj, "MenuFlyoutPresenter", {}, 2)) {
            out.push_back({"menu_flyout_auto", GroupRole::Main, TargetProp::Background});
        }
    }
    return out;
}

static bool IsInterestingForDump(NodeInfo const& info, bool matched) {
    if (matched) return true;
    if (info.name == "HighContrastBorder" || info.name == "DroppedFlickerWorkaroundWrapper" ||
        info.name == "BackgroundBorder" || info.name == "ContentBorder") {
        return false;
    }
    if (Contains(info.type, "Notification") || Contains(info.type, "Calendar") ||
        Contains(info.type, "ControlCenter") || Contains(info.type, "QuickSettings") ||
        Contains(info.type, "MenuFlyoutPresenter") || Contains(info.type, "CommandBarFlyout") ||
        Contains(info.type, "InputSwitcher") || Contains(info.type, "OverflowFlyout") ||
        Contains(info.type, "TaskbarBackground") || Contains(info.type, "TaskbarFrame") ||
        Contains(info.type, "StartBlended") || Contains(info.type, "TaskbarSearchPage")) {
        return true;
    }
    if (!info.name.empty() &&
        (Contains(info.name, "Border") || Contains(info.name, "Background") ||
         Contains(info.name, "Acrylic") || Contains(info.name, "Overlay") ||
         Contains(info.name, "Region") || Contains(info.name, "Flyout"))) {
        return true;
    }
    return false;
}

static bool IsBackgroundSupported(xaml::FrameworkElement const& fe, TargetProp prop) {
    if (prop == TargetProp::Fill) {
        return static_cast<bool>(fe.try_as<shapes::Shape>());
    }
    return fe.try_as<controls::Border>() || fe.try_as<controls::Panel>() ||
           fe.try_as<controls::Control>() || fe.try_as<controls::ContentPresenter>();
}

static xaml::DependencyProperty GetTargetProperty(xaml::FrameworkElement const& fe, TargetProp prop) {
    if (prop == TargetProp::Fill) {
        if (fe.try_as<shapes::Shape>()) return shapes::Shape::FillProperty();
        return nullptr;
    }
    if (fe.try_as<controls::Border>()) return controls::Border::BackgroundProperty();
    if (fe.try_as<controls::Panel>()) return controls::Panel::BackgroundProperty();
    if (fe.try_as<controls::Control>()) return controls::Control::BackgroundProperty();
    if (fe.try_as<controls::ContentPresenter>()) return controls::ContentPresenter::BackgroundProperty();
    return nullptr;
}

static media::Brush AcrylicSurface(wui::Color col, wui::Color fallback, float fade) {
    if (col.A == 255) return media::SolidColorBrush(col);
    media::AcrylicBrush glass;
    glass.BackgroundSource(media::AcrylicBackgroundSource::Backdrop);
    glass.FallbackColor(fallback);
    // Do not let automatic luminosity darken a zero-tint flyout.
    glass.TintColor(wui::Color{255, col.R, col.G, col.B});
    glass.TintOpacity(col.A / 255.0);
    glass.TintLuminosityOpacity(0.0);
    glass.Opacity(1.0 - std::clamp(fade / 20.0, 0.0, 1.0));
    return glass;
}

static media::Brush MakeBrush(xaml::FrameworkElement const& fe, std::string const& group, StyleSpec const& st) {
    wui::Color col = st.color();
    // Use the same visual source for the taskbar and menus, without
    // briefly switching the window accent before the XAML fill is ready.
    const bool light = fe.ActualTheme() == xaml::ElementTheme::Light;
    const auto fallback = MenuFallback(col, light);
    switch (st.mode) {
        case 1: // opaque
            return media::SolidColorBrush(wui::Color{255, col.R, col.G, col.B});
        case 2: // clear / translucent tint
            return media::SolidColorBrush(col);
        case 3: // blur with custom radius
            try {
                auto visual = hosting::ElementCompositionPreview::GetElementVisual(fe);
                auto compositor = visual.Compositor();
                return winrt::make<fx::BackdropBlurBrush>(compositor, col, st.radius / 3.f, fallback);
            } catch (...) {}
            [[fallthrough]];
        case 4: return AcrylicSurface(col, fallback, st.mode == 4 ? st.radius : 0.f);
        default:
            return nullptr;
    }
}

// Change only the outer stroke. Keeping thickness preserves layout and hit targets.
static void SetMenuBorder(xaml::FrameworkElement const& fe, SavedElement& e, bool hide) {
    if (e.group == "taskbar" || (!hide && !e.borderHidden)) return;
    if (e.role != GroupRole::Main && e.name != "AcrylicOverlay" &&
        e.name != "OverlayPanel" && e.name != "OverflowRootGrid" &&
        e.name != "RootGridBorder" && e.name != "ControlCenterRegion" && e.name != "FlatContent" &&
        e.name != "MediaTransportControlsRoot" && e.name != "JumpListAcrylic" &&
        e.name != "LayerBorder" && e.name != "AccentLayerBorder") return;
    try {
        xaml::DependencyProperty prop{nullptr};
        if (fe.try_as<controls::Border>()) prop = controls::Border::BorderBrushProperty();
        else if (fe.try_as<controls::Grid>()) prop = controls::Grid::BorderBrushProperty();
        else if (e.name == "FlatContent" && fe.try_as<controls::Control>())
            prop = controls::Control::BorderBrushProperty();
        if (!prop) return;
        if (hide) {
            if (!e.borderHidden) {
                auto original = fe.ReadLocalValue(prop);
                e.borderUnset = original == xaml::DependencyProperty::UnsetValue();
                e.originalBorder = e.borderUnset ? nullptr : original;
            }
            fe.SetValue(prop, media::SolidColorBrush(wui::Color{0,0,0,0}));
        } else {
            if (e.borderUnset) fe.ClearValue(prop);
            else fe.SetValue(prop, e.originalBorder);
            e.originalBorder = nullptr;
        }
        e.borderHidden = hide;
    } catch (...) {}
}

// The shell can set a fresh template brush after Loaded, notably when
// switching between the notification center and a standalone toast.
// Repair only that property, once per UI turn, without polling the desktop.
struct WritingBrush {
    SavedElement& item;
    explicit WritingBrush(SavedElement& value) : item(value) { item.writing = true; }
    ~WritingBrush() { item.writing = false; }
};

static void WatchBackground(xaml::FrameworkElement const& fe, xaml::DependencyProperty const& dp,
                            std::shared_ptr<SavedElement> const& e, bool enabled) {
    if (e->group == "taskbar" || enabled == e->watching) return;
    if (!enabled) {
        fe.UnregisterPropertyChangedCallback(dp, e->backgroundToken);
        e->watching = false;
        e->repairs = 0;
        return;
    }
    std::weak_ptr<SavedElement> weak = e;
    e->backgroundToken = fe.RegisterPropertyChangedCallback(dp,
        [weak](xaml::DependencyObject const& sender, xaml::DependencyProperty const& property) noexcept {
            try {
                auto item = weak.lock();
                if (!item || item->writing || item->repairPending || !item->appliedNonNormal ||
                    !item->installed || sender.GetValue(property) == item->installed) return;
                // Bound contention with a continuously animated system brush.
                auto now = GetTickCount64();
                if (now - item->repairWindow >= 150) {
                    item->repairWindow = now;
                    item->repairs = 0;
                }
                if (item->repairs >= 4) return;
                ++item->repairs;
                auto dispatcher = sender.Dispatcher();
                if (!dispatcher) return;
                auto revision = item->revision.load();
                (void)dispatcher.RunAsync(core::CoreDispatcherPriority::Normal, [weak, revision]() noexcept {
                    try {
                        auto saved = weak.lock();
                        if (!saved) return;
                        saved->repairPending = false;
                        if (!saved->watching || !saved->appliedNonNormal || !saved->installed ||
                            saved->revision != revision) return;
                        auto target = saved->ref.get();
                        if (!target) return;
                        auto prop = GetTargetProperty(target, saved->prop);
                        if (!prop || target.GetValue(prop) == saved->installed) return;
                        WritingBrush guard(*saved);
                        target.SetValue(prop, saved->installed);
                    } catch (...) {}
                });
                item->repairPending = true;
            } catch (...) {}
        });
    e->watching = true;
}

static void ApplyToElement(std::shared_ptr<SavedElement> const& entry, StyleSpec const& st) {
    if (!entry) return;
    try {
        auto fe = entry->ref.get();
        if (!fe) return;
        auto dp = GetTargetProperty(fe, entry->prop);
        if (!dp) return;
        if (entry->writing) return;
        WritingBrush guard(*entry);
        // A border toggle must never replace a working acrylic brush.
        auto background = st;
        if (entry->group != "taskbar") background.line = entry->lastStyle.line;
        if (entry->appliedNonNormal && entry->lastStyle == background &&
            entry->installed && fe.GetValue(dp) == entry->installed) {
            SetMenuBorder(fe, *entry, !st.line);
            entry->lastStyle = st;
            return;
        }
        if (!entry->hasOriginal && st.mode == 0) return;
        if (!entry->hasOriginal) {
            auto cur = fe.ReadLocalValue(dp);
            entry->originalUnset = (cur == xaml::DependencyProperty::UnsetValue());
            entry->originalValue = entry->originalUnset ? nullptr : cur;
            entry->hasOriginal = true;
        }
        bool restore = (st.mode == 0) || (entry->role == GroupRole::StrokeLine && st.line);
        if (entry->role == GroupRole::StrokeLine) {
            if (st.mode == 0 || st.line) {
                if (entry->originalUnset) fe.ClearValue(dp);
                else fe.SetValue(dp, entry->originalValue);
                entry->appliedNonNormal = false;
            } else {
                fe.SetValue(dp, media::SolidColorBrush(wui::Color{0, 0, 0, 0}));
                entry->appliedNonNormal = true;
            }
            entry->lastStyle = st;
            return;
        }
        if (restore) {
            if (entry->originalUnset) fe.ClearValue(dp);
            else fe.SetValue(dp, entry->originalValue);
            entry->appliedNonNormal = false;
        } else if (entry->role == GroupRole::OverlayClear) {
            fe.SetValue(dp, media::SolidColorBrush(wui::Color{0, 0, 0, 0}));
            entry->appliedNonNormal = true;
        } else {
            auto brush = MakeBrush(fe, entry->group, st);
            if (brush) {
                fe.SetValue(dp, brush);
                entry->appliedNonNormal = true;
            }
        }
        entry->installed = entry->appliedNonNormal ? fe.GetValue(dp) : nullptr;
        SetMenuBorder(fe, *entry, !restore && !st.line);
        entry->lastStyle = st;
        WatchBackground(fe, dp, entry, entry->appliedNonNormal);
    } catch (...) {}
}

static void DispatchApply(std::shared_ptr<SavedElement> const& entry, StyleSpec const& st) {
    if (!entry) return;
    try {
        if (entry->dispatcher) {
            // Let template creation finish. Coalesce edits and avoid mutating
            // the visual tree while Windows is enumerating a new popup.
            auto revision = ++entry->revision;
            (void)entry->dispatcher.RunAsync(core::CoreDispatcherPriority::Normal, [entry, st, revision]() {
                if (entry->revision == revision) ApplyToElement(entry, st);
            });
        }
    } catch (...) {}
}

// ---- Main TAP object ----

class StylerTap final : public IObjectWithSite, public IVisualTreeServiceCallback2 {
    std::atomic<long> refs_{1};
    IUnknown* site_ = nullptr;
    IXamlDiagnostics* diag_ = nullptr;
    IVisualTreeService* vts_ = nullptr;
    std::string proc_;
    std::wstring pipeName_;
    HANDLE pipeThread_ = nullptr;
    std::atomic<bool> stop_{false};
    std::atomic<bool> advised_{false};

    std::mutex mu_;
    std::unordered_map<InstanceHandle, NodeInfo> nodes_;
    std::unordered_map<InstanceHandle, std::shared_ptr<SavedElement>> tracked_;
    std::unordered_map<std::string, StyleSpec> styles_;

    std::vector<std::string> dumpLines_;
    size_t maxDump_ = 1200;

public:
    StylerTap() : proc_(ExeBaseName()) { g_refs.fetch_add(1); }
    ~StylerTap() {
        Stop();
        g_refs.fetch_sub(1);
    }

    void Stop() {
        stop_.store(true);
        RestoreAll();
        if (pipeThread_) {
            WaitForSingleObject(pipeThread_, 1500);
            CloseHandle(pipeThread_);
            pipeThread_ = nullptr;
        }
        if (vts_ && advised_.exchange(false)) {
            vts_->UnadviseVisualTreeChange(this);
        }
        if (vts_) {
            vts_->Release();
            vts_ = nullptr;
        }
        if (diag_) {
            diag_->Release();
            diag_ = nullptr;
        }
        if (site_) {
            site_->Release();
            site_ = nullptr;
        }
    }

    void RestoreAll() {
        std::vector<std::shared_ptr<SavedElement>> list;
        {
            std::lock_guard lock(mu_);
            for (auto& [k, v] : tracked_) {
                if (v) list.push_back(v);
            }
        }
        StyleSpec normal{};
        for (auto& e : list) {
            DispatchApply(e, normal);
        }
    }

    void ReapplyGroup(std::string const& group, StyleSpec const& st) {
        std::vector<std::shared_ptr<SavedElement>> list;
        {
            std::lock_guard lock(mu_);
            styles_[group] = st;
            for (auto& [k, v] : tracked_) {
                if (v && v->group == group) list.push_back(v);
            }
        }
        for (auto& e : list) {
            DispatchApply(e, st);
        }
    }

    StyleSpec CurrentStyle(std::string const& group) {
        std::lock_guard lock(mu_);
        auto it = styles_.find(group);
        return it == styles_.end() ? StyleSpec{} : it->second;
    }

    void AddDump(InstanceHandle h, NodeInfo const& info, bool matched, std::string const& group) {
        std::lock_guard lock(mu_);
        if (dumpLines_.size() >= maxDump_) return;
        std::string line = (matched ? "[MATCH:" + group + "] " : "") + BuildPath(nodes_, h, 6);
        dumpLines_.push_back(std::move(line));
    }

    std::string HandleCommand(std::string const& cmd) {
        std::istringstream iss(cmd);
        std::string op;
        iss >> op;
        if (op == "PING") {
            std::lock_guard lock(mu_);
            size_t active = 0;
            for (auto& [k, v] : tracked_) if (v && v->appliedNonNormal) ++active;
            std::string fxErr;
            {
                std::lock_guard fl(g_fxErrMu);
                fxErr = g_lastFxErr;
            }
            char buf[256];
            snprintf(buf, sizeof(buf), "PONG nodes=%zu tracked=%zu active=%zu fx_ok=%ld fx_err=%ld %s\n",
                nodes_.size(), tracked_.size(), active, g_fxOk.load(), g_fxErr.load(), fxErr.c_str());
            return buf;
        }
        if (op == "STYLE") {
            std::string group;
            int mode = 0, line = 0;
            std::string hex;
            float radius = 9.f;
            if (!(iss >> group >> mode >> hex >> radius >> line)) {
                return "ERR syntax\n";
            }
            uint32_t argb = static_cast<uint32_t>(strtoul(hex.c_str(), nullptr, 16));
            StyleSpec st{std::clamp(mode, 0, 4), argb, std::clamp(radius, 0.f, 750.f), line != 0};
            ReapplyGroup(group, st);
            return "OK " + group + "\n";
        }
        if (op == "RESTORE") {
            {
                std::lock_guard lock(mu_);
                for (auto& [g, s] : styles_) s = StyleSpec{};
            }
            RestoreAll();
            return "OK RESTORED\n";
        }
        if (op == "DUMP") {
            size_t limit = 300;
            if (iss >> limit) limit = std::clamp<size_t>(limit, 1, maxDump_);
            std::string out;
            std::lock_guard lock(mu_);
            std::string fxErr;
            {
                std::lock_guard fl(g_fxErrMu);
                fxErr = g_lastFxErr;
            }
            out += "PROC " + proc_ + " fx_ok=" + std::to_string(g_fxOk.load()) +
                   " fx_err=" + std::to_string(g_fxErr.load()) +
                   (fxErr.empty() ? "" : (" last_err=" + fxErr)) + "\n";
            for (auto& [k, v] : tracked_) {
                if (v) {
                    out += "TRACKED " + v->group + " role=" + std::to_string(int(v->role)) +
                           " applied=" + std::to_string(int(v->appliedNonNormal)) +
                           " " + v->type + "#" + v->name + "\n";
                }
            }
            size_t n = std::min(limit, dumpLines_.size());
            size_t start = dumpLines_.size() > n ? dumpLines_.size() - n : 0;
            for (size_t i = start; i < dumpLines_.size(); ++i) {
                out += dumpLines_[i] + "\n";
            }
            out += "END_DUMP\n";
            return out;
        }
        if (op == "CLEAR_DUMP") {
            std::lock_guard lock(mu_);
            dumpLines_.clear();
            return "OK\n";
        }
        if (op == "DETACH") {
            RestoreAll();
            stop_.store(true);
            return "OK DETACH\n";
        }
        return "ERR unknown\n";
    }

    static DWORD WINAPI PipeWorker(LPVOID param) {
        auto* self = static_cast<StylerTap*>(param);
        // Connect to launcher's per-PID named pipe. Retry quietly while exiting isn't requested.
        while (!self->stop_.load()) {
            HANDLE pipe = CreateFileW(
                self->pipeName_.c_str(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                nullptr,
                OPEN_EXISTING,
                0,
                nullptr);
            if (pipe == INVALID_HANDLE_VALUE) {
                Sleep(300);
                continue;
            }
            char hello[256];
            snprintf(hello, sizeof(hello), "HELLO pid=%lu proc=%s v=1\n",
                GetCurrentProcessId(), self->proc_.c_str());
            DWORD written = 0;
            WriteFile(pipe, hello, static_cast<DWORD>(strlen(hello)), &written, nullptr);

            std::string pending;
            char buf[2048];
            while (!self->stop_.load()) {
                DWORD read = 0;
                if (!ReadFile(pipe, buf, sizeof(buf), &read, nullptr) || read == 0) {
                    break;
                }
                pending.append(buf, read);
                size_t nl;
                while ((nl = pending.find('\n')) != std::string::npos) {
                    std::string line = pending.substr(0, nl);
                    pending.erase(0, nl + 1);
                    while (!line.empty() && line.back() == '\r') line.pop_back();
                    if (line.empty()) continue;
                    std::string reply = self->HandleCommand(line);
                    DWORD off = 0;
                    while (off < reply.size()) {
                        DWORD w = 0;
                        if (!WriteFile(pipe, reply.data() + off, static_cast<DWORD>(reply.size() - off), &w, nullptr)) {
                            goto disconnected;
                        }
                        off += w;
                    }
                    if (self->stop_.load()) goto disconnected;
                }
            }
        disconnected:
            CloseHandle(pipe);
            // If launcher vanished or detached, restore native Windows appearance.
            self->RestoreAll();
            if (self->stop_.load()) {
                if (self->vts_ && self->advised_.exchange(false)) {
                    try { self->vts_->UnadviseVisualTreeChange(self); } catch (...) {}
                }
                break;
            }
            Sleep(500);
        }
        self->Release();
        return 0;
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override {
        if (!ppv) return E_POINTER;
        *ppv = nullptr;
        if (riid == IID_IUnknown || riid == IID_IObjectWithSite) {
            *ppv = static_cast<IObjectWithSite*>(this);
        } else if (riid == __uuidof(IVisualTreeServiceCallback) ||
                   riid == __uuidof(IVisualTreeServiceCallback2)) {
            *ppv = static_cast<IVisualTreeServiceCallback2*>(this);
        } else {
            return E_NOINTERFACE;
        }
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return refs_.fetch_add(1) + 1; }
    ULONG STDMETHODCALLTYPE Release() override {
        long r = refs_.fetch_sub(1) - 1;
        if (r == 0) delete this;
        return r;
    }

    HRESULT STDMETHODCALLTYPE SetSite(IUnknown* pUnkSite) override try {
        Stop();
        stop_.store(false);
        if (!pUnkSite) return S_OK;
        site_ = pUnkSite;
        site_->AddRef();

        if (SUCCEEDED(site_->QueryInterface(IID_PPV_ARGS(&diag_))) && diag_) {
            BSTR init = nullptr;
            if (SUCCEEDED(diag_->GetInitializationData(&init)) && init) {
                pipeName_.assign(init, SysStringLen(init));
                SysFreeString(init);
            }
        }
        if (FAILED(site_->QueryInterface(IID_PPV_ARGS(&vts_))) || !vts_) {
            return E_NOINTERFACE;
        }

        if (!pipeName_.empty()) {
            AddRef();
            pipeThread_ = CreateThread(nullptr, 0, &StylerTap::PipeWorker, this, 0, nullptr);
            if (!pipeThread_) Release();
        }
        HRESULT hr = vts_->AdviseVisualTreeChange(this);
        if (SUCCEEDED(hr)) advised_.store(true);
        return hr;
    } catch (...) {
        return E_FAIL;
    }

    HRESULT STDMETHODCALLTYPE GetSite(REFIID riid, void** ppvSite) override {
        if (!site_) return E_FAIL;
        return site_->QueryInterface(riid, ppvSite);
    }

    HRESULT STDMETHODCALLTYPE OnVisualTreeChange(
        ParentChildRelation rel,
        VisualElement el,
        VisualMutationType mutation) override {
        try {
            if (mutation == Remove) {
                std::lock_guard lock(mu_);
                nodes_.erase(el.Handle);
                if (auto it = tracked_.find(el.Handle); it != tracked_.end()) {
                    ++it->second->revision;
                    tracked_.erase(it);
                }
            } else if (mutation == Add && !stop_.load()) {
                NodeInfo info;
                info.parent = rel.Parent;
                info.type = Narrow(el.Type);
                info.name = Narrow(el.Name);

                std::vector<Match> matches;
                wf::IInspectable liveInsp{nullptr};
                xaml::FrameworkElement liveFe{nullptr};
                {
                    std::lock_guard lock(mu_);
                    nodes_[el.Handle] = info;
                    matches = Classify(proc_, nodes_, el.Handle, info);
                }
                // Most UI nodes are text, icons or list items. They do not
                // require a WinRT object, even during the initial tree walk.
                const bool needsParent = (proc_ == "explorer.exe" &&
                    ((EndsWith(info.type, "Border") && (info.name.empty() ||
                        info.name == "LayoutRoot" || info.name == "BackgroundBorder" ||
                        info.name == "ContentBorder" || info.name == "Border")) ||
                     (EndsWith(info.type, "Grid") && (info.name.empty() || info.name == "OverlayPanel" || info.name == "OverflowRootGrid")) ||
                     info.name == "FlatContent" || info.name == "BackgroundFill" || info.name == "BackgroundStroke")) ||
                    ((proc_ == "shellhost.exe" || proc_ == "shellexperiencehost.exe") &&
                     EndsWith(info.type, "Border") && (info.name.empty() || info.name == "LayoutRoot" ||
                     info.name == "BackgroundBorder")) ||
                    info.name == "BorderElement" || info.name == "SystemItemsAcrylic" || info.name == "MainGrid" || info.name == "RevealGrid" || info.name == "FocusGrid" ||
                    info.name == "BackgroundLayer" || info.name == "RootGridBorder";
                if (diag_ && (!matches.empty() || needsParent)) {
                    IInspectable* raw = nullptr;
                    if (SUCCEEDED(diag_->GetIInspectableFromHandle(el.Handle, &raw)) && raw) {
                        winrt::attach_abi(liveInsp, raw);
                        liveFe = liveInsp.try_as<xaml::FrameworkElement>();
                    }
                }
                if (matches.empty() && liveFe) {
                    // Never walk a live visual tree under the registry lock.
                    auto obj = liveFe.as<xaml::DependencyObject>();
                    static const std::unordered_map<InstanceHandle, NodeInfo> empty;
                    matches = Classify(proc_, empty, el.Handle, info, &obj);
                }
                if (IsInterestingForDump(info, !matches.empty())) {
                    AddDump(el.Handle, info, !matches.empty(), matches.empty() ? "" : matches[0].group);
                }
                if (!matches.empty() && liveFe) {
                    auto fe = liveFe;
                    {
                        {
                            auto& m = matches[0];
                            std::string group = m.group;
                            if (group == "menu_flyout_auto") {
                                POINT pt{};
                                GetCursorPos(&pt);
                                RECT bar{};
                                HWND tray = FindWindowW(L"Shell_TrayWnd", nullptr);
                                // The hit window often belongs to a child XAML island or
                                // the newly opened popup, not Shell_TrayWnd itself.
                                bool onBar = tray && GetWindowRect(tray, &bar) && PtInRect(&bar, pt);
                                if (!onBar) {
                                    HWND other = nullptr;
                                    while ((other = FindWindowExW(nullptr, other, L"Shell_SecondaryTrayWnd", nullptr))) {
                                        if (GetWindowRect(other, &bar) && PtInRect(&bar, pt)) {
                                            onBar = true;
                                            break;
                                        }
                                    }
                                }
                                group = onBar ? "taskbar_menu" : "start_menu_ctx";
                            }
                            if (IsBackgroundSupported(fe, m.prop)) {
                                auto entry = std::make_shared<SavedElement>();
                                entry->ref = winrt::make_weak(fe);
                                try { entry->dispatcher = fe.Dispatcher(); } catch (...) {}
                                if (!entry->dispatcher && diag_) {
                                    IInspectable* dRaw = nullptr;
                                    if (SUCCEEDED(diag_->GetDispatcher(&dRaw)) && dRaw) {
                                        wf::IInspectable dInsp{nullptr};
                                        winrt::attach_abi(dInsp, dRaw);
                                        entry->dispatcher = dInsp.try_as<core::CoreDispatcher>();
                                    }
                                }
                                entry->group = group;
                                entry->type = info.type;
                                entry->name = info.name;
                                entry->role = m.role;
                                entry->prop = m.prop;
                                {
                                    std::lock_guard lock(mu_);
                                    tracked_[el.Handle] = entry;
                                }
                                // A cached calendar or keyboard layout can receive its
                                // template background again when the popup is reopened.
                                if (group != "taskbar" && !fe.IsLoaded()) {
                                    std::weak_ptr<SavedElement> weak = entry;
                                    fe.Loaded([weak](auto const&, auto const&) {
                                        if (auto e = weak.lock(); e && e->appliedNonNormal) {
                                            auto active = e->lastStyle;
                                            ApplyToElement(e, active);
                                        }
                                    });
                                }
                                auto st = CurrentStyle(group);
                                if (st.mode != 0) {
                                    DispatchApply(entry, st);
                                }
                            }
                        }
                    }
                }
            }
        } catch (...) {}

        if (el.Type) SysFreeString(el.Type);
        if (el.Name) SysFreeString(el.Name);
        if (el.SrcInfo.FileName) SysFreeString(el.SrcInfo.FileName);
        if (el.SrcInfo.Hash) SysFreeString(el.SrcInfo.Hash);
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnElementStateChanged(
        InstanceHandle, VisualElementState, LPCWSTR) override {
        return S_OK;
    }
};

class Factory final : public IClassFactory {
    std::atomic<long> refs_{1};
public:
    Factory() { g_refs.fetch_add(1); }
    ~Factory() { g_refs.fetch_sub(1); }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override {
        if (!ppv) return E_POINTER;
        *ppv = nullptr;
        if (riid == IID_IUnknown || riid == IID_IClassFactory) {
            *ppv = static_cast<IClassFactory*>(this);
            AddRef();
            return S_OK;
        }
        return E_NOINTERFACE;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return refs_.fetch_add(1) + 1; }
    ULONG STDMETHODCALLTYPE Release() override {
        long r = refs_.fetch_sub(1) - 1;
        if (r == 0) delete this;
        return r;
    }
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer, REFIID riid, void** ppv) override {
        if (outer) return CLASS_E_NOAGGREGATION;
        auto* tap = new StylerTap();
        HRESULT hr = tap->QueryInterface(riid, ppv);
        tap->Release();
        return hr;
    }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL) override { return S_OK; }
};

STDAPI DllGetClassObject(REFCLSID rclsid, REFIID riid, LPVOID* ppv) {
    if (rclsid != CLSID_ShellStylerTap) return CLASS_E_CLASSNOTAVAILABLE;
    auto* f = new Factory();
    HRESULT hr = f->QueryInterface(riid, ppv);
    f->Release();
    return hr;
}

STDAPI DllCanUnloadNow() {
    return g_refs.load() == 0 ? S_OK : S_FALSE;
}

BOOL APIENTRY DllMain(HMODULE hMod, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        g_mod = hMod;
        DisableThreadLibraryCalls(hMod);
    }
    return TRUE;
}
