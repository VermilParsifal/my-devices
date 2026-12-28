#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <unknwn.h>
#include <sddl.h>
#ifdef GetCurrentTime
#undef GetCurrentTime
#endif
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.UI.Core.h>
#include <winrt/Windows.UI.Xaml.h>
#include <winrt/Windows.UI.Xaml.Automation.h>
#include <winrt/Windows.UI.Xaml.Controls.h>
#include <winrt/Windows.UI.Xaml.Data.h>
#include <winrt/Windows.UI.Xaml.Interop.h>
#include <winrt/Windows.UI.Xaml.Media.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cwchar>
#include <mutex>
#include <sstream>
#include <string>
#include <string_view>
#include <vector>

#pragma comment(lib, "advapi32.lib")
#pragma comment(lib, "ole32.lib")
#pragma comment(lib, "runtimeobject.lib")
#pragma comment(lib, "user32.lib")
#pragma comment(lib, "windowsapp.lib")

namespace wf = winrt::Windows::Foundation;
namespace wfc = winrt::Windows::Foundation::Collections;
namespace xaml = winrt::Windows::UI::Xaml;
namespace controls = winrt::Windows::UI::Xaml::Controls;
namespace data = winrt::Windows::UI::Xaml::Data;
namespace interop = winrt::Windows::UI::Xaml::Interop;
namespace media = winrt::Windows::UI::Xaml::Media;
namespace automation = winrt::Windows::UI::Xaml::Automation;

struct TaskbarRvas {
    uint64_t cTaskBandVftable = 0;
    uint64_t cSecondaryTaskBandVftable = 0;
    uint64_t cTaskBandGetTaskbarHost = 0;
    uint64_t taskbarHostFrameHeight = 0;
    uint64_t cSecondaryTaskBandGetTaskbarHost = 0;
    uint64_t refCountBaseDecref = 0;
    bool valid() const {
        return cTaskBandVftable && cSecondaryTaskBandVftable &&
               cTaskBandGetTaskbarHost && taskbarHostFrameHeight &&
               cSecondaryTaskBandGetTaskbarHost && refCountBaseDecref;
    }
};

struct CommandRequest {
    std::string cmd;
    std::string response;
};

struct TrackedTextBlock {
    winrt::weak_ref<controls::TextBlock> textBlock;
    int64_t textToken = 0;
};

struct TrackedIcon {
    winrt::weak_ref<xaml::FrameworkElement> iconView;
    winrt::weak_ref<xaml::FrameworkElement> container;  // ContentPresenter in StackPanel/WrapGrid
    std::vector<TrackedTextBlock> textBlocks;
    int64_t iconVisToken = 0;
    int64_t iconOpacityToken = 0;
    int64_t autoNameToken = 0;
    int64_t containerVisToken = 0;
    int64_t containerOpacityToken = 0;
    winrt::event_token loadedToken{};
    winrt::event_token dcChangedToken{};
    bool hasLoadedToken = false;
    bool hasDcToken = false;
    bool iconVisHiddenByUs = false;
    bool iconOpacityMaskedByUs = false;
    bool containerVisHiddenByUs = false;
    bool containerOpacityMaskedByUs = false;
};

struct TrackedItemVm {
    winrt::weak_ref<data::INotifyPropertyChanged> inpc;
    winrt::event_token propChangedToken{};
};

struct TrackedStack {
    winrt::weak_ref<xaml::FrameworkElement> mainStack;
    winrt::weak_ref<controls::ItemsControl> iconStack;
    winrt::weak_ref<wfc::IObservableVector<wf::IInspectable>> itemsVec;
    winrt::weak_ref<wfc::IObservableVector<wf::IInspectable>> srcVec;
    winrt::weak_ref<interop::INotifyCollectionChanged> srcIncc;
    winrt::event_token layoutUpdatedToken{};
    winrt::event_token sizeChangedToken{};
    winrt::event_token itemsVecToken{};
    winrt::event_token srcVecToken{};
    winrt::event_token srcInccToken{};
    bool hasLayoutToken = false;
    bool hasSizeToken = false;
    bool hasItemsVecToken = false;
    bool hasSrcVecToken = false;
    bool hasSrcInccToken = false;
    int64_t srcPropToken = 0;
    std::vector<TrackedItemVm> itemVms;
};

static constexpr wchar_t kMsgWndClass[] = L"MicTrayHelperMsgWnd";

#ifndef MIC_TRAY_VERSION
#define MIC_TRAY_VERSION unknown
#endif
#define MIC_TRAY_STR2(x) #x
#define MIC_TRAY_STR(x) MIC_TRAY_STR2(x)
static constexpr char kHelperVersion[] = MIC_TRAY_STR(MIC_TRAY_VERSION);

static HMODULE g_selfMod = nullptr;
static std::atomic<bool> g_initialized{false};
static std::atomic<bool> g_hidden{false};
static std::atomic<bool> g_unloading{false};
static std::atomic<bool> g_stopPipe{false};
static std::atomic<uint32_t> g_lastMicCount{0};
static std::atomic<uint32_t> g_lastHiddenCount{0};

static UINT g_initMsg = 0;
static UINT g_cmdMsg = 0;
static HWND g_msgWnd = nullptr;
static std::wstring g_pipeName;
static std::wstring g_userSid;

static TaskbarRvas g_rvas{};
static HMODULE g_taskbarMod = nullptr;
static void* g_cTaskBandVftable = nullptr;
static void* g_cSecondaryTaskBandVftable = nullptr;
using GetTaskbarHost_t = void*(WINAPI*)(void* pThis, void** result);
using Decref_t = void(WINAPI*)(void* pThis);
static GetTaskbarHost_t g_cTaskBandGetTaskbarHost = nullptr;
static GetTaskbarHost_t g_cSecondaryTaskBandGetTaskbarHost = nullptr;
static void* g_taskbarHostFrameHeight = nullptr;
static Decref_t g_refCountDecref = nullptr;

static int g_inApplyDepth = 0;
static std::vector<TrackedIcon> g_trackedIcons;
static std::vector<TrackedStack> g_trackedStacks;

// Optional microsecond event trace for verifying zero-flicker behavior.
struct TraceState {
    bool enabled = false;
    int64_t qpcFreq = 1;
    int64_t startQpc = 0;
    uint32_t renderTicks = 0;
    uint32_t visibleMicFrames = 0;
    uint32_t visibleEmptyMainStackFrames = 0;
    winrt::event_token renderingToken{};
    bool hasRenderingToken = false;
    std::vector<std::string> events;
    static constexpr size_t kMaxEvents = 256;
};
static TraceState g_trace;

struct ApplyGuard {
    ApplyGuard() { g_inApplyDepth++; }
    ~ApplyGuard() { g_inApplyDepth--; }
};

static std::string WideToUtf8(std::wstring_view w) {
    if (w.empty()) return {};
    int len = WideCharToMultiByte(CP_UTF8, 0, w.data(), (int)w.size(), nullptr, 0, nullptr, nullptr);
    std::string out(len, '\0');
    WideCharToMultiByte(CP_UTF8, 0, w.data(), (int)w.size(), out.data(), len, nullptr, nullptr);
    return out;
}

static void TraceLog(std::string_view msg) {
    if (!g_trace.enabled) return;
    LARGE_INTEGER now{};
    QueryPerformanceCounter(&now);
    double ms = (double)(now.QuadPart - g_trace.startQpc) * 1000.0 / (double)g_trace.qpcFreq;
    char prefix[32];
    sprintf_s(prefix, "[%9.3fms] ", ms);
    if (g_trace.events.size() >= TraceState::kMaxEvents) {
        g_trace.events.erase(g_trace.events.begin());
    }
    std::string line = prefix;
    line.append(msg);
    g_trace.events.push_back(std::move(line));
}

static std::wstring ToLowerCopy(std::wstring_view s) {
    if (s.empty()) return {};
    std::wstring out(s);
    CharLowerBuffW(out.data(), static_cast<DWORD>(out.size()));
    return out;
}

