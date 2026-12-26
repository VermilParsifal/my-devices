use crate::battery::Battery;
use std::cell::Cell;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

const CLASS: *const u16 = w!("MyDevicesTaskbarPanel");
const KEY: u32 = 0xff00ff;

thread_local! {
    static PHASE:Cell<gamepad::BridgePhase>=const{Cell::new(gamepad::BridgePhase::WaitingController)};
    static SAMPLE: Cell<Option<Battery>> = const { Cell::new(None) };
}

#[derive(Default)]
pub struct Panel {
    hwnd: HWND,
    sample: Option<Battery>,
    placement: Option<(i32, i32, i32, i32)>,
}

fn bounds(hwnd: HWND) -> Option<RECT> {
    let mut r = unsafe { zeroed() };
    (!hwnd.is_null() && unsafe { GetWindowRect(hwnd, &mut r) } != 0).then_some(r)
}

impl Panel {
    pub fn contains(&self, point: POINT) -> bool {
        self.placement.is_some()
            && bounds(self.hwnd).is_some_and(|r| {
                (r.left..r.right).contains(&point.x)
                    && (r.top..r.bottom).contains(&point.y)
                    && unsafe { WindowFromPoint(point) == self.hwnd }
            })
    }

    pub fn remove(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
        SAMPLE.set(None);
        *self = Self {
            sample: self.sample,
            ..Self::default()
        };
    }

    pub fn refresh(&mut self, owner: HWND) {
        unsafe {
            let bar = FindWindowW(w!("Shell_TrayWnd"), null());
            let Some(area) = bounds(bar) else {
                self.remove();
                return;
            };
            let tray = FindWindowExW(bar, null_mut(), w!("TrayNotifyWnd"), null());
            let Some(edge) = bounds(tray) else {
                self.remove();
                return;
            };
            let dpi = GetDpiForWindow(bar) as i32;
            let width = 108 * dpi / 96;
            let height = (32 * dpi / 96).min(area.bottom - area.top);
            let x = edge.left - area.left - width - 4 * dpi / 96;
            let y = (area.bottom - area.top - height) / 2;
            let buttons = FindWindowExW(bar, null_mut(), w!("ReBarWindow32"), null());
            if x < 0
                || height <= 0
                || bounds(buttons).is_some_and(|r| {
                    r.right > x + area.left && r.right <= edge.left && r.left > area.left
                })
            {
                self.remove();
                return;
            }
            if self.hwnd.is_null() || GetParent(self.hwnd) != bar {
                self.remove();
                let instance = GetModuleHandleW(null());
                let class = WNDCLASSW {
                    hInstance: instance,
                    lpfnWndProc: Some(proc),
                    lpszClassName: CLASS,
                    hCursor: LoadCursorW(null_mut(), IDC_HAND),
                    ..zeroed()
                };
                RegisterClassW(&class);
                self.hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_LAYERED,
                    CLASS,
                    w!("8BitDo · Яркость"),
                    WS_CHILD | WS_CLIPSIBLINGS,
                    x,
                    y,
                    width,
                    height,
                    bar,
                    null_mut(),
                    instance,
                    null(),
                );
                if self.hwnd.is_null() {
                    return;
                }
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, owner as isize);
                SetLayeredWindowAttributes(self.hwnd, KEY, 255, LWA_COLORKEY);
                self.update(self.sample);
            }
            let placement = (x, y, width, height);
            if self.placement != Some(placement)
                && SetWindowPos(
                    self.hwnd,
                    HWND_TOP,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                ) != 0
            {
                self.placement = Some(placement);
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }

    pub fn set_phase(&self, phase: gamepad::BridgePhase) {
        if PHASE.replace(phase) != phase && !self.hwnd.is_null() {
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }

    pub fn update(&mut self, sample: Option<Battery>) {
        self.sample = sample;
        if self.hwnd.is_null() {
            return;
        }
        unsafe {
            SAMPLE.set(sample);
            let title = sample.map_or_else(
                || "8BitDo · Яркость".into(),
                |b| format!("8BitDo · {}% · Яркость", b.percent),
            );
            let wide: Vec<_> = title.encode_utf16().chain([0]).collect();
            SetWindowTextW(self.hwnd, wide.as_ptr());
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => paint(hwnd),
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let owner = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND;
                if !owner.is_null() {
                    PostMessageW(owner, crate::tray::CALLBACK, 0, msg as isize);
                }
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut r: RECT = zeroed();
        GetClientRect(hwnd, &mut r);
        let px = |n: i32| (n * r.right + 54) / 108;
        let saved = SaveDC(dc);
        let brush = GetStockObject(DC_BRUSH);
        SelectObject(dc, brush);
        SelectObject(dc, GetStockObject(NULL_PEN));
        SetDCBrushColor(dc, KEY);
        FillRect(dc, &r, brush);
        SetDCBrushColor(dc, 0x31261b);
        RoundRect(dc, 0, 0, r.right + 1, r.bottom + 1, px(14), px(14));
        SetBkMode(dc, TRANSPARENT as i32);
        let draw = |left, right, size, face, color, label: &str| {
            let font = CreateFontW(
                -px(size),
                0,
                0,
                0,
                500,
                0,
                0,
                0,
                DEFAULT_CHARSET as _,
                0,
                0,
                ANTIALIASED_QUALITY as _,
                0,
                face,
            );
            let old = SelectObject(dc, font);
            SetTextColor(dc, color);
            let text: Vec<_> = label.encode_utf16().collect();
            let mut box_rect = RECT {
                left: px(left),
                right: px(right),
                ..r
            };
            DrawTextW(
                dc,
                text.as_ptr(),
                text.len() as i32,
                &mut box_rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(dc, old);
            DeleteObject(font);
        };
        let sample = SAMPLE.get();
        let color = match sample {
            Some(b) if b.charging => 0xb6ec85,
            Some(b) if b.percent <= 20 => 0x777aff,
            Some(_) => 0xfff6eb,
            None => 0xb3a394,
        };
        let label = sample.map_or_else(|| "—".into(), |b| format!("{}%", b.percent));
        use gamepad::BridgePhase::*;
        let icon_color = match PHASE.get() {
            MouseMode => 0xf5d564,
            Paused => 0x79ceff,
            VigemMissing => 0x777aff,
            Connected => 0xb6ec85,
            WaitingController if sample.is_some() => 0xe3caab,
            WaitingController => 0xb3a394,
        };
        draw(4, 30, 18, w!("Segoe MDL2 Assets"), icon_color, "\u{e7fc}");
        draw(29, 73, 14, w!("Segoe UI Semibold"), color, &label);
        SetDCBrushColor(dc, 0x594837);
        FillRect(
            dc,
            &RECT {
                left: px(75),
                right: px(76),
                top: px(7),
                bottom: r.bottom - px(7),
            },
            brush,
        );
        draw(76, 107, 17, w!("Segoe MDL2 Assets"), 0x79ceff, "\u{e706}");
        RestoreDC(dc, saved);
        EndPaint(hwnd, &ps);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires the interactive Windows taskbar"]
fn taskbar_hit_test() {
    let mut panel = Panel::default();
    panel.refresh(null_mut());
    unsafe {
        UpdateWindow(panel.hwnd);
    }
    let rect = bounds(panel.hwnd).expect("panel creation");
    let point = POINT {
        x: (rect.left + rect.right) / 2,
        y: (rect.top + rect.bottom) / 2,
    };
    let hit = panel.contains(point);
    panel.remove();
    assert!(hit, "panel is obscured at {}, {}", point.x, point.y);
    assert!(!panel.contains(point));
}
