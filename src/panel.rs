use crate::battery::{Battery, PadState, Power};
use crate::headset::audio::Output;
use crate::mouse::Link;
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
const BATTERY_WIDTH: i32 = 75;
const CONTROL_WIDTH: i32 = 44;
const PREVIEW_TIME: Duration = Duration::from_millis(800);
const PREVIEW_TIMER: usize = 1;

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Item {
    // Bit positions are persisted in the user's tray-enabled file.
    Gamepad = 0,
    Mouse = 1,
    Headset = 2,
    Brightness = 3,
    Mic = 4,
    Camera = 5,
    Tray = 6,
    Keyboard = 7,
    Redmi = 8,
    Msi = 9,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Icons(u16);

impl Default for Icons {
    fn default() -> Self {
        Self::ALL
    }
}

impl Icons {
    const ALL: Self = Self(0x3ff);
    const DIVIDERS: u16 = 1 << 10;

    pub fn dividers(self) -> bool {
        self.0 & Self::DIVIDERS != 0
    }
    pub fn toggle_dividers(&mut self) {
        self.0 ^= Self::DIVIDERS;
    }
    pub fn any_icons(self) -> bool {
        self.0 & Self::ALL.0 != 0
    }
    pub fn decode(value: &str) -> Self {
        match value.trim() {
            "0" => Self(0),
            "1" => Self::ALL,
            s => {
                if let Some(bits) = s.strip_prefix("icons4=").and_then(|v| v.parse().ok()) {
                    return Self::from_bits(bits);
                }
                if let Some(bits) = s
                    .strip_prefix("icons3=")
                    .and_then(|v| v.parse::<usize>().ok())
                {
                    let mut icons = Self::from_bits(bits & 511);
                    if icons.any_panel() {
                        icons.toggle(Item::Msi);
                    }
                    return icons;
                }
                let mut icons = if let Some(v) =
                    s.strip_prefix("icons2=").and_then(|v| v.parse::<u8>().ok())
                {
                    Self(v.into())
                } else if let Some(v) = s.strip_prefix("icons=").and_then(|v| v.parse::<u8>().ok())
                {
                    let mut old = Self(u16::from(v & 0x7f));
                    if old.any_panel() {
                        old.toggle(Item::Keyboard);
                    }
                    old
                } else {
                    return Self::default();
                };
                if icons.any_panel() {
                    icons.toggle(Item::Redmi);
                    icons.toggle(Item::Msi);
                }
                icons
            }
        }
    }
    pub fn encode(self) -> String {
        format!("icons4={}\n", self.0)
    }
    pub fn from_bits(bits: usize) -> Self {
        Self(bits as u16 & (Self::ALL.0 | Self::DIVIDERS))
    }
    pub fn bits(self) -> usize {
        self.0.into()
    }
    pub fn has(self, item: Item) -> bool {
        self.0 & (1 << item as u8) != 0
    }
    pub fn toggle(&mut self, item: Item) {
        self.0 ^= 1 << item as u8;
    }
    pub fn panel_count(self) -> u32 {
        (self.0 & Self::ALL.0 & !(1 << Item::Tray as u8)).count_ones()
    }
    pub fn any_panel(self) -> bool {
        self.panel_count() > 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelTarget {
    Volume,
    Redmi,
    Brightness,
    Microphone,
}

unsafe extern "C" {
    fn kiyo_camera_status() -> i32;
    fn kiyo_toggle_cover() -> i32;
}
const BUD_WIDTH: i32 = 70;
const BUD_PAIR_WIDTH: i32 = 84;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Audio {
    output: Output,
    buds: [Option<Battery>; 2],
    connected: bool,
}
impl From<crate::redmi::State> for Audio {
    fn from(state: crate::redmi::State) -> Self {
        let buds = state.active_buds();
        Self {
            output: state.output,
            buds,
            connected: state.connected,
        }
    }
}
impl Audio {
    fn width(self) -> i32 {
        if !self.connected {
            return 0;
        }
        if self.single().is_some() {
            BUD_WIDTH
        } else {
            BUD_PAIR_WIDTH
        }
    }
    fn single(self) -> Option<(PanelIcon, Battery)> {
        match self.buds {
            [Some(b), None] => Some((PanelIcon::Left, b)),
            [None, Some(b)] => Some((PanelIcon::Right, b)),
            _ => None,
        }
    }
}

struct Strip {
    msi: bool,
    pad_left: i32,
    pad: PadState,
    mouse: Option<i32>,
    mouse_active: bool,
    keyboard: Option<i32>,
    keyboard_width: i32,
    headset: Option<i32>,
    redmi: Option<i32>,
    sun: Option<i32>,
    mic: Option<i32>,
    camera: Option<i32>,
    width: i32,
}
impl Strip {
    #[cfg(test)]
    fn new(pad: PadState, headset: bool, mouse: Link<Power>) -> Self {
        Self::layout(pad, headset, mouse, Link::Absent, 0, Icons::default())
    }
    fn layout(
        pad: PadState,
        headset: bool,
        mouse: Link<Power>,
        keyboard: Link<Power>,
        camera: i32,
        icons: Icons,
    ) -> Self {
        let pad = if icons.has(Item::Gamepad) {
            pad
        } else {
            PadState::Absent
        };
        let mouse = if icons.has(Item::Mouse) {
            mouse
        } else {
            Link::Absent
        };
        let headset = headset && icons.has(Item::Headset);
        let msi = MSI.get() && icons.has(Item::Msi);
        let pad_left = i32::from(msi) * CONTROL_WIDTH;
        let mouse_left = Self::pad_width(pad) + pad_left;
        let keyboard_left = mouse_left
            + match mouse {
                Link::Absent => 0,
                Link::Receiver => CONTROL_WIDTH,
                Link::Active(_) => BATTERY_WIDTH,
            };
        let keyboard_width = match keyboard {
            _ if !icons.has(Item::Keyboard) => 0,
            Link::Absent => 0,
            Link::Receiver | Link::Active(Power::ChargingWithoutLevel) => CONTROL_WIDTH,
            Link::Active(Power::Level(_)) => BATTERY_WIDTH,
        };
        let start = keyboard_left + keyboard_width;
        let redmi_left = start + i32::from(headset) * BATTERY_WIDTH;
        let redmi_width = if icons.has(Item::Redmi) {
            AUDIO.get().width()
        } else {
            0
        };
        let mut width = redmi_left + redmi_width;
        let mut control = |visible: bool| {
            visible.then(|| {
                let left = width;
                width += CONTROL_WIDTH;
                left
            })
        };
        Self {
            pad,
            msi,
            pad_left,
            mouse: (mouse != Link::Absent).then_some(mouse_left),
            mouse_active: matches!(mouse, Link::Active(_)),
            keyboard: (keyboard_width > 0).then_some(keyboard_left),
            keyboard_width,
            headset: headset.then_some(start),
            redmi: (redmi_width > 0).then_some(redmi_left),
            mic: control(icons.has(Item::Mic)),
            camera: control(camera != 0 && icons.has(Item::Camera)),
            sun: control(icons.has(Item::Brightness)),
            width,
        }
    }
    fn pad_width(pad: PadState) -> i32 {
        match pad {
            PadState::Absent => 0,
            PadState::Receiver | PadState::Connected(None) => CONTROL_WIDTH,
            PadState::Connected(Some(_)) => BATTERY_WIDTH,
        }
    }
    fn read_only(&self, x: i32, width: i32) -> bool {
        (0..self.scaled(self.pad_left + Self::pad_width(self.pad), width)).contains(&x)
            || self.keyboard_hit(x, width)
    }
    #[cfg(test)]
    fn pad_hit(&self, x: i32, width: i32) -> bool {
        matches!(self.pad, PadState::Connected(_))
            && (self.scaled(self.pad_left + i32::from(self.msi), width)
                ..self.scaled(self.pad_left + Self::pad_width(self.pad), width))
                .contains(&x)
    }
    fn camera_hit(&self, x: i32, width: i32) -> bool {
        self.camera.is_some_and(|left| {
            (self.scaled(left + i32::from(left > 0), width)
                ..self.scaled(left + CONTROL_WIDTH, width))
                .contains(&x)
        })
    }
    fn current() -> Self {
        Self::layout(
            PAD.get(),
            HEADSET.get().is_some(),
            MOUSE.get(),
            KEYBOARD.get(),
            CAMERA.get(),
            ICONS.get(),
        )
    }
    fn scaled(&self, x: i32, width: i32) -> i32 {
        (x * width + self.width / 2) / self.width.max(1)
    }
    fn mouse_hit(&self, x: i32, width: i32) -> bool {
        self.mouse_active
            && self.mouse.is_some_and(|left| {
                (self.scaled(left + i32::from(left > 0), width)
                    ..self.scaled(left + BATTERY_WIDTH, width))
                    .contains(&x)
            })
    }
    fn keyboard_hit(&self, x: i32, width: i32) -> bool {
        self.keyboard.is_some_and(|left| {
            (self.scaled(left + i32::from(left > 0), width)
                ..self.scaled(left + self.keyboard_width, width))
                .contains(&x)
        })
    }
    fn zone(&self, x: i32, width: i32) -> Option<WheelTarget> {
        let px = |n| self.scaled(n, width);
        let hit = |left: Option<i32>, size| {
            left.is_some_and(|n| (px(n + i32::from(n > 0))..px(n + size)).contains(&x))
        };
        if hit(self.headset, BATTERY_WIDTH) {
            Some(WheelTarget::Volume)
        } else if hit(self.redmi, AUDIO.get().width()) {
            Some(WheelTarget::Redmi)
        } else if hit(self.sun, CONTROL_WIDTH) {
            Some(WheelTarget::Brightness)
        } else if hit(self.mic, CONTROL_WIDTH) {
            Some(WheelTarget::Microphone)
        } else {
            None
        }
    }
}

// The dashboard already reads Skyfall. The tray timer only copies its latest state.
pub(crate) static SKYFALL: std::sync::Mutex<Link<Power>> = std::sync::Mutex::new(Link::Absent);

thread_local! {
    static MSI: Cell<bool> = const {Cell::new(false)};
    static KEYBOARD: Cell<Link<Power>> = const { Cell::new(Link::Absent) };
    static ICONS: Cell<Icons> = const { Cell::new(Icons::ALL) };
    static SUN_LEVEL:Cell<u32>=const{Cell::new(50)};
    static CAMERA:Cell<i32>=const{Cell::new(0)};
    static MOUSE:Cell<Link<Power>>=const{Cell::new(Link::Absent)};
    static REDMI_MUTED: Cell<bool> = const { Cell::new(false) };
    static MUTED:Cell<bool>=const{Cell::new(false)};
    static MIC:Cell<Option<(bool,u32)>>=const{Cell::new(None)};
    static MIC_PREVIEW:Cell<Option<Instant>>=const{Cell::new(None)};
    static LEVELS: Cell<[Option<(u32,Instant)>;3]> = const {Cell::new([None;3])};
    static PHASE:Cell<gamepad::BridgePhase>=const{Cell::new(gamepad::BridgePhase::WaitingController)};
    static PAD: Cell<PadState> = const { Cell::new(PadState::Absent) };
    static AUDIO: Cell<Audio> = Default::default();
    static HEADSET: Cell<Option<Battery>> = const { Cell::new(None) };
}

#[derive(Default)]
pub struct Panel {
    pub icons: Icons,
    mouse: Link<Power>,
    keyboard: Link<Power>,
    hwnd: HWND,
    sample: PadState,
    headset: Option<Battery>,
    placement: Option<(i32, i32, i32, i32)>,
}

fn bounds(hwnd: HWND) -> Option<RECT> {
    let mut r = unsafe { zeroed() };
    (!hwnd.is_null() && unsafe { GetWindowRect(hwnd, &mut r) } != 0).then_some(r)
}

impl Panel {
    pub fn update_mouse(&mut self, level: Link<Power>) {
        if self.mouse != level {
            self.mouse = level;
            self.update(self.sample);
        }
    }
    pub fn update_keyboard(&mut self, level: Link<Power>) {
        if self.keyboard != level {
            self.keyboard = level;
            self.update(self.sample);
        }
    }
    pub fn sync_mic(&self, status: crate::microphone::Status, preview: bool) {
        let value = match status {
            crate::microphone::Status::Active(r) => Some((r.muted, r.percent)),
            _ => None,
        };
        let old = MIC.replace(value);
        let before = MIC_PREVIEW.get();
        let after = if preview && value.is_some() {
            Some(Instant::now())
        } else if old.map(|m| m.0) != value.map(|m| m.0) {
            None
        } else {
            before.filter(|at| at.elapsed() < PREVIEW_TIME)
        };
        MIC_PREVIEW.set(after);
        if (old != value || before != after) && !self.hwnd.is_null() {
            if before != after {
                schedule_preview(self.hwnd);
            }
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }
    pub fn feedback(
        &self,
        [audio, redmi]: [Option<(Option<u32>, bool)>; 2],
        brightness: Option<u32>,
    ) {
        let redmi_changed = redmi.is_some_and(|(_, mute)| REDMI_MUTED.replace(mute) != mute);
        let changed = audio.is_some_and(|(_, mute)| MUTED.replace(mute) != mute);
        let volume = audio.and_then(|(level, _)| level);
        let before = LEVELS.get();
        let now = Instant::now();
        let after = levels(
            before,
            [volume, brightness, redmi.and_then(|(v, _)| v)],
            now,
        );
        let level = crate::monitors::panel_level();
        if SUN_LEVEL.replace(level) != level || before != after || changed || redmi_changed {
            LEVELS.set(after);
            if !self.hwnd.is_null() {
                schedule_preview(self.hwnd);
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
        Strip::current().zone(point.x - r.left, r.right - r.left)
    }

    pub fn remove(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
        PAD.set(PadState::Absent);
        MOUSE.set(Link::Absent);
        KEYBOARD.set(Link::Absent);
        LEVELS.set([None; 3]);
        MIC_PREVIEW.set(None);
        HEADSET.set(None);
        *self = Self {
            icons: self.icons,
            mouse: self.mouse,
            keyboard: self.keyboard,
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
            let camera = if self.icons.has(Item::Camera) {
                kiyo_camera_status()
            } else {
                0
            };
            let camera_changed = CAMERA.replace(camera) != camera;
            let dpi = GetDpiForWindow(bar) as i32;
            let strip = Strip::layout(
                self.sample,
                self.headset.is_some(),
                self.mouse,
                self.keyboard,
                camera,
                self.icons,
            );
            let width = strip.width * dpi / 96;
            if width == 0 {
                if !self.hwnd.is_null() {
                    self.remove();
                }
                return;
            }
            if ICONS.replace(self.icons) != self.icons || camera_changed {
                self.update(self.sample);
            }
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
                self.update(self.sample);
            }
            let placement = (x, y, width, height);
            if (self.placement != Some(placement) || IsWindowVisible(self.hwnd) == 0)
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
                // Publish the new alpha hit map before routing any wheel input.
                UpdateWindow(self.hwnd);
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

    pub fn update_msi(&mut self, active: bool) {
        if MSI.replace(active) != active {
            self.update(self.sample);
        }
    }
    pub fn update_audio(&mut self, state: crate::redmi::State) {
        let audio = Audio::from(state);
        if !audio.connected && AUDIO.get().connected {
            REDMI_MUTED.set(false);
            let mut previews = LEVELS.get();
            previews[2] = None;
            LEVELS.set(previews);
        }
        if AUDIO.replace(audio) != audio {
            self.update(self.sample);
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
    pub fn update(&mut self, sample: PadState) {
        self.sample = sample;
        if self.hwnd.is_null() {
            return;
        }
        unsafe {
            PAD.set(sample);
            MOUSE.set(self.mouse);
            KEYBOARD.set(self.keyboard);
            HEADSET.set(self.headset);
            let strip = Strip::current();
            let mut parts = Vec::new();
            if strip.msi {
                parts.push("MSI FORCE GC30 V2 · Недавний ввод".into());
            }
            match strip.pad {
                PadState::Absent => (),
                PadState::Receiver => parts.push("8BitDo · На док-станции".into()),
                PadState::Connected(b) => parts.push(format!("8BitDo {}", label(b))),
            }
            if strip.mouse.is_some() {
                let status = match self.mouse {
                    Link::Active(Power::ChargingWithoutLevel) => "Заряжается".into(),
                    Link::Active(Power::Level(b)) => label(Some(b)),
                    Link::Receiver => "В режиме сна".into(),
                    Link::Absent => label(None),
                };
                parts.push(format!("Pulsar {status}"));
            }
            if strip.keyboard.is_some() {
                let status = match self.keyboard {
                    Link::Active(Power::ChargingWithoutLevel) => "Заряжается".into(),
                    Link::Active(Power::Level(b)) => label(Some(b)),
                    _ => "без данных о заряде".into(),
                };
                parts.push(format!("Skyfall {status}"));
            }
            if strip.headset.is_some() {
                parts.push(format!("HATOR {}", label(self.headset)));
            }
            if strip.redmi.is_some() {
                if AUDIO.get().buds == [None; 2] {
                    parts.push("Redmi · ожидание заряда".into());
                }
                for (side, b) in ["Л", "П"].into_iter().zip(AUDIO.get().buds) {
                    if b.is_some() {
                        parts.push(format!("Redmi {side} {}", label(b)));
                    }
                }
            }
            if strip.mic.is_some() {
                parts.push("Fifine Q6T".into());
            }
            if strip.camera.is_some() {
                parts.push("Virtual Kiyo".into());
            }
            if strip.sun.is_some() {
                parts.push("Яркость".into());
            }
            let title = parts.join(" · ");
            let wide: Vec<_> = title.encode_utf16().chain([0]).collect();
            SetWindowTextW(self.hwnd, wide.as_ptr());
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
}

// Expire previews independently of the slower tray refresh.
fn schedule_preview(hwnd: HWND) {
    let first = LEVELS
        .get()
        .into_iter()
        .flatten()
        .map(|(_, at)| at)
        .chain(MIC_PREVIEW.get())
        .min();
    unsafe {
        KillTimer(hwnd, PREVIEW_TIMER);
        if let Some(at) = first {
            let remaining = PREVIEW_TIME.saturating_sub(at.elapsed());
            SetTimer(hwnd, PREVIEW_TIMER, remaining.as_millis() as u32 + 1, None);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => paint(hwnd),
            WM_TIMER if wp == PREVIEW_TIMER => {
                let now = Instant::now();
                LEVELS.set(levels(LEVELS.get(), [None; 3], now));
                MIC_PREVIEW.set(
                    MIC_PREVIEW
                        .get()
                        .filter(|at| now.duration_since(*at) < PREVIEW_TIME),
                );
                schedule_preview(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            WM_LBUTTONUP => {
                let mut rect = zeroed();
                GetClientRect(hwnd, &mut rect);
                let x = lp as i16 as i32;
                let strip = Strip::current();
                if strip.read_only(x, rect.right) {
                    return 0;
                }
                if strip.camera_hit(x, rect.right) {
                    if kiyo_toggle_cover() >= 0 {
                        CAMERA.set(kiyo_camera_status());
                        InvalidateRect(hwnd, null(), 0);
                    }
                } else if strip.mouse_hit(x, rect.right) {
                    let owner = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND;
                    if !owner.is_null() {
                        PostMessageW(owner, crate::tray::MOUSE_SYNC, 0, 0);
                    }
                } else if let Some(target) = strip.zone(x, rect.right) {
                    let message = match target {
                        WheelTarget::Microphone => crate::tray::MIC_TOGGLE,
                        WheelTarget::Volume => crate::tray::SOUND_TOGGLE,
                        WheelTarget::Redmi => crate::tray::REDMI_TOGGLE,
                        WheelTarget::Brightness => crate::tray::LIGHT_TOGGLE,
                    };
                    let owner = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND;
                    if !owner.is_null() {
                        PostMessageW(owner, message, 0, 0);
                    }
                }
            }
            WM_RBUTTONUP => {
                let owner = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND;
                if !owner.is_null() {
                    PostMessageW(owner, crate::tray::PANEL_MENU, 0, 0);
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

// Win32 COLORREF stores the red channel in the low byte.
const ICON_MATTE: u32 = 0x31261b;
const ICON: u32 = 0xe3caab;
const MUTED_RED: u32 = 0x777aff;

fn battery_color(sample: Option<Battery>) -> u32 {
    let Some(b) = sample else { return 0xb3a394 };
    // Stops at 20%, 40%, 60%, 80% and 100%. Power is shown separately.
    let stops = [MUTED_RED, 0x68afff, 0x77dbf5, 0x91e8bd, 0xb6ec85];
    let pos = u32::from(b.percent.clamp(20, 100)) - 20;
    let index = (pos / 20).min(3) as usize;
    let t = pos - index as u32 * 20;
    let mut color = 0;
    for shift in [0, 8, 16] {
        let a = (stops[index] >> shift) & 255;
        let b = (stops[index + 1] >> shift) & 255;
        color |= ((a * (20 - t) + b * t + 10) / 20) << shift;
    }
    color
}
fn dock_pixels(size: u32) -> image::RgbaImage {
    let mut icon = image::load_from_memory(include_bytes!("../assets/pad-dock.png"))
        .expect("embedded dock icon")
        .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    for pixel in icon.pixels_mut() {
        pixel.0.swap(0, 2); // Win32 DIB uses BGRA.
    }
    icon
}

// Draw on a 20-point grid, then downsample once per DPI and state.
fn kiyo_pixels(size: u32, covered: bool) -> image::RgbaImage {
    let ink = if covered { MUTED_RED } else { ICON };
    let pixels = image::RgbaImage::from_fn(160, 160, |x, y| {
        let x = (x as f32 + 0.5) / 8.0 - 10.0;
        let y = (y as f32 + 0.5) / 8.0 - 8.5;
        let radius = x.hypot(y);
        let ring = (5.9..7.5).contains(&radius);
        let lens = (2.35..3.5).contains(&radius) || (x + 0.65).hypot(y + 0.65) < 0.92;
        let stand = (y >= 6.8 && y <= 9.2 && x.abs() < 2.2)
            || ((x.abs() - 5.1).max(0.0)).hypot(y - 9.6) < 0.85;
        let lit = if covered && (x + y).abs() < 2.6 && x.hypot(y) < 10.6 {
            (x + y).abs() < 1.1 && x.hypot(y) < 10.1
        } else {
            ring || lens || stand
        };
        let [r, g, b, _] = if lit { ink } else { ICON_MATTE }.to_le_bytes();
        image::Rgba([b, g, r, 255])
    });
    image::imageops::resize(&pixels, size, size, image::imageops::FilterType::Lanczos3)
}

#[derive(Clone, Copy)]
enum PanelIcon {
    Dock,
    Kiyo,
    Covered,
    Sun,
    Left,
    Right,
    Msi = 8, // indices 6 and 7 cache muted earbuds
}

fn bud_pixels(size: u32, right: bool, muted: bool) -> image::RgbaImage {
    // Mirrored upright stems with a cutout for the speaker grille.
    let pixels = image::RgbaImage::from_fn(160, 160, |x, y| {
        let mut x = (x as f32 + 0.5) / 8.;
        if right {
            x = 20. - x;
        }
        let y = (y as f32 + 0.5) / 8.;
        let head = ((x - 10.) / 5.8).powi(2) + ((y - 6.) / 5.).powi(2) <= 1.;
        let grille = ((x - 13.1) / 1.25).powi(2) + ((y - 5.7) / 2.7).powi(2) <= 1.;
        let stem = (x - 6.7).hypot(y - y.clamp(6., 16.6)) < 2.3;
        let [r, g, b, _] = if (head || stem) && !grille {
            if muted { MUTED_RED } else { ICON }
        } else {
            ICON_MATTE
        }
        .to_le_bytes();
        image::Rgba([b, g, r, 255])
    });
    image::imageops::resize(&pixels, size, size, image::imageops::FilterType::Lanczos3)
}

fn msi_pixels(size: u32) -> image::RgbaImage {
    let pixels = image::RgbaImage::from_fn(160, 160, |x, y| {
        let x = (x as f32 + 0.5) / 8. - 10.;
        let y = (y as f32 + 0.5) / 8.;
        let a = x.abs();
        let grip = (a - 5. - 0.31 * (y - 8.)).hypot(y - y.clamp(8., 14.));
        let body = grip < 2.55 || (y >= 5. && y <= 12. && a < 5.2);
        let cross = ((x + 2.6).abs() < 0.52 && (y - 11.).abs() < 1.6)
            || ((x + 2.6).abs() < 1.6 && (y - 11.).abs() < 0.52);
        let buttons = ((x - 5.).abs() - 1.1).hypot(y - 8.) < 0.65
            || (x - 5.).hypot((y - 8.).abs() - 1.15) < 0.65;
        let sticks = (x + 5.).hypot(y - 8.) < 1.45 || (x - 2.6).hypot(y - 11.) < 1.45;
        let color = if body && !sticks && !buttons && !cross {
            ICON
        } else {
            ICON_MATTE
        };
        let [r, g, b, _] = color.to_le_bytes();
        image::Rgba([b, g, r, 255])
    });
    image::imageops::resize(&pixels, size, size, image::imageops::FilterType::Lanczos3)
}

fn sun_pixels(size: u32, level: u32) -> image::RgbaImage {
    // Fold the eight rays into one octant. Rounded tips grow from a dot.
    let tip = 5.4 + level.min(100) as f32 * 0.033;
    let pixels = image::RgbaImage::from_fn(160, 160, |x, y| {
        let x = ((x as f32 + 0.5) / 8.0 - 10.0).abs();
        let y = ((y as f32 + 0.5) / 8.0 - 10.0).abs();
        let (u, v) = (x.max(y), x.min(y));
        let (along, across) = if v > u * (std::f32::consts::SQRT_2 - 1.0) {
            (
                (u + v) * std::f32::consts::FRAC_1_SQRT_2,
                (u - v) * std::f32::consts::FRAC_1_SQRT_2,
            )
        } else {
            (u, v)
        };
        let ray = (along - along.clamp(5.4, tip)).hypot(across) <= 0.78;
        let ring = (2.5..3.9).contains(&x.hypot(y));
        let [r, g, b, _] = if ray || ring { ICON } else { ICON_MATTE }.to_le_bytes();
        image::Rgba([b, g, r, 255])
    });
    image::imageops::resize(&pixels, size, size, image::imageops::FilterType::Lanczos3)
}

fn draw_icon(dc: HDC, kind: PanelIcon, left: i32, width: i32, height: i32, size: i32) {
    thread_local! {
        static CACHE: std::cell::RefCell<[[image::RgbaImage;2];9]> = Default::default();
        static CACHED_SUN: Cell<u32> = const { Cell::new(101) };
    }
    let size = size.min(width).min(height);
    if size <= 0 {
        return;
    }
    CACHE.with_borrow_mut(|icons| {
        let muted = REDMI_MUTED.get() && matches!(kind, PanelIcon::Left | PanelIcon::Right);
        let pair = &mut icons[kind as usize + if muted { 2 } else { 0 }];
        let level = SUN_LEVEL.get();
        let changed = matches!(kind, PanelIcon::Sun) && CACHED_SUN.replace(level) != level;
        if changed || pair[0].width() != size as u32 {
            let icon = match kind {
                PanelIcon::Left | PanelIcon::Right => {
                    bud_pixels(size as u32, matches!(kind, PanelIcon::Right), muted)
                }
                PanelIcon::Msi => msi_pixels(size as u32),
                PanelIcon::Sun => sun_pixels(size as u32, level),
                PanelIcon::Dock => dock_pixels(size as u32),
                PanelIcon::Kiyo => kiyo_pixels(size as u32, false),
                PanelIcon::Covered => kiyo_pixels(size as u32, true),
            };
            // The dock asset and rasterized glyphs share a dark matte.
            // Recover coverage from the channel with the greatest contrast.
            let red = muted || matches!(kind, PanelIcon::Covered);
            let ink = if red { MUTED_RED } else { ICON }.to_le_bytes();
            let channel = if red { 2 } else { 0 };
            let bg = ICON_MATTE.to_le_bytes()[2 - channel];
            let range = u32::from(ink[2 - channel] - bg);
            *pair = [0, 255].map(|matte| {
                image::RgbaImage::from_fn(icon.width(), icon.height(), |x, y| {
                    let coverage =
                        u32::from(icon.get_pixel(x, y)[channel].saturating_sub(bg)).min(range);
                    let blend = |c: u8| {
                        ((u32::from(c) * coverage + matte * (range - coverage) + range / 2) / range)
                            as u8
                    };
                    image::Rgba([blend(ink[2]), blend(ink[1]), blend(ink[0]), 255])
                })
            });
        }
        let icon = &pair[usize::from(unsafe { GetBkColor(dc) } != 0)];
        let mut info: BITMAPINFO = unsafe { zeroed() };
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size;
        info.bmiHeader.biHeight = -size;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        unsafe {
            SetDIBitsToDevice(
                dc,
                left + (width - size) / 2,
                (height - size) / 2,
                size as u32,
                size as u32,
                0,
                0,
                0,
                size as u32,
                icon.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
            );
        }
    });
}

#[test]
fn sun_rays_grow_at_common_scales() {
    for size in [20, 25, 30, 40] {
        let mut previous = 0;
        for level in (0..=100).step_by(5) {
            let icon = sun_pixels(size, level);
            let ink: u32 = icon.pixels().map(|p| u32::from(p[0])).sum();
            assert!(ink > previous);
            previous = ink;
        }
    }
}

#[test]
fn kiyo_icon_at_common_scales() {
    for size in [20, 25, 30, 40] {
        let live = kiyo_pixels(size, false);
        let covered = kiyo_pixels(size, true);
        assert_eq!(live.get_pixel(0, 0).0, [0x31, 0x26, 0x1b, 255]);
        assert!(live.get_pixel(size / 2, size / 10)[0] > 160);
        assert!(live.get_pixel(size / 2, size * 9 / 10)[0] > 160);
        assert!(covered.get_pixel(size / 2 - 1, size * 17 / 40)[2] > 160);
    }
}

#[test]
fn dock_icon_matches_panel_at_common_scales() {
    for size in [24, 30, 36, 48] {
        let icon = dock_pixels(size);
        assert_eq!(icon.get_pixel(0, 0).0, [0x31, 0x26, 0x1b, 255]);
        let row = size * 19 / 24;
        assert!(icon.get_pixel(size / 2, row)[0] < icon.get_pixel(size / 6, row)[0]);
    }
}

// GDI does not preserve alpha. The difference between two matte passes
// yields coverage, while the black pass already contains premultiplied RGB.
fn panel_alpha(black: &mut [u8], white: &[u8]) {
    for (p, q) in black.chunks_exact_mut(4).zip(white.chunks_exact(4)) {
        let delta = (0..3).map(|i| q[i].saturating_sub(p[i])).min().unwrap();
        // Zero-alpha pixels pass clicks to Explorer. Keep the entire hit area.
        p[3] = (255 - delta).max(1);
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = zeroed();
        BeginPaint(hwnd, &mut ps);
        let mut r: RECT = zeroed();
        GetClientRect(hwnd, &mut r);
        if r.right > 0 && r.bottom > 0 {
            present(hwnd, r);
        }
        EndPaint(hwnd, &ps);
    }
}

fn present(hwnd: HWND, r: RECT) -> bool {
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return false;
        }
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = r.right;
        info.bmiHeader.biHeight = -r.bottom;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return false;
        }
        let old = SelectObject(dc, bitmap);
        let len = r.right as usize * r.bottom as usize * 4;
        draw_panel(dc, r, 0xffffff);
        GdiFlush();
        let white = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
        draw_panel(dc, r, 0);
        GdiFlush();
        panel_alpha(
            std::slice::from_raw_parts_mut(bits.cast::<u8>(), len),
            &white,
        );
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = UpdateLayeredWindow(
            hwnd,
            null_mut(),
            null(),
            &SIZE {
                cx: r.right,
                cy: r.bottom,
            },
            dc,
            &POINT { x: 0, y: 0 },
            0,
            &blend,
            ULW_ALPHA,
        );
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ok != 0
    }
}

fn draw_panel(dc: HDC, r: RECT, matte: u32) {
    unsafe {
        let strip = Strip::current();
        let px = |n: i32| strip.scaled(n, r.right);
        let saved = SaveDC(dc);
        let brush = GetStockObject(DC_BRUSH);
        SelectObject(dc, brush);
        SelectObject(dc, GetStockObject(NULL_PEN));
        SetBkColor(dc, matte);
        SetDCBrushColor(dc, matte);
        FillRect(dc, &r, brush);
        SetBkMode(dc, TRANSPARENT as i32);
        let draw_line = |left, right, size, weight, face, color, label: &str, row: RECT| {
            // DrawTextW can dereference the UTF-16 pointer even for a zero count.
            // A charging Skyfall has only the keyboard glyph and bolt.
            if label.is_empty() {
                return;
            }
            let font = CreateFontW(
                -px(size),
                0,
                0,
                0,
                weight,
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
                ..row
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
        let draw = |left, right, size, face, color, label: &str| {
            draw_line(left, right, size, 500, face, color, label, r)
        };
        let device = |left: i32, icon: &str, tint, charging: bool, color, text: &str| {
            let offset = if charging { 4 } else { 0 };
            draw(
                left + 2,
                left + 31 - offset,
                17,
                w!("Segoe MDL2 Assets"),
                tint,
                icon,
            );
            if charging {
                draw(
                    left + 23,
                    left + 36,
                    12,
                    w!("Segoe MDL2 Assets"),
                    0x54dcff, // #FFDC54
                    "\u{e945}",
                );
            }
            draw(
                left + 29 + offset,
                left + 73,
                14,
                w!("Segoe UI Semibold"),
                color,
                text,
            );
        };
        let sample = strip.pad.battery();
        let headset = HEADSET.get();
        use gamepad::BridgePhase::*;
        let icon_color = match PHASE.get() {
            MouseMode => 0xf5d564,
            Paused => 0x79ceff,
            VigemMissing => MUTED_RED,
            Connected | WaitingController => ICON,
        };
        let left = strip.pad_left;
        if let Some(b) = sample {
            device(
                left,
                "\u{e7fc}",
                icon_color,
                b.charging,
                battery_color(sample),
                &label(sample),
            );
        }
        if strip.pad == PadState::Receiver {
            // A controller resting on a cradle. The receiver alone cannot
            // distinguish docking from switching off the controller.
            draw_icon(
                dc,
                PanelIcon::Dock,
                px(left),
                px(left + CONTROL_WIDTH) - px(left),
                r.bottom,
                px(24),
            );
        } else if strip.pad == PadState::Connected(None) {
            draw(
                left,
                left + CONTROL_WIDTH,
                18,
                w!("Segoe MDL2 Assets"),
                icon_color,
                "\u{e7fc}",
            );
        }
        if strip.msi {
            draw_icon(dc, PanelIcon::Msi, 0, px(CONTROL_WIDTH), r.bottom, px(24));
        }
        let [volume, brightness, redmi_volume] = LEVELS.get();
        if let (Some(left), Link::Receiver) = (strip.mouse, MOUSE.get()) {
            draw(
                left,
                left + CONTROL_WIDTH,
                17,
                w!("Segoe MDL2 Assets"),
                ICON,
                "\u{e962}",
            );
        } else if let (Some(left), Link::Active(battery)) = (strip.mouse, MOUSE.get()) {
            let (color, text) = match battery {
                Power::Level(b) => (battery_color(Some(b)), label(Some(b))),
                Power::ChargingWithoutLevel => (ICON, "Заряд".into()),
            };
            device(left, "\u{e962}", ICON, battery.charging(), color, &text);
        }
        if let Some(left) = strip.keyboard {
            let glyph = "\u{e765}";
            match KEYBOARD.get() {
                Link::Receiver => draw(
                    left,
                    left + CONTROL_WIDTH,
                    17,
                    w!("Segoe MDL2 Assets"),
                    ICON,
                    glyph,
                ),
                Link::Active(Power::ChargingWithoutLevel) => {
                    device(left + 2, glyph, ICON, true, ICON, "")
                }
                Link::Active(Power::Level(b)) => device(
                    left,
                    glyph,
                    ICON,
                    b.charging,
                    battery_color(Some(b)),
                    &label(Some(b)),
                ),
                Link::Absent => (),
            }
        }
        if let Some(left) = strip.headset {
            let tint = if MUTED.get() { MUTED_RED } else { ICON };
            let (color, text) = volume.map_or_else(
                || (battery_color(headset), label(headset)),
                |(v, _)| (ICON, format!("{v}%")),
            );
            device(
                left,
                "\u{e7f6}",
                tint,
                headset.is_some_and(|b| b.charging),
                color,
                &text,
            );
        }
        let audio = AUDIO.get();
        if let Some(left) = strip.redmi {
            if let Some((icon, b)) = audio.single() {
                draw_icon(dc, icon, px(left + 2), px(25), r.bottom, px(21));
                draw(
                    left + 26,
                    left + BUD_WIDTH,
                    14,
                    w!("Segoe UI Semibold"),
                    if redmi_volume.is_some() {
                        ICON
                    } else {
                        battery_color(Some(b))
                    },
                    &redmi_volume.map_or_else(|| label(Some(b)), |(v, _)| format!("{v}%")),
                );
            } else {
                draw_icon(dc, PanelIcon::Left, px(left + 4), px(16), r.bottom, px(16));
                draw_icon(
                    dc,
                    PanelIcon::Right,
                    px(left + 19),
                    px(16),
                    r.bottom,
                    px(16),
                );
                if let Some((v, _)) = redmi_volume {
                    draw(
                        left + 37,
                        left + BUD_PAIR_WIDTH,
                        14,
                        w!("Segoe UI Semibold"),
                        ICON,
                        &format!("{v}%"),
                    );
                } else {
                    for (i, side) in ["L", "R"].into_iter().enumerate() {
                        let mid = r.bottom / 2;
                        let row = if i == 0 {
                            RECT {
                                top: px(1),
                                bottom: mid,
                                ..r
                            }
                        } else {
                            RECT {
                                top: mid,
                                bottom: r.bottom - px(1),
                                ..r
                            }
                        };
                        let b = audio.buds[i];
                        draw_line(
                            left + 38,
                            left + 48,
                            11,
                            700,
                            w!("Segoe UI"),
                            ICON,
                            side,
                            row,
                        );
                        draw_line(
                            left + 48,
                            left + BUD_PAIR_WIDTH,
                            11,
                            700,
                            w!("Segoe UI"),
                            battery_color(b),
                            &label(b),
                            row,
                        );
                    }
                }
            }
        }
        let marked = match audio.output {
            Output::Hator => strip.headset,
            Output::Redmi => strip.redmi,
            Output::Other => None,
        };
        if let Some(left) = marked {
            SetDCBrushColor(dc, 0xd1c1b2);
            let x = px(left
                + if Some(left) == strip.redmi && audio.single().is_none() {
                    35
                } else {
                    26
                });
            let y = r.bottom / 2 - px(7);
            let radius = px(2).max(2);
            Ellipse(dc, x - radius, y - radius, x + radius + 1, y + radius + 1);
        }
        if ICONS.get().dividers() {
            SetDCBrushColor(dc, 0x594837);
            for x in (strip.pad != PadState::Absent)
                .then_some(strip.pad_left)
                .into_iter()
                .chain(strip.mouse)
                .chain(strip.keyboard)
                .chain(strip.headset)
                .chain(strip.redmi)
                .chain(strip.mic)
                .chain(strip.camera)
                .chain(strip.sun)
                .filter(|x| *x > 0)
            {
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
        }
        if let Some(left) = strip.sun {
            if let Some((v, _)) = brightness {
                draw(
                    left + 1,
                    left + CONTROL_WIDTH,
                    14,
                    w!("Segoe UI Semibold"),
                    ICON,
                    &format!("{v}%"),
                );
            } else {
                draw_icon(
                    dc,
                    PanelIcon::Sun,
                    px(left),
                    px(left + CONTROL_WIDTH) - px(left),
                    r.bottom,
                    px(20),
                );
            }
        }
        if let Some(left) = strip.camera {
            let kind = if CAMERA.get() == 2 {
                PanelIcon::Covered
            } else {
                PanelIcon::Kiyo
            };
            draw_icon(
                dc,
                kind,
                px(left),
                px(left + CONTROL_WIDTH) - px(left),
                r.bottom,
                px(20),
            );
        }
        if let Some(left) = strip.mic {
            let color = match MIC.get() {
                Some((false, _)) => ICON,
                Some((true, _)) => MUTED_RED,
                None => 0x88796c,
            };
            if let (Some((_, v)), Some(_)) = (MIC.get(), MIC_PREVIEW.get()) {
                draw(
                    left + 1,
                    left + CONTROL_WIDTH,
                    14,
                    w!("Segoe UI Semibold"),
                    ICON,
                    &format!("{v}%"),
                );
            } else {
                draw(
                    left + 1,
                    left + CONTROL_WIDTH,
                    17,
                    w!("Segoe MDL2 Assets"),
                    color,
                    "\u{e720}",
                );
            }
        }
        RestoreDC(dc, saved);
    }
}

#[test]
fn transparent_panel_retains_hits_and_antialiasing() {
    let mut pixels = [0, 0, 0, 0, 90, 70, 50, 0, 120, 150, 200, 0];
    panel_alpha(
        &mut pixels,
        &[255, 255, 255, 0, 217, 197, 177, 0, 120, 150, 200, 0],
    );
    assert_eq!(pixels, [0, 0, 0, 1, 90, 70, 50, 128, 120, 150, 200, 255]);
}

#[cfg(test)]
#[test]
fn skyfall_paints_charge_only_and_returns_to_percent() {
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            384,
            32,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!hwnd.is_null());
        let prior = KEYBOARD.get();
        let icons = ICONS.replace(Icons::ALL);
        let level = Power::Level(Battery {
            percent: 1,
            charging: false,
        });
        for power in [level, Power::ChargingWithoutLevel, level] {
            KEYBOARD.set(Link::Active(power));
            assert!(Strip::current().keyboard.is_some());
            InvalidateRect(hwnd, null(), 0);
            paint(hwnd);
            assert!(present(
                hwnd,
                RECT {
                    left: 0,
                    top: 0,
                    right: 384,
                    bottom: 32
                }
            ));
        }
        KEYBOARD.set(prior);
        ICONS.set(icons);
        DestroyWindow(hwnd);
    }
}

#[cfg(test)]
#[test]
fn charge_palette_is_continuous_and_independent_of_power() {
    let color = |percent, charging| battery_color(Some(Battery { percent, charging }));
    assert_eq!(color(0, false), MUTED_RED);
    assert_eq!(color(20, true), MUTED_RED);
    assert_eq!(color(100, true), 0xb6ec85);
    for p in 21..=100 {
        let c = color(p, false);
        assert_eq!(c, color(p, true));
        assert_ne!(c, color(p - 1, false));
        for shift in [0, 8, 16] {
            assert!(((c >> shift) & 255).abs_diff((color(p - 1, false) >> shift) & 255) <= 4);
        }
    }
}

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
    panel.update(PadState::Connected(pad));
    assert!(panel.update_headset(headphones));
    assert!(!panel.update_headset(headphones));
    let powered = Some(Battery {
        percent: 18,
        charging: true,
    });
    assert!(panel.update_headset(powered));
    assert_eq!(battery_color(panel.headset), MUTED_RED);
    assert!(panel.update_headset(headphones));
    panel.update_mouse(Link::Active(Power::Level(headphones.unwrap())));
    panel.update_mouse(Link::Active(Power::Level(powered.unwrap())));
    assert_eq!(panel.mouse, Link::Active(Power::Level(powered.unwrap())));
    assert_eq!(label(panel.sample.battery()), "99%");
    assert_eq!(battery_color(panel.headset), 0x777aff);
    panel.remove();
    assert_eq!(panel.headset, headphones);
    panel.update(PadState::Absent);
    assert_eq!(label(panel.headset), "18%");
    assert!(panel.update_headset(None));
    assert_eq!(label(panel.headset), "—");
}

#[cfg(test)]
#[test]
#[ignore = "requires the interactive Windows taskbar"]
fn taskbar_hit_test() {
    let mut panel = Panel::default();
    panel.update(PadState::Connected(Some(Battery {
        percent: 100,
        charging: false,
    })));
    panel.update_headset(Some(Battery {
        percent: 100,
        charging: true,
    }));
    panel.refresh(null_mut());
    unsafe {
        UpdateWindow(panel.hwnd);
    }
    let rect = bounds(panel.hwnd).expect("panel creation");
    let points = [35, 112, 165, 216].map(|x| POINT {
        x: rect.left + (rect.right - rect.left) * x / Strip::current().width,
        y: (rect.top + rect.bottom) / 2,
    });
    let hit = points.map(|point| panel.wheel_target(point));
    panel.update_mouse(Link::Active(Power::ChargingWithoutLevel));
    panel.refresh(null_mut());
    let expanded = bounds(panel.hwnd).expect("panel with Pulsar");
    assert!(expanded.left < rect.left);
    assert_eq!(expanded.right, rect.right);
    assert_eq!(points.map(|point| panel.wheel_target(point)), hit);
    unsafe {
        SetWindowLongPtrW(panel.hwnd, GWLP_USERDATA, panel.hwnd as isize);
        let strip = Strip::current();
        let x = strip.scaled(strip.mouse.unwrap() + 30, expanded.right - expanded.left);
        SendMessageW(panel.hwnd, WM_LBUTTONUP, 0, x as isize);
        let mut msg = zeroed();
        let command = crate::tray::MOUSE_SYNC;
        assert_ne!(
            PeekMessageW(&mut msg, panel.hwnd, command, command, PM_REMOVE),
            0
        );
    }
    panel.update_mouse(Link::Receiver);
    panel.refresh(null_mut());
    let sleeping = bounds(panel.hwnd).expect("panel with sleeping Pulsar");
    assert!(expanded.left < sleeping.left && sleeping.left < rect.left);
    assert_eq!(sleeping.right, rect.right);
    unsafe {
        let strip = Strip::current();
        let x = strip.scaled(strip.mouse.unwrap() + 22, sleeping.right - sleeping.left);
        SendMessageW(panel.hwnd, WM_LBUTTONUP, 0, x as isize);
        let mut msg = zeroed();
        assert_eq!(
            PeekMessageW(&mut msg, panel.hwnd, WM_APP, WM_APP + 8, PM_REMOVE),
            0
        );
    }
    panel.update_mouse(Link::Active(Power::Level(Battery {
        percent: 90,
        charging: false,
    })));
    panel.refresh(null_mut());
    assert_eq!(bounds(panel.hwnd).unwrap().left, expanded.left);
    panel.update_mouse(Link::Absent);
    panel.refresh(null_mut());
    assert_eq!(bounds(panel.hwnd).unwrap().left, rect.left);
    // Route test posts to this window, never to a live audio worker.
    unsafe {
        SetWindowLongPtrW(panel.hwnd, GWLP_USERDATA, panel.hwnd as isize);
        for (i, p) in points.iter().enumerate() {
            let lp = ((p.y - rect.top) << 16) | (p.x - rect.left);
            SendMessageW(panel.hwnd, WM_LBUTTONUP, 0, lp as isize);
            let mut msg = zeroed();
            assert_eq!(
                PeekMessageW(
                    &mut msg,
                    panel.hwnd,
                    crate::tray::CALLBACK,
                    crate::tray::CALLBACK,
                    PM_REMOVE
                ),
                0
            );
            if i == 0 {
                assert_eq!(
                    PeekMessageW(&mut msg, panel.hwnd, WM_APP, WM_APP + 32, PM_REMOVE),
                    0
                );
            }
            for (index, command) in [
                (1, crate::tray::SOUND_TOGGLE),
                (2, crate::tray::MIC_TOGGLE),
                (3, crate::tray::LIGHT_TOGGLE),
            ] {
                assert_eq!(
                    PeekMessageW(&mut msg, panel.hwnd, command, command, PM_REMOVE) != 0,
                    i == index
                );
            }
        }
    }
    panel.update_keyboard(Link::Active(Power::ChargingWithoutLevel));
    panel.update_msi(true);
    panel.refresh(null_mut());
    let strip = Strip::current();
    let rect = bounds(panel.hwnd).unwrap();
    unsafe {
        SetWindowLongPtrW(panel.hwnd, GWLP_USERDATA, panel.hwnd as isize);
        for left in [0, strip.pad_left, strip.keyboard.unwrap()] {
            let x = strip.scaled(left + 16, rect.right - rect.left);
            SendMessageW(panel.hwnd, WM_LBUTTONUP, 0, x as isize);
            let mut msg = zeroed();
            assert_eq!(
                PeekMessageW(&mut msg, panel.hwnd, WM_APP, WM_APP + 32, PM_REMOVE),
                0
            );
        }
        for x in 0..rect.right - rect.left {
            SendMessageW(panel.hwnd, WM_RBUTTONUP, 0, x as isize);
            let mut msg = zeroed();
            assert_ne!(
                PeekMessageW(&mut msg, panel.hwnd, WM_APP, WM_APP + 32, PM_REMOVE),
                0
            );
            assert_eq!(msg.message, crate::tray::PANEL_MENU);
        }
    }
    panel.update_msi(false);
    panel.update_keyboard(Link::Absent);
    // The notification-area icon is independent of the taskbar strip.
    panel.icons = Icons::decode("0");
    panel.refresh(null_mut());
    assert!(panel.hwnd.is_null());
    for (item, target) in [
        (Item::Brightness, WheelTarget::Brightness),
        (Item::Mic, WheelTarget::Microphone),
        (Item::Headset, WheelTarget::Volume),
    ] {
        panel.icons.toggle(item);
        panel.refresh(null_mut());
        unsafe { UpdateWindow(panel.hwnd) };
        let r = bounds(panel.hwnd).unwrap();
        assert_eq!(r.right, rect.right);
        let point = POINT {
            x: (r.left + r.right) / 2,
            y: (r.top + r.bottom) / 2,
        };
        assert_eq!(panel.wheel_target(point), Some(target));
        panel.icons.toggle(item);
    }
    panel.remove();
    assert_eq!(
        hit,
        [
            None,
            Some(WheelTarget::Volume),
            Some(WheelTarget::Microphone),
            Some(WheelTarget::Brightness)
        ]
    );
    assert_eq!(panel.wheel_target(points[1]), None);
}

#[cfg(test)]
fn test_pad() -> PadState {
    PadState::Connected(Some(Battery {
        percent: 70,
        charging: false,
    }))
}
#[test]
fn dock_and_connected_click_zones() {
    for pad in [
        PadState::Absent,
        PadState::Receiver,
        PadState::Connected(None),
        test_pad(),
    ] {
        let strip = Strip::new(pad, true, Link::Active(Power::ChargingWithoutLevel));
        let width = strip.width * 2;
        let edge = strip.mouse.unwrap() * 2;
        assert_eq!(
            strip.pad_hit(20, width),
            matches!(pad, PadState::Connected(_))
        );
        assert!(!strip.pad_hit(edge, width));
        assert!(strip.mouse_hit(edge + 4, width));
        if pad == PadState::Receiver {
            assert_eq!(edge, CONTROL_WIDTH * 2);
            assert_eq!(strip.zone(20, width), None);
        }
    }
}
#[test]
fn mouse_sleep_wake_and_removal() {
    let awake = Link::Active(Power::Level(Battery {
        percent: 72,
        charging: true,
    }));
    for pad in [PadState::Absent, PadState::Receiver, test_pad()] {
        for headset in [false, true] {
            let base = Strip::new(pad, headset, Link::Absent);
            for (state, extra) in [
                (awake, BATTERY_WIDTH),
                (Link::Receiver, CONTROL_WIDTH),
                (awake, BATTERY_WIDTH),
                (Link::Absent, 0),
            ] {
                let strip = Strip::new(pad, headset, state);
                assert_eq!(strip.width, base.width + extra);
                assert_eq!(strip.headset, base.headset.map(|x| x + extra));
                assert_eq!(strip.sun, base.sun.map(|x| x + extra));
                if let Some(x) = strip.mouse {
                    for scale in [1, 2] {
                        let center = (x + 22) * scale;
                        assert_eq!(strip.mouse_hit(center, strip.width * scale), state == awake);
                        assert_eq!(strip.zone(center, strip.width * scale), None);
                        assert!(!strip.mouse_hit((x + extra + 1) * scale, strip.width * scale));
                    }
                }
            }
        }
    }
}
#[test]
fn skyfall_sleep_wake_and_unplug_move_volume_zone() {
    let awake = Link::Active(Power::Level(Battery {
        percent: 42,
        charging: false,
    }));
    for (keyboard, size) in [
        (Link::Receiver, CONTROL_WIDTH),
        (awake, BATTERY_WIDTH),
        (Link::Active(Power::ChargingWithoutLevel), CONTROL_WIDTH),
        (awake, BATTERY_WIDTH),
        (Link::Absent, 0),
    ] {
        let strip = Strip::layout(
            PadState::Absent,
            true,
            Link::Receiver,
            keyboard,
            0,
            Icons::default(),
        );
        assert_eq!(strip.headset, Some(CONTROL_WIDTH + size));
        for scale in [1., 1.25, 1.5, 2.] {
            let width = (strip.width as f32 * scale) as i32;
            let edge = strip.scaled(CONTROL_WIDTH + size, width);
            assert_eq!(strip.keyboard_hit(edge - 1, width), size > 0);
            assert!(!strip.keyboard_hit(edge, width));
            assert_eq!(strip.zone(edge, width), None);
            assert_eq!(strip.zone(edge + 2, width), Some(WheelTarget::Volume));
        }
        let x = CONTROL_WIDTH + 16;
        assert_eq!(strip.keyboard_hit(x, strip.width), size > 0);
        assert_eq!(
            strip.zone(x, strip.width),
            (size == 0).then_some(WheelTarget::Volume)
        );
        assert_eq!(strip.zone(x + size, strip.width), Some(WheelTarget::Volume));
    }
}

#[test]
fn all_icon_choices_keep_hit_targets_and_separators_aligned() {
    assert_eq!(Icons::decode("0\n").bits(), 0);
    assert_eq!(Icons::decode("1\n"), Icons::default());
    assert_eq!(Icons::decode("icons=127"), Icons::default());
    assert_eq!(Icons::decode("icons=64").bits(), 64);
    assert_eq!(Icons::decode("icons=2").bits(), 898);
    assert_eq!(Icons::decode("icons2=64").bits(), 64);
    assert_eq!(Icons::decode("icons2=255"), Icons::default());
    assert_eq!(Icons::decode("icons3=64").bits(), 64);
    assert_eq!(Icons::decode("icons3=511"), Icons::default());
    assert!(!Icons::decode("icons4=1023").dividers());
    for bits in 0..=1023 {
        let mut saved = Icons::from_bits(bits);
        let count = saved.panel_count();
        saved.toggle_dividers();
        assert!(saved.dividers());
        assert_eq!(saved.any_icons(), bits != 0);
        assert_eq!(saved.panel_count(), count);
        assert_eq!(Icons::decode(&saved.encode()), saved);
        MSI.set(true);
        let icons = Icons::from_bits(bits);
        assert_eq!(Icons::decode(&icons.encode()), icons);
        let strip = Strip::layout(
            test_pad(),
            true,
            Link::Active(Power::ChargingWithoutLevel),
            Link::Active(Power::Level(Battery {
                percent: 88,
                charging: false,
            })),
            1,
            icons,
        );
        for scale in [1., 1.25, 1.5, 2.] {
            let width = (strip.width as f32 * scale) as i32;
            let mut offset = 0;
            for (item, size, zone) in [
                (Item::Msi, CONTROL_WIDTH, None),
                (Item::Gamepad, BATTERY_WIDTH, None),
                (Item::Mouse, BATTERY_WIDTH, None),
                (Item::Keyboard, BATTERY_WIDTH, None),
                (Item::Headset, BATTERY_WIDTH, Some(WheelTarget::Volume)),
                (Item::Mic, CONTROL_WIDTH, Some(WheelTarget::Microphone)),
                (Item::Camera, CONTROL_WIDTH, None),
                (
                    Item::Brightness,
                    CONTROL_WIDTH,
                    Some(WheelTarget::Brightness),
                ),
            ] {
                if !icons.has(item) {
                    continue;
                }
                if offset > 0 {
                    let divider = strip.scaled(offset, width);
                    assert_eq!(strip.zone(divider, width), None);
                    assert!(!strip.keyboard_hit(divider, width));
                    assert!(!strip.mouse_hit(divider, width) && !strip.camera_hit(divider, width));
                }
                let x = strip.scaled(offset + size / 2, width);
                assert_eq!(strip.zone(x, width), zone);
                assert_eq!(
                    strip.read_only(x, width),
                    matches!(item, Item::Msi | Item::Gamepad | Item::Keyboard)
                );
                assert_eq!(strip.pad_hit(x, width), matches!(item, Item::Gamepad));
                assert_eq!(strip.keyboard_hit(x, width), matches!(item, Item::Keyboard));
                assert_eq!(strip.mouse_hit(x, width), matches!(item, Item::Mouse));
                assert_eq!(strip.camera_hit(x, width), matches!(item, Item::Camera));
                offset += size;
            }
            assert_eq!(offset, strip.width);
        }
        MSI.set(false);
        let idle = Strip::layout(
            PadState::Absent,
            false,
            Link::Absent,
            Link::Absent,
            0,
            icons,
        );
        assert_eq!(
            idle.width,
            CONTROL_WIDTH
                * (i32::from(icons.has(Item::Brightness)) + i32::from(icons.has(Item::Mic)))
        );
    }
}

#[test]
fn compact_zones() {
    use WheelTarget::*;
    for (pad, headset, width) in [
        (true, true, 238),
        (false, true, 163),
        (true, false, 163),
        (false, false, 88),
    ] {
        let state = if pad { test_pad() } else { PadState::Absent };
        let s = Strip::new(state, headset, Link::Absent);
        let bigger = Strip::new(state, headset, Link::Active(Power::ChargingWithoutLevel));
        assert_eq!(bigger.width, width + 75);
        assert_eq!(bigger.zone(bigger.mouse.unwrap() + 30, bigger.width), None);
        assert!(bigger.mouse_hit((bigger.mouse.unwrap() + 30) * 2, bigger.width * 2));
        assert!(!bigger.mouse_hit(bigger.mouse.unwrap() + 75, bigger.width));
        assert!(!s.mouse_hit(30, s.width));
        assert_eq!(
            bigger.zone(bigger.width - 22, bigger.width),
            Some(Brightness)
        );
        assert_eq!(s.width, width);
        assert_eq!(s.zone(width - 22, width), Some(Brightness));
        assert_eq!(s.zone(width - 66, width), Some(Microphone));
        assert_eq!(
            s.zone(20, width),
            if pad {
                None
            } else if headset {
                Some(Volume)
            } else {
                Some(Microphone)
            }
        );
    }
}
#[test]
fn wheel_zones_follow_dividers() {
    use WheelTarget::*;
    let strip = Strip::new(test_pad(), true, Link::Absent);
    for width in [238, 298, 357, 476] {
        assert_eq!(
            [35, 75, 90, 130, 150, 165, 194, 216, strip.width]
                .map(|x| strip.zone(strip.scaled(x, width), width)),
            [
                None,
                None,
                Some(Volume),
                Some(Volume),
                None,
                Some(Microphone),
                None,
                Some(Brightness),
                None
            ]
        );
    }
}

fn levels<const N: usize>(
    previous: [Option<(u32, Instant)>; N],
    values: [Option<u32>; N],
    now: Instant,
) -> [Option<(u32, Instant)>; N] {
    std::array::from_fn(|i| {
        values[i]
            .map(|v| (v, now))
            .or_else(|| previous[i].filter(|(_, at)| now.duration_since(*at) < PREVIEW_TIME))
    })
}
#[test]
fn independent_level_timeouts() {
    let t = Instant::now();
    let initial = levels([None; 2], [Some(60), Some(90)], t);
    let later = levels(initial, [Some(62), None], t + Duration::from_millis(400));
    assert_eq!(
        levels(later, [None; 2], t + Duration::from_millis(799)),
        later
    );
    let expired = levels(later, [None; 2], t + Duration::from_millis(800));
    assert_eq!(expired.map(|v| v.map(|x| x.0)), [Some(62), None]);
    assert_eq!(
        levels(expired, [None; 2], t + Duration::from_millis(1200)),
        [None; 2]
    );
}

#[test]
fn camera_is_click_only_and_does_not_steal_mic_wheel() {
    let strip = Strip::layout(
        PadState::Absent,
        false,
        Link::Absent,
        Link::Absent,
        2,
        Icons::default(),
    );
    for width in [strip.width, strip.width * 2] {
        assert!(!strip.camera_hit(width - 1, width));
        assert_eq!(strip.zone(width - 1, width), Some(WheelTarget::Brightness));
        assert_eq!(strip.zone(width / 6, width), Some(WheelTarget::Microphone));
        assert!(strip.camera_hit(width / 2, width));
        assert_eq!(strip.zone(width / 2, width), None);
    }
}

#[test]
fn redmi_moves_controls_without_stealing_audio() {
    let b = Some(Battery {
        percent: 75,
        charging: false,
    });
    let docked = Some(Battery {
        percent: 100,
        charging: true,
    });
    for (connected, left, right, shown) in [
        (false, b, b, 0),
        (true, None, None, 2),
        (true, b, b, 2),
        (true, docked, b, 1),
        (true, b, docked, 1),
        (true, b, None, 1),
        (true, None, b, 1),
    ] {
        let mut panel = Panel::default();
        panel.update_audio(crate::redmi::State {
            connected,
            levels: [left, right, None],
            ..Default::default()
        });
        let strip = Strip::new(PadState::Absent, true, Link::Absent);
        assert_eq!(strip.redmi, (shown > 0).then_some(BATTERY_WIDTH));
        assert_eq!(
            strip.mic,
            Some(BATTERY_WIDTH + [0, BUD_WIDTH, BUD_PAIR_WIDTH][shown])
        );
        assert_eq!(strip.sun, Some(strip.width - CONTROL_WIDTH));
        assert_eq!(strip.zone(30, strip.width), Some(WheelTarget::Volume));
        if shown > 0 {
            assert_eq!(strip.zone(90, strip.width), Some(WheelTarget::Redmi));
        }
        if left == docked {
            assert_eq!(AUDIO.get().buds, [None, b]);
        }
    }
    AUDIO.set(Audio::default());
}