static bool IsMicrophoneGlyph(std::wstring_view text) {
    if (text.size() != 1) {
        return false;
    }
    switch (text[0]) {
        case L'\uE361':  // Private Use microphone
        case L'\uE720':  // Microphone
        case L'\uEC71':  // MicOn
        case L'\uF47F':  // Microphone + Geolocation
            return true;
        default:
            return false;
    }
}

static bool IsMicrophoneAutomationName(std::wstring_view name) {
    if (name.empty()) {
        return false;
    }
    std::wstring lower = ToLowerCopy(name);
    return lower.find(L"микрофон") != std::wstring::npos ||
           lower.find(L"microphone") != std::wstring::npos;
}

static std::wstring GetCurrentUserSidString() {
    HANDLE token = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) {
        return {};
    }
    DWORD size = 0;
    GetTokenInformation(token, TokenUser, nullptr, 0, &size);
    std::vector<uint8_t> buf(size);
    std::wstring result;
    if (size > 0 && GetTokenInformation(token, TokenUser, buf.data(), size, &size)) {
        LPWSTR sidStr = nullptr;
        auto* tu = reinterpret_cast<TOKEN_USER*>(buf.data());
        if (ConvertSidToStringSidW(tu->User.Sid, &sidStr) && sidStr) {
            result = sidStr;
            LocalFree(sidStr);
        }
    }
    CloseHandle(token);
    return result;
}

static std::wstring BuildPipeName() {
    DWORD sessionId = 0;
    ProcessIdToSessionId(GetCurrentProcessId(), &sessionId);
    g_userSid = GetCurrentUserSidString();
    wchar_t name[256];
    swprintf_s(name, L"\\\\.\\pipe\\MicTrayToggle_%lu", sessionId);
    return name;
}

static std::string InspectObjectClass(wf::IInspectable const& obj) {
    if (!obj) return "<null>";
    try {
        return WideToUtf8(winrt::get_class_name(obj));
    } catch (...) {
        return "<err>";
    }
}

static xaml::FrameworkElement FindChildByName(xaml::FrameworkElement const& elem, std::wstring_view name) {
    int count = media::VisualTreeHelper::GetChildrenCount(elem);
    for (int i = 0; i < count; i++) {
        auto child = media::VisualTreeHelper::GetChild(elem, i).try_as<xaml::FrameworkElement>();
        if (child && child.Name() == name) {
            return child;
        }
    }
    return nullptr;
}

static xaml::FrameworkElement FindChildByClassName(xaml::FrameworkElement const& elem, std::wstring_view className) {
    int count = media::VisualTreeHelper::GetChildrenCount(elem);
    for (int i = 0; i < count; i++) {
        auto child = media::VisualTreeHelper::GetChild(elem, i).try_as<xaml::FrameworkElement>();
        if (child && winrt::get_class_name(child) == className) {
            return child;
        }
    }
    return nullptr;
}

static xaml::FrameworkElement FindDescendantByName(xaml::FrameworkElement const& elem, std::wstring_view name, int depth = 0) {
    if (!elem || depth > 24) return nullptr;
    int count = media::VisualTreeHelper::GetChildrenCount(elem);
    for (int i = 0; i < count; i++) {
        auto child = media::VisualTreeHelper::GetChild(elem, i).try_as<xaml::FrameworkElement>();
        if (!child) continue;
        if (child.Name() == name) {
            return child;
        }
        if (auto found = FindDescendantByName(child, name, depth + 1)) {
            return found;
        }
    }
    return nullptr;
}

static void CollectDescendantsByClass(xaml::FrameworkElement const& elem,
                                      std::wstring_view className,
                                      std::vector<xaml::FrameworkElement>& out,
                                      int depth = 0) {
    if (!elem || depth > 24) return;
    int count = media::VisualTreeHelper::GetChildrenCount(elem);
    for (int i = 0; i < count; i++) {
        auto child = media::VisualTreeHelper::GetChild(elem, i).try_as<xaml::FrameworkElement>();
        if (!child) continue;
        if (winrt::get_class_name(child) == className) {
            out.push_back(child);
        }
        CollectDescendantsByClass(child, className, out, depth + 1);
    }
}

static xaml::FrameworkElement GetIconContentGrid(xaml::FrameworkElement const& iconView) {
    auto child = FindChildByName(iconView, L"ContainerGrid");
    if (!child) return nullptr;
    child = FindChildByName(child, L"ContentPresenter");
    if (!child) return nullptr;
    return FindChildByName(child, L"ContentGrid");
}

static std::vector<controls::TextBlock> GetInnerTextBlocks(xaml::FrameworkElement const& iconView, bool* outHasNonTextContent = nullptr) {
    std::vector<controls::TextBlock> result;
    if (outHasNonTextContent) *outHasNonTextContent = false;
    auto contentGrid = GetIconContentGrid(iconView);
    if (!contentGrid) return result;

    int count = media::VisualTreeHelper::GetChildrenCount(contentGrid);
    for (int i = 0; i < count; i++) {
        auto c = media::VisualTreeHelper::GetChild(contentGrid, i).try_as<xaml::FrameworkElement>();
        if (!c) continue;
        auto cls = winrt::get_class_name(c);
        if (cls != L"SystemTray.TextIconContent") {
            if (outHasNonTextContent) *outHasNonTextContent = true;
            continue;
        }
        auto innerGrid = FindChildByName(c, L"ContainerGrid");
        if (!innerGrid) continue;
        const wchar_t* layers[] = {L"Base", L"AccentOverlay", L"Underlay"};
        for (auto* layer : layers) {
            auto adaptive = FindChildByName(innerGrid, layer);
            if (!adaptive) continue;
            auto tb = FindChildByName(adaptive, L"InnerTextBlock").try_as<controls::TextBlock>();
            if (tb) result.push_back(tb);
        }
    }
    return result;
}

static xaml::FrameworkElement GetItemContainerOfIcon(xaml::FrameworkElement const& iconView) {
    auto parent = media::VisualTreeHelper::GetParent(iconView).try_as<xaml::FrameworkElement>();
    if (!parent) return nullptr;
    auto cls = winrt::get_class_name(parent);
    if (cls == L"Windows.UI.Xaml.Controls.ContentPresenter" ||
        cls == L"Windows.UI.Xaml.Controls.ListViewItem") {
        // Ensure parent's parent is the items panel (not ContainerGrid inside IconView).
        auto gp = media::VisualTreeHelper::GetParent(parent);
        if (gp && (gp.try_as<controls::StackPanel>() || gp.try_as<controls::WrapGrid>() ||
                   gp.try_as<controls::Panel>())) {
            return parent;
        }
    }
    return nullptr;
}

static void UpdateMainStackWrapGridOfIcon(xaml::FrameworkElement const& iconView) {
    auto contentPresenter = media::VisualTreeHelper::GetParent(iconView).try_as<xaml::FrameworkElement>();
    auto wrapGrid = contentPresenter
                        ? media::VisualTreeHelper::GetParent(contentPresenter).try_as<controls::WrapGrid>()
                        : nullptr;
    if (!wrapGrid) return;

    int columns = wrapGrid.MaximumRowsOrColumns();
    double itemHeight = wrapGrid.ItemHeight();
    if (columns <= 0 || itemHeight <= 0 || std::isnan(itemHeight)) return;

    int total = media::VisualTreeHelper::GetChildrenCount(wrapGrid);
    int visibleCount = 0;
    for (int i = 0; i < total; i++) {
        auto container = media::VisualTreeHelper::GetChild(wrapGrid, i).try_as<xaml::FrameworkElement>();
        if (!container) continue;
        bool hidden = container.Visibility() == xaml::Visibility::Collapsed;
        if (!hidden) {
            auto iv = FindChildByName(container, L"SystemTrayIcon");
            hidden = iv && iv.Visibility() == xaml::Visibility::Collapsed;
        }
        if (!hidden) visibleCount++;
    }

    if (visibleCount < total) {
        int visibleRows = (visibleCount + columns - 1) / columns;
        double target = visibleRows * itemHeight;
        if (wrapGrid.MaxHeight() != target) {
            wrapGrid.MaxHeight(target);
        }
    } else if (!std::isinf(wrapGrid.MaxHeight())) {
        wrapGrid.ClearValue(xaml::FrameworkElement::MaxHeightProperty());
    }
}

