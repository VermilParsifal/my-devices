use crate::battery::Battery;
use std::cell::Cell;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

const CLASS: *const u16 = w!("MyDevicesTaskbarPanel");
const KEY: u32 = 0xff00ff;
const WIDTH: i32 = 194;
const HEADSET_DIVIDER: i32 = 75;
const SUN_DIVIDER: i32 = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelTarget {
    Volume,
    Brightness,
}

fn scaled(x: i32, width: i32) -> i32 {
    (x * width + WIDTH / 2) / WIDTH
}
fn zone(x: i32, width: i32) -> Option<WheelTarget> {
    let px = |n| scaled(n, width);
    if (px(HEADSET_DIVIDER + 1)..px(SUN_DIVIDER)).contains(&x) {
        Some(WheelTarget::Volume)
    } else if (px(SUN_DIVIDER + 1)..width).contains(&x) {
        Some(WheelTarget::Brightness)
    } else {
        None
    }
}

thread_local! {
    static LEVELS: Cell<[Option<(u32,Instant)>;2]> = const {Cell::new([None;2])};
    static PHASE:Cell<gamepad::BridgePhase>=const{Cell::new(gamepad::BridgePhase::WaitingController)};
    static SAMPLE: Cell<Option<Battery>> = const { Cell::new(None) };
    static HEADSET: Cell<Option<Battery>> = const { Cell::new(None) };
}

#[derive(Default)]
pub struct Panel {
    hwnd: HWND,
    sample: Option<Battery>,
    headset: Option<Battery>,
    placement: Option<(i32, i32, i32, i32)>,
}

fn bounds(hwnd: HWND) -> Option<RECT> {
    let mut r = unsafe { zeroed() };
    (!hwnd.is_null() && unsafe { GetWindowRect(hwnd, &mut r) } != 0).then_some(r)
}

impl Panel {
    pub fn feedback(&self, volume: Option<u32>, brightness: Option<u32>) {
        let before = LEVELS.get();
        let now = Instant::now();
        let after = levels(before, [volume, brightness], now);
        if before != after {
            LEVELS.set(after);
            if !self.hwnd.is_null() {
                unsafe {
                    InvalidateRect(self.hwnd, null(), 0);
                }
            }
        }
    }
    pub fn wheel_target(&self, point: POINT) -> Option<WheelTarget> {
        self.placement?;
        let r = bounds(self.hwnd)?;
        if !(r.top..r.bottom).contains(&point.y) || unsafe { WindowFromPoint(point) != self.hwnd } {
            return None;
        }
        zone(point.x - r.left, r.right - r.left)
    }