enum class IconKind {
    UnknownPending,
    Mic,
    Other,
};

static IconKind ClassifyIcon(xaml::FrameworkElement const& iconView,
                             std::vector<controls::TextBlock> const& textBlocks,
                             bool hasNonTextContent,
                             std::wstring* outReason = nullptr,
                             std::wstring* outGlyphs = nullptr) {
    bool anyText = false;
    for (auto const& tb : textBlocks) {
        if (!tb) continue;
        auto text = tb.Text();
        if (!text.empty()) {
            anyText = true;
            if (outGlyphs) {
                for (wchar_t ch : text) {
                    wchar_t buf[16];
                    swprintf_s(buf, L"U+%04X ", (unsigned int)ch);
                    *outGlyphs += buf;
                }
            }
            if (IsMicrophoneGlyph(text)) {
                if (outReason) *outReason = L"glyph";
                return IconKind::Mic;
            }
        }
    }

    auto autoName = automation::AutomationProperties::GetName(iconView);
    if (!autoName.empty()) {
        if (IsMicrophoneAutomationName(autoName)) {
            if (outReason) *outReason = L"automation_name";
            return IconKind::Mic;
        }
        return IconKind::Other;
    }

    if (hasNonTextContent || anyText) {
        return IconKind::Other;
    }

    // Neither text glyph nor automation name nor non-text content is populated yet.
    return IconKind::UnknownPending;
}