    pub fn remove(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
        SAMPLE.set(None);
        LEVELS.set([None; 2]);
        HEADSET.set(None);
        *self = Self {
            sample: self.sample,
            headset: self.headset,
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
            let width = WIDTH * dpi / 96;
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
                    w!("8BitDo · HATOR · Яркость"),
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

    pub fn update_headset(&mut self, sample: Option<Battery>) -> bool {
        if self.headset == sample {
            return false;
        }
        self.headset = sample;
        self.update(self.sample);
        true
    }
    pub fn update(&mut self, sample: Option<Battery>) {
        self.sample = sample;
        if self.hwnd.is_null() {
            return;
        }
        unsafe {
            SAMPLE.set(sample);
            HEADSET.set(self.headset);
            let title = format!(
                "8BitDo {} · HATOR {} · Яркость",
                label(sample),
                label(self.headset)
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

fn label(sample: Option<Battery>) -> String {
    sample.map_or_else(|| "—".into(), |b| format!("{}%", b.percent))
}

fn battery_color(sample: Option<Battery>) -> u32 {
    match sample {
        Some(b) if b.charging => 0xb6ec85,
        Some(b) if b.percent <= 20 => 0x777aff,
        Some(_) => 0xfff6eb,
        None => 0xb3a394,
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut r: RECT = zeroed();
        GetClientRect(hwnd, &mut r);
        let px = |n: i32| scaled(n, r.right);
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
        let headset = HEADSET.get();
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
        draw(
            29,
            73,
            14,
            w!("Segoe UI Semibold"),
            battery_color(sample),
            &label(sample),
        );
        draw(
            78,
            105,
            17,
            w!("Segoe MDL2 Assets"),
            if headset.is_some() {
                0xe3caab
            } else {
                0xb3a394
            },
            "\u{e7f6}",
        );
        let [volume, brightness] = LEVELS.get();
        let (color, text) = volume.map_or_else(
            || (battery_color(headset), label(headset)),
            |(v, _)| (0xf5d564, format!("{v}%")),
        );
        draw(104, 148, 14, w!("Segoe UI Semibold"), color, &text);
        SetDCBrushColor(dc, 0x594837);
        for x in [HEADSET_DIVIDER, SUN_DIVIDER] {
            FillRect(
                dc,
                &RECT {
                    left: px(x),
                    right: px(x + 1),
                    top: px(7),
                    bottom: r.bottom - px(7),
                },
                brush,
            );
        }
        if let Some((v, _)) = brightness {
            draw(
                151,
                WIDTH,
                14,
                w!("Segoe UI Semibold"),
                0x79ceff,
                &format!("{v}%"),
            );
        } else {
            draw(
                151,
                WIDTH,
                17,
                w!("Segoe MDL2 Assets"),
                0x79ceff,
                "\u{e706}",
            );
        }
        RestoreDC(dc, saved);
        EndPaint(hwnd, &ps);
    }
}

#[cfg(test)]
#[test]
fn battery_updates_are_independent() {
    let mut panel = Panel::default();
    let pad = Some(Battery {
        percent: 99,
        charging: false,
    });
    let headphones = Some(Battery {
        percent: 18,
        charging: false,
    });
    panel.update(pad);
    assert!(panel.update_headset(headphones));
    assert!(!panel.update_headset(headphones));
    assert_eq!(label(panel.sample), "99%");
    assert_eq!(battery_color(panel.headset), 0x777aff);
    panel.remove();
    assert_eq!(panel.headset, headphones);
    panel.update(None);
    assert_eq!(label(panel.headset), "18%");
    assert!(panel.update_headset(None));
    assert_eq!(label(panel.headset), "—");
}

#[cfg(test)]
#[test]
#[ignore = "requires the interactive Windows taskbar"]
fn taskbar_hit_test() {
    let mut panel = Panel::default();
    panel.update(Some(Battery {
        percent: 100,
        charging: false,
    }));
    panel.update_headset(Some(Battery {
        percent: 100,
        charging: true,
    }));
    panel.refresh(null_mut());
    unsafe {
        UpdateWindow(panel.hwnd);
    }
    let rect = bounds(panel.hwnd).expect("panel creation");
    let points = [35, 112, 165].map(|x| POINT {
        x: rect.left + (rect.right - rect.left) * x / WIDTH,
        y: (rect.top + rect.bottom) / 2,
    });
    let hit = points.map(|point| panel.wheel_target(point));
    panel.remove();
    assert_eq!(
        hit,
        [
            None,
            Some(WheelTarget::Volume),
            Some(WheelTarget::Brightness)
        ]
    );
    assert_eq!(panel.wheel_target(points[1]), None);
}

#[test]
fn wheel_zones_follow_dividers() {
    use WheelTarget::*;
    for width in [182, 228, 273, 364] {
        assert_eq!(
            [35, 75, 90, 130, 150, 165, WIDTH].map(|x| zone(scaled(x, width), width)),
            [
                None,
                None,
                Some(Volume),
                Some(Volume),
                None,
                Some(Brightness),
                None
            ]
        );
    }
}

fn levels(
    previous: [Option<(u32, Instant)>; 2],
    values: [Option<u32>; 2],
    now: Instant,
) -> [Option<(u32, Instant)>; 2] {
    std::array::from_fn(|i| {
        values[i].map(|v| (v, now)).or_else(|| {
            previous[i].filter(|(_, at)| now.duration_since(*at) < Duration::from_secs(2))
        })
    })
}
#[test]
fn independent_level_timeouts() {
    let t = Instant::now();
    let initial = levels([None; 2], [Some(60), Some(90)], t);
    let later = levels(initial, [Some(62), None], t + Duration::from_secs(1));
    let expired = levels(later, [None; 2], t + Duration::from_secs(2));
    assert_eq!(expired.map(|v| v.map(|x| x.0)), [Some(62), None]);
    assert_eq!(
        levels(expired, [None; 2], t + Duration::from_secs(3)),
        [None; 2]
    );
}