static bool InitTaskbarSymbols(const TaskbarRvas& rvas, std::string& err) {
    if (!rvas.valid()) {
        err = "invalid_rvas";
        return false;
    }
    HMODULE mod = GetModuleHandleW(L"Taskbar.dll");
    if (!mod) {
        mod = LoadLibraryExW(L"Taskbar.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
    if (!mod) {
        err = "taskbar_dll_not_loaded";
        return false;
    }
    BYTE* base = reinterpret_cast<BYTE*>(mod);
    auto* frameHeightPtr = base + rvas.taskbarHostFrameHeight;
    if (!(frameHeightPtr[0] == 0x48 && frameHeightPtr[1] == 0x83 && frameHeightPtr[2] == 0xEC &&
          frameHeightPtr[4] == 0x48 && frameHeightPtr[5] == 0x83 && frameHeightPtr[6] == 0xC1 &&
          frameHeightPtr[7] <= 0x7F)) {
        err = "unexpected_frameheight_prologue";
        return false;
    }

    g_rvas = rvas;
    g_taskbarMod = mod;
    g_cTaskBandVftable = base + rvas.cTaskBandVftable;
    g_cSecondaryTaskBandVftable = base + rvas.cSecondaryTaskBandVftable;
    g_cTaskBandGetTaskbarHost = reinterpret_cast<GetTaskbarHost_t>(base + rvas.cTaskBandGetTaskbarHost);
    g_cSecondaryTaskBandGetTaskbarHost = reinterpret_cast<GetTaskbarHost_t>(base + rvas.cSecondaryTaskBandGetTaskbarHost);
    g_taskbarHostFrameHeight = frameHeightPtr;
    g_refCountDecref = reinterpret_cast<Decref_t>(base + rvas.refCountBaseDecref);
    return true;
}

static xaml::XamlRoot XamlRootFromTaskbarHostSharedPtr(void* taskbarHostSharedPtr[2]) {
    if (!taskbarHostSharedPtr[0] && !taskbarHostSharedPtr[1]) {
        return nullptr;
    }
    size_t offset = 0x10;
    const BYTE* b = reinterpret_cast<const BYTE*>(g_taskbarHostFrameHeight);
    if (b && b[0] == 0x48 && b[1] == 0x83 && b[2] == 0xEC &&
        b[4] == 0x48 && b[5] == 0x83 && b[6] == 0xC1 && b[7] <= 0x7F) {
        offset = b[7];
    }

    xaml::FrameworkElement taskbarElement = nullptr;
    if (taskbarHostSharedPtr[0]) {
        auto* elemIUnk = *reinterpret_cast<IUnknown**>(reinterpret_cast<BYTE*>(taskbarHostSharedPtr[0]) + offset);
        if (elemIUnk) {
            elemIUnk->QueryInterface(winrt::guid_of<xaml::FrameworkElement>(), winrt::put_abi(taskbarElement));
        }
    }
    xaml::XamlRoot result = taskbarElement ? taskbarElement.XamlRoot() : nullptr;
    if (taskbarHostSharedPtr[1]) {
        g_refCountDecref(taskbarHostSharedPtr[1]);
    }
    return result;
}

static xaml::XamlRoot GetTaskbarXamlRoot(HWND hTaskbarWnd) {
    if (!g_cTaskBandVftable || !g_cTaskBandGetTaskbarHost) return nullptr;
    HWND hTaskSwWnd = reinterpret_cast<HWND>(GetPropW(hTaskbarWnd, L"TaskbandHWND"));
    if (!hTaskSwWnd) return nullptr;
    void* taskBand = reinterpret_cast<void*>(GetWindowLongPtrW(hTaskSwWnd, 0));
    if (!taskBand) return nullptr;
    void* ptr = taskBand;
    for (int i = 0; i < 20; i++) {
        if (*reinterpret_cast<void**>(ptr) == g_cTaskBandVftable) {
            void* shared[2]{};
            g_cTaskBandGetTaskbarHost(ptr, shared);
            return XamlRootFromTaskbarHostSharedPtr(shared);
        }
        ptr = reinterpret_cast<void**>(ptr) + 1;
    }
    return nullptr;
}

static xaml::XamlRoot GetSecondaryTaskbarXamlRoot(HWND hSecondaryWnd) {
    if (!g_cSecondaryTaskBandVftable || !g_cSecondaryTaskBandGetTaskbarHost) return nullptr;
    HWND hTaskSwWnd = FindWindowExW(hSecondaryWnd, nullptr, L"WorkerW", nullptr);
    if (!hTaskSwWnd) return nullptr;
    void* taskBand = reinterpret_cast<void*>(GetWindowLongPtrW(hTaskSwWnd, 0));
    if (!taskBand) return nullptr;
    void* ptr = taskBand;
    for (int i = 0; i < 20; i++) {
        if (*reinterpret_cast<void**>(ptr) == g_cSecondaryTaskBandVftable) {
            void* shared[2]{};
            g_cSecondaryTaskBandGetTaskbarHost(ptr, shared);
            return XamlRootFromTaskbarHostSharedPtr(shared);
        }
        ptr = reinterpret_cast<void**>(ptr) + 1;
    }
    return nullptr;
}

static std::vector<xaml::XamlRoot> CollectTaskbarXamlRoots() {
    std::vector<xaml::XamlRoot> roots;
    EnumThreadWindows(
        GetCurrentThreadId(),
        [](HWND hWnd, LPARAM lParam) -> BOOL {
            auto* list = reinterpret_cast<std::vector<xaml::XamlRoot>*>(lParam);
            wchar_t cls[64]{};
            if (!GetClassNameW(hWnd, cls, ARRAYSIZE(cls))) return TRUE;
            try {
                xaml::XamlRoot root = nullptr;
                if (_wcsicmp(cls, L"Shell_TrayWnd") == 0) {
                    root = GetTaskbarXamlRoot(hWnd);
                } else if (_wcsicmp(cls, L"Shell_SecondaryTrayWnd") == 0) {
                    root = GetSecondaryTaskbarXamlRoot(hWnd);
                }
                if (root) list->push_back(root);
            } catch (...) {
            }
            return TRUE;
        },
        reinterpret_cast<LPARAM>(&roots));
    return roots;
}

static void RestoreIconState(TrackedIcon& state) {
    ApplyGuard guard;
    try {
        if (auto iv = state.iconView.get()) {
            if (state.iconVisHiddenByUs) {
                iv.Visibility(xaml::Visibility::Visible);
                state.iconVisHiddenByUs = false;
            }
            if (state.iconOpacityMaskedByUs) {
                iv.ClearValue(xaml::UIElement::OpacityProperty());
                state.iconOpacityMaskedByUs = false;
            }
        }
        if (auto cont = state.container.get()) {
            if (state.containerVisHiddenByUs) {
                cont.Visibility(xaml::Visibility::Visible);
                state.containerVisHiddenByUs = false;
            }
            if (state.containerOpacityMaskedByUs) {
                cont.ClearValue(xaml::UIElement::OpacityProperty());
                state.containerOpacityMaskedByUs = false;
            }
        }
        if (auto iv = state.iconView.get()) {
            UpdateMainStackWrapGridOfIcon(iv);
        }
    } catch (...) {
    }
}

static void UnhookTrackedIcon(TrackedIcon& s) {
    try {
        for (auto& t : s.textBlocks) {
            if (auto tb = t.textBlock.get()) {
                if (t.textToken) tb.UnregisterPropertyChangedCallback(controls::TextBlock::TextProperty(), t.textToken);
            }
        }
        s.textBlocks.clear();
        if (auto iv = s.iconView.get()) {
            if (s.iconVisToken) iv.UnregisterPropertyChangedCallback(xaml::UIElement::VisibilityProperty(), s.iconVisToken);
            if (s.iconOpacityToken) iv.UnregisterPropertyChangedCallback(xaml::UIElement::OpacityProperty(), s.iconOpacityToken);
            if (s.autoNameToken) iv.UnregisterPropertyChangedCallback(automation::AutomationProperties::NameProperty(), s.autoNameToken);
            if (s.hasLoadedToken) iv.Loaded(s.loadedToken);
            if (s.hasDcToken) iv.DataContextChanged(s.dcChangedToken);
        }
        if (auto cont = s.container.get()) {
            if (s.containerVisToken) cont.UnregisterPropertyChangedCallback(xaml::UIElement::VisibilityProperty(), s.containerVisToken);
            if (s.containerOpacityToken) cont.UnregisterPropertyChangedCallback(xaml::UIElement::OpacityProperty(), s.containerOpacityToken);
        }
    } catch (...) {
    }
    s.iconVisToken = 0;
    s.iconOpacityToken = 0;
    s.autoNameToken = 0;
    s.containerVisToken = 0;
    s.containerOpacityToken = 0;
    s.hasLoadedToken = false;
    s.hasDcToken = false;
}

static void UnhookTrackedStack(TrackedStack& st) {
    try {
        if (auto ms = st.mainStack.get()) {
            if (st.hasLayoutToken) ms.LayoutUpdated(st.layoutUpdatedToken);
            if (st.hasSizeToken) ms.SizeChanged(st.sizeChangedToken);
        }
        if (auto ic = st.iconStack.get()) {
            if (st.srcPropToken) ic.UnregisterPropertyChangedCallback(controls::ItemsControl::ItemsSourceProperty(), st.srcPropToken);
        }
        if (auto v = st.itemsVec.get()) {
            if (st.hasItemsVecToken) v.VectorChanged(st.itemsVecToken);
        }
        if (auto sv = st.srcVec.get()) {
            if (st.hasSrcVecToken) sv.VectorChanged(st.srcVecToken);
        }
        if (auto incc = st.srcIncc.get()) {
            if (st.hasSrcInccToken) incc.CollectionChanged(st.srcInccToken);
        }
        for (auto& vm : st.itemVms) {
            if (auto p = vm.inpc.get()) {
                p.PropertyChanged(vm.propChangedToken);
            }
        }
        st.itemVms.clear();
    } catch (...) {
    }
    st.hasLayoutToken = false;
    st.hasSizeToken = false;
    st.hasItemsVecToken = false;
    st.hasSrcVecToken = false;
    st.hasSrcInccToken = false;
    st.srcPropToken = 0;
}

static void StopTracing() {
    if (g_trace.hasRenderingToken) {
        try {
            media::CompositionTarget::Rendering(g_trace.renderingToken);
        } catch (...) {
        }
        g_trace.hasRenderingToken = false;
    }
    g_trace.enabled = false;
}

static void ClearTrackedCallbacks() {
    StopTracing();
    for (auto& s : g_trackedIcons) {
        UnhookTrackedIcon(s);
        RestoreIconState(s);
    }
    g_trackedIcons.clear();

    for (auto& st : g_trackedStacks) {
        UnhookTrackedStack(st);
    }
    g_trackedStacks.clear();
}

static void FastSyncTrackedStacks(std::string_view reason);

static void EnsureTextBlockHooks(TrackedIcon& state, std::vector<controls::TextBlock> const& liveTextBlocks) {
    // Drop dead or stale textblock hooks.
    std::erase_if(state.textBlocks, [&](TrackedTextBlock& t) {
        auto tb = t.textBlock.get();
        if (!tb) return true;
        for (auto const& live : liveTextBlocks) {
            if (live == tb) return false;
        }
        try {
            if (t.textToken) tb.UnregisterPropertyChangedCallback(controls::TextBlock::TextProperty(), t.textToken);
        } catch (...) {}
        return true;
    });

    auto ivWeak = state.iconView;
    for (auto const& tb : liveTextBlocks) {
        if (!tb) continue;
        bool already = false;
        for (auto const& t : state.textBlocks) {
            if (t.textBlock.get() == tb) {
                already = true;
                break;
            }
        }
        if (already) continue;
        TrackedTextBlock entry;
        entry.textBlock = winrt::make_weak(tb);
        entry.textToken = tb.RegisterPropertyChangedCallback(
            controls::TextBlock::TextProperty(),
            [ivWeak](xaml::DependencyObject const&, xaml::DependencyProperty const&) {
                if (g_unloading.load() || g_inApplyDepth > 0) return;
                TraceLog("evt:TextChanged");
                FastSyncTrackedStacks("TextChanged");
            });
        state.textBlocks.push_back(entry);
    }
}

static void ApplyIconVisibility(TrackedIcon& state, std::string_view trigger) {
    if (g_unloading.load()) return;
    auto iv = state.iconView.get();
    if (!iv) return;

    auto cont = state.container.get();
    if (!cont) {
        cont = GetItemContainerOfIcon(iv);
        if (cont) {
            state.container = winrt::make_weak(cont);
            state.containerVisToken = cont.RegisterPropertyChangedCallback(
                xaml::UIElement::VisibilityProperty(),
                [](xaml::DependencyObject const&, xaml::DependencyProperty const&) {
                    if (g_unloading.load() || g_inApplyDepth > 0) return;
                    TraceLog("evt:ContainerVisChanged");
                    FastSyncTrackedStacks("ContainerVisChanged");
                });
            state.containerOpacityToken = cont.RegisterPropertyChangedCallback(
                xaml::UIElement::OpacityProperty(),
                [](xaml::DependencyObject const&, xaml::DependencyProperty const&) {
                    if (g_unloading.load() || g_inApplyDepth > 0) return;
                    TraceLog("evt:ContainerOpacityChanged");
                    FastSyncTrackedStacks("ContainerOpacityChanged");
                });
        }
    }

    bool hasNonText = false;
    auto tbs = GetInnerTextBlocks(iv, &hasNonText);
    EnsureTextBlockHooks(state, tbs);

    std::wstring reason;
    std::wstring glyphs;
    IconKind kind = ClassifyIcon(iv, tbs, hasNonText, &reason, &glyphs);
    bool hideMode = g_hidden.load();

    // Hide both container and IconView for confirmed mic icons.
    // For brand-new uninitialized icons (no glyph, no automation name, no non-text content),
    // temporarily mask Opacity to prevent a 1-frame BackgroundBorder flash until binding populates.
    bool wantCollapse = hideMode && (kind == IconKind::Mic);
    bool wantMaskOpacity = hideMode && (kind == IconKind::Mic || kind == IconKind::UnknownPending);

    ApplyGuard guard;
    try {
        bool changed = false;
        if (wantCollapse) {
            if (cont) {
                if (cont.Opacity() != 0.0) {
                    cont.Opacity(0.0);
                    changed = true;
                }
                state.containerOpacityMaskedByUs = true;
                if (cont.Visibility() != xaml::Visibility::Collapsed) {
                    cont.Visibility(xaml::Visibility::Collapsed);
                    changed = true;
                }
                state.containerVisHiddenByUs = true;
            }
            if (iv.Opacity() != 0.0) {
                iv.Opacity(0.0);
                changed = true;
            }
            state.iconOpacityMaskedByUs = true;
            if (iv.Visibility() != xaml::Visibility::Collapsed) {
                iv.Visibility(xaml::Visibility::Collapsed);
                changed = true;
            }
            state.iconVisHiddenByUs = true;
            UpdateMainStackWrapGridOfIcon(iv);
            if (changed && g_trace.enabled) {
                std::ostringstream os;
                os << "hide(" << trigger << ") kind=Mic reason=" << WideToUtf8(reason)
                   << " glyph=" << WideToUtf8(glyphs) << " cont=" << (cont ? 1 : 0);
                TraceLog(os.str());
            }
        } else if (wantMaskOpacity) {
            // Leave Visibility alone so XAML finishes template/binding realization.
            if (state.containerVisHiddenByUs && cont) {
                if (cont.Visibility() != xaml::Visibility::Visible) cont.Visibility(xaml::Visibility::Visible);
                state.containerVisHiddenByUs = false;
                changed = true;
            }
            if (state.iconVisHiddenByUs) {
                if (iv.Visibility() != xaml::Visibility::Visible) iv.Visibility(xaml::Visibility::Visible);
                state.iconVisHiddenByUs = false;
                changed = true;
            }
            if (cont) {
                if (cont.Opacity() != 0.0) {
                    cont.Opacity(0.0);
                    changed = true;
                }
                state.containerOpacityMaskedByUs = true;
            }
            if (iv.Opacity() != 0.0) {
                iv.Opacity(0.0);
                changed = true;
            }
            state.iconOpacityMaskedByUs = true;
            if (changed && g_trace.enabled) {
                std::ostringstream os;
                os << "mask(" << trigger << ") kind=Pending cont=" << (cont ? 1 : 0);
                TraceLog(os.str());
            }
        } else {
            if (state.iconVisHiddenByUs) {
                if (iv.Visibility() != xaml::Visibility::Visible) {
                    iv.Visibility(xaml::Visibility::Visible);
                    changed = true;
                }
                state.iconVisHiddenByUs = false;
            }
            if (state.iconOpacityMaskedByUs) {
                iv.ClearValue(xaml::UIElement::OpacityProperty());
                state.iconOpacityMaskedByUs = false;
                changed = true;
            }
            if (cont) {
                if (state.containerVisHiddenByUs) {
                    if (cont.Visibility() != xaml::Visibility::Visible) {
                        cont.Visibility(xaml::Visibility::Visible);
                        changed = true;
                    }
                    state.containerVisHiddenByUs = false;
                }
                if (state.containerOpacityMaskedByUs) {
                    cont.ClearValue(xaml::UIElement::OpacityProperty());
                    state.containerOpacityMaskedByUs = false;
                    changed = true;
                }
            }
            UpdateMainStackWrapGridOfIcon(iv);
            if (changed && g_trace.enabled) {
                std::ostringstream os;
                os << "show(" << trigger << ") kind=" << (kind == IconKind::Mic ? "Mic" : "Other");
                TraceLog(os.str());
            }
        }
    } catch (...) {
    }
}

static TrackedIcon* EnsureTrackedIcon(xaml::FrameworkElement const& iv) {
    for (auto& s : g_trackedIcons) {
        if (s.iconView.get() == iv) {
            return &s;
        }
    }
    TrackedIcon ns;
    ns.iconView = winrt::make_weak(iv);
    ns.iconVisToken = iv.RegisterPropertyChangedCallback(
        xaml::UIElement::VisibilityProperty(),
        [](xaml::DependencyObject const&, xaml::DependencyProperty const&) {
            if (g_unloading.load() || g_inApplyDepth > 0) return;
            TraceLog("evt:IconVisChanged");
            FastSyncTrackedStacks("IconVisChanged");
        });
    ns.iconOpacityToken = iv.RegisterPropertyChangedCallback(
        xaml::UIElement::OpacityProperty(),
        [](xaml::DependencyObject const&, xaml::DependencyProperty const&) {
            if (g_unloading.load() || g_inApplyDepth > 0) return;
            TraceLog("evt:IconOpacityChanged");
            FastSyncTrackedStacks("IconOpacityChanged");
        });
    ns.autoNameToken = iv.RegisterPropertyChangedCallback(
        automation::AutomationProperties::NameProperty(),
        [](xaml::DependencyObject const&, xaml::DependencyProperty const&) {
            if (g_unloading.load() || g_inApplyDepth > 0) return;
            TraceLog("evt:AutoNameChanged");
            FastSyncTrackedStacks("AutoNameChanged");
        });
    ns.loadedToken = iv.Loaded([](wf::IInspectable const&, xaml::RoutedEventArgs const&) {
        if (g_unloading.load() || g_inApplyDepth > 0) return;
        TraceLog("evt:IconLoaded");
        FastSyncTrackedStacks("IconLoaded");
    });
    ns.hasLoadedToken = true;
    ns.dcChangedToken = iv.DataContextChanged([](xaml::FrameworkElement const&, xaml::DataContextChangedEventArgs const&) {
        if (g_unloading.load() || g_inApplyDepth > 0) return;
        TraceLog("evt:DataContextChanged");
        FastSyncTrackedStacks("DataContextChanged");
    });
    ns.hasDcToken = true;
    g_trackedIcons.push_back(std::move(ns));
    return &g_trackedIcons.back();
}

static void EnsureItemVmHooks(TrackedStack& ts, controls::ItemsControl const& ic) {
    // Prune dead VMs.
    std::erase_if(ts.itemVms, [](TrackedItemVm& vm) { return !vm.inpc.get(); });

    if (!ic) return;
    try {
        auto items = ic.Items();
        if (!items) return;
        uint32_t count = items.Size();
        for (uint32_t i = 0; i < count; i++) {
            auto item = items.GetAt(i);
            auto inpc = item ? item.try_as<data::INotifyPropertyChanged>() : nullptr;
            if (!inpc) continue;
            bool found = false;
            for (auto const& existing : ts.itemVms) {
                if (existing.inpc.get() == inpc) {
                    found = true;
                    break;
                }
            }
            if (found) continue;
            TrackedItemVm entry;
            entry.inpc = winrt::make_weak(inpc);
            entry.propChangedToken = inpc.PropertyChanged(
                [](wf::IInspectable const&, data::PropertyChangedEventArgs const& args) {
                    if (g_unloading.load() || g_inApplyDepth > 0) return;
                    if (g_trace.enabled) {
                        TraceLog("evt:VmPropChanged:" + WideToUtf8(args.PropertyName()));
                    }
                    FastSyncTrackedStacks("VmPropChanged");
                });
            ts.itemVms.push_back(std::move(entry));
        }
    } catch (...) {
    }
}

static void EnsureItemsSourceHooks(TrackedStack& ts, controls::ItemsControl const& ic) {
    if (!ic) return;
    try {
        auto src = ic.ItemsSource();
        auto newVec = src ? src.try_as<wfc::IObservableVector<wf::IInspectable>>() : nullptr;
        auto curVec = ts.srcVec.get();
        if (newVec != curVec) {
            if (curVec && ts.hasSrcVecToken) {
                curVec.VectorChanged(ts.srcVecToken);
                ts.hasSrcVecToken = false;
            }
            ts.srcVec = newVec ? winrt::make_weak(newVec) : nullptr;
            if (newVec) {
                ts.srcVecToken = newVec.VectorChanged(
                    [](wfc::IObservableVector<wf::IInspectable> const&, wfc::IVectorChangedEventArgs const& args) {
                        if (g_unloading.load() || g_inApplyDepth > 0) return;
                        if (g_trace.enabled) {
                            char buf[64];
                            sprintf_s(buf, "evt:SrcVectorChanged(%d,idx=%u)", (int)args.CollectionChange(), args.Index());
                            TraceLog(buf);
                        }
                        FastSyncTrackedStacks("SrcVectorChanged");
                    });
                ts.hasSrcVecToken = true;
            }
        }

        auto newIncc = src ? src.try_as<interop::INotifyCollectionChanged>() : nullptr;
        auto curIncc = ts.srcIncc.get();
        if (newIncc != curIncc) {
            if (curIncc && ts.hasSrcInccToken) {
                curIncc.CollectionChanged(ts.srcInccToken);
                ts.hasSrcInccToken = false;
            }
            ts.srcIncc = newIncc ? winrt::make_weak(newIncc) : nullptr;
            if (newIncc) {
                ts.srcInccToken = newIncc.CollectionChanged(
                    [](wf::IInspectable const&, interop::NotifyCollectionChangedEventArgs const&) {
                        if (g_unloading.load() || g_inApplyDepth > 0) return;
                        TraceLog("evt:SrcCollectionChanged");
                        FastSyncTrackedStacks("SrcCollectionChanged");
                    });
                ts.hasSrcInccToken = true;
            }
        }
    } catch (...) {
    }
}

static void SyncStack(TrackedStack& ts,
                      std::string_view trigger,
                      uint32_t& micCount,
                      uint32_t& hiddenCount,
                      std::ostringstream* dump) {
    auto ms = ts.mainStack.get();
    if (!ms) return;

    auto ic = ts.iconStack.get();
    if (!ic) {
        auto found = FindDescendantByName(ms, L"IconStack").try_as<controls::ItemsControl>();
        if (found) {
            ic = found;
            ts.iconStack = winrt::make_weak(ic);
            ts.srcPropToken = ic.RegisterPropertyChangedCallback(
                controls::ItemsControl::ItemsSourceProperty(),
                [](xaml::DependencyObject const&, xaml::DependencyProperty const&) {
                    if (g_unloading.load() || g_inApplyDepth > 0) return;
                    TraceLog("evt:ItemsSourceChanged");
                    FastSyncTrackedStacks("ItemsSourceChanged");
                });
            auto items = ic.Items();
            auto itemsObs = items ? items.try_as<wfc::IObservableVector<wf::IInspectable>>() : nullptr;
            if (itemsObs) {
                ts.itemsVec = winrt::make_weak(itemsObs);
                ts.itemsVecToken = itemsObs.VectorChanged(
                    [](wfc::IObservableVector<wf::IInspectable> const&, wfc::IVectorChangedEventArgs const& args) {
                        if (g_unloading.load() || g_inApplyDepth > 0) return;
                        if (g_trace.enabled) {
                            char buf[64];
                            sprintf_s(buf, "evt:ItemsVectorChanged(%d,idx=%u)", (int)args.CollectionChange(), args.Index());
                            TraceLog(buf);
                        }
                        FastSyncTrackedStacks("ItemsVectorChanged");
                    });
                ts.hasItemsVecToken = true;
            }
        }
    }

    if (ic) {
        EnsureItemsSourceHooks(ts, ic);
        EnsureItemVmHooks(ts, ic);
    }

    std::vector<xaml::FrameworkElement> icons;
    CollectDescendantsByClass(ms, L"SystemTray.IconView", icons);

    if (dump) {
        *dump << "  MainStack sz=" << ms.ActualWidth() << "x" << ms.ActualHeight()
              << " icon_views=" << icons.size()
              << " items=" << (ic && ic.Items() ? ic.Items().Size() : 0) << "\n";
    }

    for (auto& iv : icons) {
        if (iv.Name() != L"SystemTrayIcon") continue;
        TrackedIcon* state = EnsureTrackedIcon(iv);
        ApplyIconVisibility(*state, trigger);

        bool hasNonText = false;
        auto tbs = GetInnerTextBlocks(iv, &hasNonText);
        std::wstring reason;
        std::wstring glyphs;
        IconKind kind = ClassifyIcon(iv, tbs, hasNonText, &reason, &glyphs);
        auto cont = state->container.get();
        bool isCollapsed = iv.Visibility() == xaml::Visibility::Collapsed ||
                           (cont && cont.Visibility() == xaml::Visibility::Collapsed);
        if (kind == IconKind::Mic) {
            micCount++;
            if (isCollapsed) hiddenCount++;
        }

        if (dump) {
            auto name = automation::AutomationProperties::GetName(iv);
            std::string nameUtf8 = WideToUtf8(name);
            for (auto& ch : nameUtf8) if (ch == '\r' || ch == '\n') ch = ' ';
            *dump << "  icon name=\"" << WideToUtf8(iv.Name())
                  << "\" vis=" << (iv.Visibility() == xaml::Visibility::Collapsed ? "Collapsed" : "Visible")
                  << " op=" << iv.Opacity()
                  << " contVis=" << (cont ? (cont.Visibility() == xaml::Visibility::Collapsed ? "Collapsed" : "Visible") : "none")
                  << " contOp=" << (cont ? cont.Opacity() : -1.0)
                  << " glyph=\"" << WideToUtf8(glyphs)
                  << "\" kind=" << (kind == IconKind::Mic ? "Mic" : (kind == IconKind::UnknownPending ? "Pending" : "Other"))
                  << " reason=\"" << WideToUtf8(reason)
                  << "\" hiddenByUs=" << ((state->iconVisHiddenByUs || state->containerVisHiddenByUs) ? 1 : 0)
                  << " maskedByUs=" << ((state->iconOpacityMaskedByUs || state->containerOpacityMaskedByUs) ? 1 : 0)
                  << " autoName=\"" << nameUtf8 << "\"\n";
        }
    }
}

static void PruneDeadTrackedObjects() {
    std::erase_if(g_trackedIcons, [](TrackedIcon& s) {
        if (!s.iconView.get()) {
            UnhookTrackedIcon(s);
            return true;
        }
        return false;
    });
    std::erase_if(g_trackedStacks, [](TrackedStack& st) {
        if (!st.mainStack.get()) {
            UnhookTrackedStack(st);
            return true;
        }
        return false;
    });
}

static void FastSyncTrackedStacks(std::string_view trigger) {
    if (g_unloading.load() || !g_taskbarMod || g_inApplyDepth > 0) return;
    PruneDeadTrackedObjects();
    uint32_t micCount = 0;
    uint32_t hiddenCount = 0;
    for (auto& ts : g_trackedStacks) {
        SyncStack(ts, trigger, micCount, hiddenCount, nullptr);
    }
    g_lastMicCount.store(micCount);
    g_lastHiddenCount.store(hiddenCount);
}

static void ScanAndApply(std::string_view trigger, std::string* dumpOut = nullptr) {
    if (g_unloading.load() || !g_taskbarMod) return;

    PruneDeadTrackedObjects();

    uint32_t micCount = 0;
    uint32_t hiddenCount = 0;
    std::ostringstream dump;

    auto roots = CollectTaskbarXamlRoots();
    if (dumpOut) {
        dump << "taskbar_roots=" << roots.size() << "\n";
    }

    for (size_t ri = 0; ri < roots.size(); ri++) {
        auto rootContent = roots[ri].Content().try_as<xaml::FrameworkElement>();
        if (!rootContent) continue;

        auto mainStack = FindDescendantByName(rootContent, L"MainStack");
        if (!mainStack) {
            if (dumpOut) dump << "root[" << ri << "] MainStack=NOT_FOUND\n";
            continue;
        }

        TrackedStack* ts = nullptr;
        for (auto& existing : g_trackedStacks) {
            if (existing.mainStack.get() == mainStack) {
                ts = &existing;
                break;
            }
        }
        if (!ts) {
            TrackedStack created;
            created.mainStack = winrt::make_weak(mainStack);
            created.layoutUpdatedToken = mainStack.LayoutUpdated(
                [](wf::IInspectable const&, wf::IInspectable const&) {
                    if (g_unloading.load() || g_inApplyDepth > 0) return;
                    FastSyncTrackedStacks("LayoutUpdated");
                });
            created.hasLayoutToken = true;
            created.sizeChangedToken = mainStack.SizeChanged(
                [](wf::IInspectable const&, xaml::SizeChangedEventArgs const&) {
                    if (g_unloading.load() || g_inApplyDepth > 0) return;
                    TraceLog("evt:MainStackSizeChanged");
                    FastSyncTrackedStacks("SizeChanged");
                });
            created.hasSizeToken = true;
            g_trackedStacks.push_back(std::move(created));
            ts = &g_trackedStacks.back();
        }

        if (dumpOut) {
            dump << "root[" << ri << "] MainStack found\n";
        }
        SyncStack(*ts, trigger, micCount, hiddenCount, dumpOut ? &dump : nullptr);
    }

    g_lastMicCount.store(micCount);
    g_lastHiddenCount.store(hiddenCount);
    if (dumpOut) {
        *dumpOut = dump.str();
    }
}

static void StartTracing() {
    StopTracing();
    LARGE_INTEGER freq{}, now{};
    QueryPerformanceFrequency(&freq);
    QueryPerformanceCounter(&now);
    g_trace.qpcFreq = freq.QuadPart ? freq.QuadPart : 1;
    g_trace.startQpc = now.QuadPart;
    g_trace.renderTicks = 0;
    g_trace.visibleMicFrames = 0;
    g_trace.visibleEmptyMainStackFrames = 0;
    g_trace.events.clear();
    g_trace.enabled = true;
    g_trace.renderingToken = media::CompositionTarget::Rendering(
        [](wf::IInspectable const&, wf::IInspectable const&) {
            if (!g_trace.enabled || g_unloading.load()) return;
            g_trace.renderTicks++;
            if (!g_hidden.load()) return;

            for (auto& s : g_trackedIcons) {
                auto iv = s.iconView.get();
                if (!iv) continue;
                auto cont = s.container.get();
                bool contShown = !cont || (cont.Visibility() == xaml::Visibility::Visible && cont.Opacity() > 0.0);
                bool ivShown = iv.Visibility() == xaml::Visibility::Visible && iv.Opacity() > 0.0;
                if (contShown && ivShown) {
                    bool hasNonText = false;
                    auto tbs = GetInnerTextBlocks(iv, &hasNonText);
                    IconKind kind = ClassifyIcon(iv, tbs, hasNonText);
                    if (kind == IconKind::Mic) {
                        g_trace.visibleMicFrames++;
                        TraceLog("FLICKER:mic_visible_at_render!");
                    }
                }
            }
            for (auto& st : g_trackedStacks) {
                auto ms = st.mainStack.get();
                if (!ms) continue;
                auto ic = st.iconStack.get();
                if (ic && ic.Items() && ic.Items().Size() > 0 && ms.ActualWidth() > 0) {
                    // Check if any visible child exists; if all are collapsed, width should be 0.
                    bool anyVisibleOther = false;
                    for (auto& s : g_trackedIcons) {
                        auto iv = s.iconView.get();
                        if (!iv) continue;
                        auto cont = s.container.get();
                        bool contShown = !cont || (cont.Visibility() == xaml::Visibility::Visible && cont.Opacity() > 0.0);
                        bool ivShown = iv.Visibility() == xaml::Visibility::Visible && iv.Opacity() > 0.0;
                        if (contShown && ivShown) {
                            anyVisibleOther = true;
                            break;
                        }
                    }
                    if (!anyVisibleOther) {
                        g_trace.visibleEmptyMainStackFrames++;
                    }
                }
            }
        });
    g_trace.hasRenderingToken = true;
    TraceLog("trace_started hidden=" + std::string(g_hidden.load() ? "1" : "0"));
}

static std::string DumpTrace() {
    std::ostringstream os;
    os << "enabled=" << (g_trace.enabled ? 1 : 0)
       << " render_ticks=" << g_trace.renderTicks
       << " visible_mic_frames=" << g_trace.visibleMicFrames
       << " nonempty_collapsed_width_frames=" << g_trace.visibleEmptyMainStackFrames
       << " events=" << g_trace.events.size() << "\n";
    for (auto const& e : g_trace.events) {
        os << e << "\n";
    }
    return os.str();
}

static void DumpSubtree(xaml::DependencyObject const& obj, std::ostringstream& os, int depth, int maxDepth = 16) {
    if (!obj || depth > maxDepth) return;
    std::string indent(depth * 2, ' ');
    os << indent << InspectObjectClass(obj);
    if (auto fe = obj.try_as<xaml::FrameworkElement>()) {
        auto name = fe.Name();
        if (!name.empty()) os << " #" << WideToUtf8(name);
        auto vis = fe.Visibility();
        os << " vis=" << (vis == xaml::Visibility::Visible ? "V" : (vis == xaml::Visibility::Collapsed ? "C" : "?"));
        os << " op=" << fe.Opacity();
        os << " sz=" << fe.ActualWidth() << "x" << fe.ActualHeight();
        if (!std::isinf(fe.MaxHeight())) os << " MaxH=" << fe.MaxHeight();
        auto an = automation::AutomationProperties::GetName(fe);
        if (!an.empty()) {
            std::string u = WideToUtf8(an);
            for (auto& ch : u) if (ch == '\r' || ch == '\n') ch = ' ';
            os << " auto=\"" << u << "\"";
        }
    }
    if (auto tb = obj.try_as<controls::TextBlock>()) {
        auto t = tb.Text();
        os << " txt=\"";
        for (wchar_t ch : t) {
            char buf[16];
            sprintf_s(buf, "U+%04X ", (unsigned int)ch);
            os << buf;
        }
        os << "\"";
    }
    if (auto ic = obj.try_as<controls::ItemsControl>()) {
        auto items = ic.Items();
        os << " items=" << (items ? items.Size() : 0);
    }
    os << "\n";
    int count = media::VisualTreeHelper::GetChildrenCount(obj);
    for (int i = 0; i < count; i++) {
        DumpSubtree(media::VisualTreeHelper::GetChild(obj, i), os, depth + 1, maxDepth);
    }
}

static std::string BuildTreeDump() {
    std::ostringstream os;
    auto roots = CollectTaskbarXamlRoots();
    os << "roots=" << roots.size() << "\n";
    for (size_t ri = 0; ri < roots.size(); ri++) {
        auto rc = roots[ri].Content().try_as<xaml::FrameworkElement>();
        if (!rc) continue;
        auto mainStack = FindDescendantByName(rc, L"MainStack");
        os << "root[" << ri << "] ";
        if (mainStack) {
            os << "\n";
            DumpSubtree(mainStack, os, 1, 20);
        } else {
            os << "MainStack=NOT_FOUND\n";
        }
    }
    return os.str();
}

static std::string HandleUiCommand(std::string_view cmd) {
    if (cmd == "version") {
        return std::string("OK version=") + kHelperVersion;
    }
    if (cmd.rfind("init ", 0) == 0) {
        TaskbarRvas rvas{};
        unsigned long long v[6]{};
        if (sscanf_s(std::string(cmd).c_str(), "init %llx %llx %llx %llx %llx %llx",
                     &v[0], &v[1], &v[2], &v[3], &v[4], &v[5]) != 6) {
            return "ERR bad_init_args";
        }
        rvas.cTaskBandVftable = v[0];
        rvas.cSecondaryTaskBandVftable = v[1];
        rvas.cTaskBandGetTaskbarHost = v[2];
        rvas.taskbarHostFrameHeight = v[3];
        rvas.cSecondaryTaskBandGetTaskbarHost = v[4];
        rvas.refCountBaseDecref = v[5];
        std::string err;
        if (!InitTaskbarSymbols(rvas, err)) {
            return "ERR " + err;
        }
        ScanAndApply("init", nullptr);
        return "OK initialized";
    }

    if (!g_taskbarMod) {
        return "ERR not_initialized";
    }

    if (cmd == "hide") {
        g_hidden.store(true);
        TraceLog("cmd:hide");
        ScanAndApply("hide", nullptr);
        return "OK state=hidden mic_icons=" + std::to_string(g_lastMicCount.load()) +
               " hidden_icons=" + std::to_string(g_lastHiddenCount.load());
    }
    if (cmd == "show") {
        g_hidden.store(false);
        TraceLog("cmd:show");
        ScanAndApply("show", nullptr);
        return "OK state=visible mic_icons=" + std::to_string(g_lastMicCount.load()) +
               " hidden_icons=" + std::to_string(g_lastHiddenCount.load());
    }
    if (cmd == "toggle") {
        bool next = !g_hidden.load();
        g_hidden.store(next);
        TraceLog(next ? "cmd:toggle->hidden" : "cmd:toggle->visible");
        ScanAndApply("toggle", nullptr);
        return std::string("OK state=") + (next ? "hidden" : "visible") +
               " mic_icons=" + std::to_string(g_lastMicCount.load()) +
               " hidden_icons=" + std::to_string(g_lastHiddenCount.load());
    }
    if (cmd == "status") {
        ScanAndApply("status", nullptr);
        return std::string("OK state=") + (g_hidden.load() ? "hidden" : "visible") +
               " mic_icons=" + std::to_string(g_lastMicCount.load()) +
               " hidden_icons=" + std::to_string(g_lastHiddenCount.load());
    }
    if (cmd == "dump") {
        std::string d;
        ScanAndApply("dump", &d);
        return "OK state=" + std::string(g_hidden.load() ? "hidden" : "visible") + "\n" + d;
    }
    if (cmd == "tree") {
        return "OK\n" + BuildTreeDump();
    }
    if (cmd == "trace-on") {
        StartTracing();
        return "OK trace=on";
    }
    if (cmd == "trace-off") {
        std::string out = DumpTrace();
        StopTracing();
        return "OK trace=off\n" + out;
    }
    if (cmd == "trace-dump") {
        return "OK\n" + DumpTrace();
    }
    if (cmd == "unload") {
        g_unloading.store(true);
        g_hidden.store(false);
        ClearTrackedCallbacks();
        // Destroy window and unregister class on the UI thread that owns them.
        if (g_msgWnd && IsWindow(g_msgWnd)) {
            DestroyWindow(g_msgWnd);
            g_msgWnd = nullptr;
        }
        UnregisterClassW(kMsgWndClass, g_selfMod);
        g_stopPipe.store(true);
        return "OK unloaded";
    }
    return "ERR unknown_command";
}

static LRESULT CALLBACK MsgWndProc(HWND hWnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    if (msg == g_cmdMsg) {
        auto* req = reinterpret_cast<CommandRequest*>(lParam);
        if (req) {
            try {
                req->response = HandleUiCommand(req->cmd);
            } catch (...) {
                req->response = "ERR exception_in_ui_handler";
            }
        }
        return 0;
    }
    return DefWindowProcW(hWnd, msg, wParam, lParam);
}

static SECURITY_ATTRIBUTES* CreateUserOnlyPipeSecurity(PSECURITY_DESCRIPTOR* outSd) {
    *outSd = nullptr;
    if (g_userSid.empty()) return nullptr;
    std::wstring sddl = L"D:(A;;GA;;;" + g_userSid + L")(A;;GA;;;SY)";
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(), SDDL_REVISION_1, outSd, nullptr)) {
        return nullptr;
    }
    static SECURITY_ATTRIBUTES sa{};
    sa.nLength = sizeof(sa);
    sa.lpSecurityDescriptor = *outSd;
    sa.bInheritHandle = FALSE;
    return &sa;
}

static DWORD WINAPI PipeServerThread(LPVOID) {
    PSECURITY_DESCRIPTOR sd = nullptr;
    SECURITY_ATTRIBUTES* sa = CreateUserOnlyPipeSecurity(&sd);

    while (!g_stopPipe.load()) {
        HANDLE pipe = CreateNamedPipeW(
            g_pipeName.c_str(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
            1,
            32768,
            4096,
            0,
            sa);
        if (pipe == INVALID_HANDLE_VALUE) {
            Sleep(200);
            continue;
        }

        BOOL connected = ConnectNamedPipe(pipe, nullptr) ? TRUE : (GetLastError() == ERROR_PIPE_CONNECTED);
        if (connected) {
            char buf[4096]{};
            DWORD read = 0;
            if (ReadFile(pipe, buf, sizeof(buf) - 1, &read, nullptr) && read > 0) {
                std::string cmd(buf, read);
                while (!cmd.empty() && (cmd.back() == '\r' || cmd.back() == '\n' || cmd.back() == ' ')) {
                    cmd.pop_back();
                }

                CommandRequest req;
                req.cmd = cmd;
                if (g_msgWnd && IsWindow(g_msgWnd)) {
                    SendMessageW(g_msgWnd, g_cmdMsg, 0, reinterpret_cast<LPARAM>(&req));
                } else {
                    req.response = "ERR msg_wnd_gone";
                }

                DWORD written = 0;
                WriteFile(pipe, req.response.data(), (DWORD)req.response.size(), &written, nullptr);
                FlushFileBuffers(pipe);
            }
            DisconnectNamedPipe(pipe);
        }
        CloseHandle(pipe);
    }

    if (sd) LocalFree(sd);

    if (g_unloading.load()) {
        Sleep(100);
        g_initialized.store(false);
        if (g_selfMod) {
            FreeLibraryAndExitThread(g_selfMod, 0);
        }
    }
    return 0;
}

static void EnsureInitializedOnUiThread() {
    if (g_initialized.exchange(true)) {
        return;
    }

    g_cmdMsg = RegisterWindowMessageW(L"MicTrayHelper_Cmd_v1");
    g_pipeName = BuildPipeName();
    g_unloading.store(false);
    g_stopPipe.store(false);

    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = MsgWndProc;
    wc.hInstance = g_selfMod;
    wc.lpszClassName = kMsgWndClass;
    ATOM atom = RegisterClassExW(&wc);
    if (!atom) {
        g_initialized.store(false);
        return;
    }

    g_msgWnd = CreateWindowExW(0, kMsgWndClass, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, g_selfMod, nullptr);
    if (!g_msgWnd) {
        UnregisterClassW(kMsgWndClass, g_selfMod);
        g_initialized.store(false);
        return;
    }

    // Pin this module while our pipe server and WinRT callbacks are active.
    // Released by FreeLibraryAndExitThread at the end of PipeServerThread on unload.
    HMODULE pinned = nullptr;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                            reinterpret_cast<LPCWSTR>(&EnsureInitializedOnUiThread),
                            &pinned)) {
        DestroyWindow(g_msgWnd);
        g_msgWnd = nullptr;
        UnregisterClassW(kMsgWndClass, g_selfMod);
        g_initialized.store(false);
        return;
    }

    HANDLE pipeThread = CreateThread(nullptr, 0, PipeServerThread, nullptr, 0, nullptr);
    if (!pipeThread) {
        DestroyWindow(g_msgWnd);
        g_msgWnd = nullptr;
        UnregisterClassW(kMsgWndClass, g_selfMod);
        g_initialized.store(false);
        FreeLibrary(pinned);
        return;
    }
    CloseHandle(pipeThread);
}

extern "C" __declspec(dllexport) LRESULT CALLBACK MicTrayCallWndProc(int nCode, WPARAM wParam, LPARAM lParam) {
    if (nCode == HC_ACTION) {
        const auto* cwp = reinterpret_cast<const CWPSTRUCT*>(lParam);
        if (!g_initMsg) {
            g_initMsg = RegisterWindowMessageW(L"MicTrayHelper_Init_v1");
        }
        if (cwp && cwp->message == g_initMsg) {
            EnsureInitializedOnUiThread();
        }
    }
    return CallNextHookEx(nullptr, nCode, wParam, lParam);
}

BOOL APIENTRY DllMain(HMODULE hModule, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        g_selfMod = hModule;
        DisableThreadLibraryCalls(hModule);
        g_initMsg = RegisterWindowMessageW(L"MicTrayHelper_Init_v1");
    }
    return TRUE;
}
