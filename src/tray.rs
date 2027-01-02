use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use eframe::egui::Context;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use crate::microphone::{Action, Client};
use crate::monitors::{Command, WHEEL_STEP};
use crate::panel::{Icons, Item, WheelTarget};
unsafe extern "C" {
    fn kiyo_watch(start: i32);
}
pub(crate) const MIC_TOGGLE: u32 = WM_APP + 4;
pub(crate) const REDMI_TOGGLE: u32 = WM_APP + 10;
pub(crate) const SOUND_TOGGLE: u32 = WM_APP + 5;
pub(crate) const LIGHT_TOGGLE: u32 = WM_APP + 6;
pub(crate) const MOUSE_SYNC: u32 = WM_APP + 7;
use crate::headset::audio::Change;

pub(crate) const PANEL_MENU: u32 = WM_APP + 11;
pub(crate) const CALLBACK: u32 = WM_APP + 1;
const SET_ICONS: u32 = WM_APP + 2;
const SHOW_WINDOW: u32 = WM_APP + 3;
const ICON_ID: u32 = 1;
const DEVICE_TIMER: usize = 2;
const RECT_TIMER: usize = 1;
const FEEDBACK_TIMER: usize = 3;
const SESSION_TIMER: usize = 4;
const TRANSPORT_TIMER: usize = 5;
const MENU_SHOW: u32 = 1;
const MENU_EXIT: u32 = 2;
const MENU_RESTART: u32 = 4;
const KEY_SELECT: u32 = NIN_SELECT | 1;
const CLASS_NAME: *const u16 = w!("MyDevicesTrayWindow");

use gamepad::Shortcut;
const PAD_COMMANDS: &[(&str, Shortcut)] = &[
    ("Пауза / возобновление", Shortcut::Pause),
    ("Тест вибрации", Shortcut::Rumble),
    ("Сделать скриншот", Shortcut::Screenshot),
    ("Папка скриншотов", Shortcut::Folder),
    ("Открыть config.json", Shortcut::Config),
    ("Перечитать настройки", Shortcut::Reload),
    ("Настроить HidHide", Shortcut::Hide),
    ("Снять скрытие HidHide", Shortcut::Unhide),
    ("Автозапуск my-devices", Shortcut::Autostart),
];
const MENU_GAMEPAD: usize = 3;
const PAD_BASE: usize = 10;

pub enum Event {
    ShowDevices,
    MouseSync,
    Gamepad,
    Shortcut(Shortcut),
    Battery(Option<crate::battery::Battery>),
    Headset(Option<crate::battery::Battery>),
    Show,
    Exit,
    Restart,
    TaskbarCreated,
    Status { visible: bool, wheel: bool },
}

pub struct Tray {
    window: usize,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn start(
        context: Context,
        redmi: crate::redmi::Watch,
        mic: Client,
        mouse: crate::mouse::Shared,
        monitor_tx: Sender<Command>,
        icons: Icons,
        shared: std::sync::Arc<gamepad::SharedState>,
    ) -> (Option<Self>, Receiver<Event>) {
        let (event_tx, event_rx) = mpsc::channel();
        let (window_tx, window_rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("notification-icon".into())
            .spawn(move || {
                let window = create_window(
                    context, event_tx, monitor_tx, icons, shared, mic, mouse, redmi,
                );
                let _ = window_tx.send(window as usize);
                if window.is_null() {
                    return;
                }
                unsafe {
                    kiyo_watch(1);
                }
                let mut message: MSG = unsafe { zeroed() };
                while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
                    unsafe {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                unsafe {
                    kiyo_watch(0);
                }
            });
        let tray = worker.ok().and_then(|thread| {
            let window = window_rx.recv().ok()?;
            (window != 0).then_some(Self {
                window,
                thread: Some(thread),
            })
        });
        (tray, event_rx)
    }

    pub fn set_icons(&self, icons: Icons) {
        unsafe { PostMessageW(self.window as HWND, SET_ICONS, icons.bits(), 0) };
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe { PostMessageW(self.window as HWND, WM_CLOSE, 0, 0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn show_running_instance() {
    unsafe {
        let window = FindWindowW(CLASS_NAME, null());
        if !window.is_null() {
            PostMessageW(window, SHOW_WINDOW, 0, 0);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Speaker {
    Hator,
    Redmi(u64),
}

struct State {
    mouse: crate::mouse::Shared,
    mic: Client,
    preview_mic: bool,
    owner: HWND,
    audio_poll: std::time::Instant,
    context: Context,
    event_tx: Sender<Event>,
    monitor_tx: Sender<Command>,
    taskbar_created: u32,
    added: bool,
    next_install: std::time::Instant,
    hook: HHOOK,
    rect: Option<RECT>,
    shared: Option<std::sync::Arc<gamepad::SharedState>>,
    watch: Option<crate::battery::Watch>,
    headset: Option<crate::headset::Watch>,
    redmi: Option<crate::redmi::Watch>,
    panel: crate::panel::Panel,
    remainder: i32,
    target: Option<WheelTarget>,
    volume_tx: Sender<(Speaker, Change)>,
    last_redmi: Option<u64>,
    brightness_tx: Sender<u32>,
    brightness_rx: Receiver<u32>,
    volume_rx: Receiver<(Speaker, Option<u32>, bool)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn create_window(
    context: Context,
    event_tx: Sender<Event>,
    monitor_tx: Sender<Command>,
    icons: Icons,
    shared: std::sync::Arc<gamepad::SharedState>,
    mic: Client,
    mouse: crate::mouse::Shared,
    redmi: crate::redmi::Watch,
) -> HWND {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: CLASS_NAME,
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return null_mut();
        }
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        // Never block the low-level mouse hook on Windows audio calls.
        let (volume_tx, volume_rx) = mpsc::channel();
        let (level_tx, level_rx) = mpsc::channel();
        let (brightness_tx, brightness_rx) = mpsc::channel();
        thread::spawn(move || {
            use crate::headset::audio::{State, update};
            while let Ok((speaker, change)) = volume_rx.recv() {
                let result = match speaker {
                    Speaker::Hator => update(false, change),
                    Speaker::Redmi(addr) => crate::headset::audio::redmi(addr, change),
                };
                if let Ok(State::Active { volume, mute, .. }) = result {
                    let preview =
                        (!matches!(change, Change::Read)).then_some((volume * 100.).round() as u32);
                    let _ = level_tx.send((speaker, preview, mute));
                } else {
                    let _ = level_tx.send((speaker, None, false));
                }
            }
        });
        let mut panel = crate::panel::Panel::default();
        panel.icons = icons;
        STATE.with(|cell| {
            *cell.borrow_mut() = Some(State {
                mouse,
                mic,
                preview_mic: false,
                owner: null_mut(),
                audio_poll: std::time::Instant::now(),
                context,
                event_tx,
                monitor_tx,
                taskbar_created,
                added: false,
                next_install: std::time::Instant::now(),
                hook: null_mut(),
                rect: None,
                watch: crate::battery::Watch::start(shared.clone()),
                headset: Some(crate::headset::Watch::new()),
                redmi: Some(redmi),
                shared: Some(shared),
                panel,
                remainder: 0,
                target: None,
                last_redmi: None,
                volume_tx,
                volume_rx: level_rx,
                brightness_tx,
                brightness_rx,
            })
        });
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("my-devices notification icon"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if !window.is_null() {
            // Explorer runs at medium integrity even when our manifest requires elevation.
            ChangeWindowMessageFilterEx(window, CALLBACK, MSGFLT_ALLOW, null_mut());
            if taskbar_created != 0 {
                ChangeWindowMessageFilterEx(window, taskbar_created, MSGFLT_ALLOW, null_mut());
            }
            if WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) == 0 {
                // Remote Desktop Services may still be starting at sign-in.
                SetTimer(window, SESSION_TIMER, 1000, None);
            }
            crate::session::refresh();
            crate::encoder::init(window);
            SetTimer(window, RECT_TIMER, 350, None);
            SetTimer(window, TRANSPORT_TIMER, 2000, None);
            with_state(|state| {
                state.owner = window;
                state.install(window)
            });
        }
        window
    }
}

fn with_state<R>(action: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(action))
}

impl State {
    fn execute(&mut self, action: crate::functions::Action) {
        match action {
            crate::functions::Action::ShowDevices => self.notify(Event::ShowDevices),
            crate::functions::Action::ToggleFifine => {
                self.preview_mic = false;
                let _ = self.mic.tx.send(crate::microphone::Action::Toggle);
            }
        }
    }

    fn update_levels(&self) {
        let mut audio = [None; 2];
        for (speaker, preview, mute) in self.volume_rx.try_iter() {
            let i = match speaker {
                Speaker::Hator => 0,
                Speaker::Redmi(address) if Some(address) == self.last_redmi => 1,
                _ => continue,
            };
            audio[i] = Some((preview.or_else(|| audio[i].and_then(|(v, _)| v)), mute));
        }
        self.panel
            .feedback(audio, self.brightness_rx.try_iter().last());
    }
    fn redmi_change(&self, change: Change) -> bool {
        self.last_redmi
            .is_some_and(|addr| self.volume_tx.send((Speaker::Redmi(addr), change)).is_ok())
    }
    fn notify(&self, event: Event) {
        let _ = self.event_tx.send(event);
        self.context.request_repaint();
    }

    fn report(&self) {
        self.notify(Event::Status {
            visible: self.added,
            wheel: !self.hook.is_null(),
        });
    }

    fn install(&mut self, window: HWND) {
        let icons = self.panel.icons;
        if icons.has(Item::Tray) && !self.added {
            self.next_install = std::time::Instant::now() + std::time::Duration::from_secs(5);
            self.add_icon(window);
        }
        if crate::session::remote() {
            self.panel.remove();
            if !self.hook.is_null() {
                unsafe {
                    UnhookWindowsHookEx(self.hook);
                }
                self.hook = null_mut();
            }
            self.rect = None;
            self.remainder = 0;
            self.target = None;
        } else if self.added || icons.any_panel() {
            if self.hook.is_null() {
                unsafe {
                    self.hook = SetWindowsHookExW(
                        WH_MOUSE_LL,
                        Some(mouse_proc),
                        GetModuleHandleW(null()),
                        0,
                    );
                }
            }
            self.refresh_rect(window);
        }
        self.report();
    }

    fn add_icon(&mut self, window: HWND) {
        let mut data = icon_data(window);
        unsafe {
            let instance = GetModuleHandleW(null());
            data.hIcon = LoadIconW(instance, 1_usize as *const u16);
            if data.hIcon.is_null() {
                data.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
            }
            data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            data.uCallbackMessage = CALLBACK;
            let tip = "my-devices · Колесо меняет яркость на 5%";
            for (target, value) in data.szTip.iter_mut().zip(tip.encode_utf16()) {
                *target = value;
            }
            self.added = Shell_NotifyIconW(NIM_ADD, &data) != 0;
            if self.added {
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
        }
    }

    fn remove(&mut self, window: HWND) {
        unsafe {
            self.panel.remove();
            if !self.hook.is_null() {
                UnhookWindowsHookEx(self.hook);
            }
            if self.added {
                Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
            }
        }
        self.added = false;
        self.hook = null_mut();
        self.rect = None;
        self.remainder = 0;
        self.target = None;
    }

    fn refresh_rect(&mut self, window: HWND) {
        self.panel.refresh(window);
        if !self.added {
            self.rect = None;
            return;
        }
        let identifier = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: window,
            uID: ICON_ID,
            guidItem: unsafe { zeroed() },
        };
        let mut rect: RECT = unsafe { zeroed() };
        let result = unsafe { Shell_NotifyIconGetRect(&identifier, &mut rect) };
        self.rect =
            (result == 0 && rect.left < rect.right && rect.top < rect.bottom).then_some(rect);
    }

    fn wheel(&mut self, point: POINT, delta: i32) -> bool {
        let inside = self.rect.is_some_and(|rect| {
            (rect.left..rect.right).contains(&point.x) && (rect.top..rect.bottom).contains(&point.y)
        });
        let target = if inside {
            Some(WheelTarget::Brightness)
        } else {
            self.panel.wheel_target(point)
        };
        self.route_wheel(target, delta)
    }
    fn route_wheel(&mut self, target: Option<WheelTarget>, delta: i32) -> bool {
        if self.target != target {
            self.remainder = 0;
            self.target = target;
        }
        let Some(target) = target else { return false };
        self.remainder += delta;
        let detents = self.remainder / WHEEL_DELTA as i32;
        self.remainder %= WHEEL_DELTA as i32;
        // Poll at low latency only while the user is turning the wheel.
        if detents != 0 && !self.owner.is_null() {
            unsafe {
                SetTimer(self.owner, FEEDBACK_TIMER, 40, None);
            }
        }
        detents == 0
            || match target {
                WheelTarget::Brightness => self
                    .monitor_tx
                    .send(Command::Step(
                        detents * WHEEL_STEP,
                        Some(self.brightness_tx.clone()),
                    ))
                    .is_ok(),
                WheelTarget::Volume => self
                    .volume_tx
                    .send((Speaker::Hator, Change::Step(detents)))
                    .is_ok(),
                WheelTarget::Redmi => self.redmi_change(Change::Step(detents)),
                WheelTarget::Microphone => {
                    self.preview_mic = true;
                    self.mic.tx.send(Action::Step(detents)).is_ok()
                }
            }
    }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..unsafe { zeroed() }
    }
}

fn sync_session(window: HWND) {
    crate::encoder::update(window);
    with_state(|state| {
        state.install(window);
        state.context.request_repaint();
    });
}

fn repair_remote_window() {
    use windows_sys::Win32::{Graphics::Gdi::*, UI::HiDpi::GetDpiForWindow};
    unsafe {
        let h = FindWindowW(null(), w!("my-devices"));
        let mut pid = 0;
        if h.is_null()
            || GetWindowThreadProcessId(h, &mut pid) == 0
            || pid != std::process::id()
            || IsWindowVisible(h) == 0
            || IsIconic(h) != 0
            || IsZoomed(h) != 0
        {
            return;
        }
        let mut rect: RECT = zeroed();
        let mut m: MONITORINFO = zeroed();
        m.cbSize = size_of::<MONITORINFO>() as u32;
        if GetWindowRect(h, &mut rect) == 0
            || GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m) == 0
        {
            return;
        }
        let r = m.rcWork;
        let dpi = GetDpiForWindow(h).max(96) as i32;
        if let Some([x, y, w, height]) = remote_bounds(
            [rect.left, rect.top, rect.right, rect.bottom],
            [r.left, r.top, r.right, r.bottom],
            dpi,
        ) {
            SetWindowPos(
                h,
                null_mut(),
                x,
                y,
                w,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
    }
}

fn remote_bounds(
    [x, y, right, bottom]: [i32; 4],
    [l, t, r, b]: [i32; 4],
    dpi: i32,
) -> Option<[i32; 4]> {
    let (width, height) = (r - l, b - t);
    if width < 600 * dpi / 96 || height < 490 * dpi / 96 {
        return None;
    }
    if right - x >= 500 * dpi / 96
        && bottom - y >= 360 * dpi / 96
        && right - x <= width + 24
        && bottom - y <= height + 24
        && right > l + 80
        && x < r - 80
        && y >= t - 16
        && y < b - 50
    {
        return None;
    }
    let w = (1120 * dpi / 96).min(width);
    let h = (820 * dpi / 96).min(height);
    Some([l + (width - w) / 2, t + (height - h) / 2, w, h])
}

#[test]
fn restores_collapsed_rdp_window_once() {
    let work = [0, 0, 1920, 1008];
    assert_eq!(
        remote_bounds([103, 0, 118, 37], work, 144),
        Some([120, 0, 1680, 1008])
    );
    assert_eq!(remote_bounds([120, 0, 1800, 1008], work, 144), None);
    assert_eq!(remote_bounds([200, 90, 1170, 910], work, 144), None);
    assert!(remote_bounds([2560, 0, 3400, 750], work, 96).is_some());
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if crate::session::remote()
        && matches!(
            message,
            MIC_TOGGLE | SOUND_TOGGLE | REDMI_TOGGLE | LIGHT_TOGGLE | MOUSE_SYNC
        )
    {
        return 0;
    }
    match message {
        WM_INPUT => {
            if let Some(action) = crate::encoder::input(lparam) {
                with_state(|state| {
                    state.execute(action);
                });
            }
            return unsafe { DefWindowProcW(window, message, wparam, lparam) };
        }
        MOUSE_SYNC => {
            with_state(|state| state.notify(Event::MouseSync));
        }
        MIC_TOGGLE | SOUND_TOGGLE | REDMI_TOGGLE | LIGHT_TOGGLE => {
            with_state(|state| match message {
                LIGHT_TOGGLE => {
                    let _ = state
                        .monitor_tx
                        .send(Command::Toggle(state.brightness_tx.clone()));
                }
                REDMI_TOGGLE => {
                    state.redmi_change(Change::ToggleMute);
                }
                SOUND_TOGGLE => {
                    let _ = state.volume_tx.send((Speaker::Hator, Change::ToggleMute));
                }
                _ => {
                    state.execute(crate::functions::Action::ToggleFifine);
                }
            });
            unsafe {
                SetTimer(window, FEEDBACK_TIMER, 40, None);
            }
        }
        CALLBACK => match (lparam as u32) & 0xFFFF {
            WM_LBUTTONUP | NIN_SELECT | KEY_SELECT => {
                with_state(|state| state.notify(Event::Show));
            }
            WM_CONTEXTMENU | WM_RBUTTONUP => popup(window, false),
            _ => {}
        },
        PANEL_MENU => popup(window, true),
        SET_ICONS => {
            with_state(|state| {
                let icons = Icons::from_bits(wparam);
                if (state.added && !icons.has(Item::Tray)) || !icons.any_icons() {
                    state.remove(window);
                }
                state.panel.icons = icons;
                state.remainder = 0;
                state.target = None;
                state.install(window);
            });
        }
        SHOW_WINDOW => {
            with_state(|state| state.notify(Event::Show));
        }
        WM_TIMER if wparam == TRANSPORT_TIMER => {
            // WTS can announce a handoff before the new console ID is readable.
            if crate::session::local_console() == crate::session::remote() {
                crate::session::refresh();
                sync_session(window);
            }
        }
        WM_TIMER if wparam == SESSION_TIMER => {
            unsafe {
                if WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) != 0 {
                    KillTimer(window, SESSION_TIMER);
                }
            }
            crate::session::refresh();
            sync_session(window);
        }
        WM_TIMER if wparam == FEEDBACK_TIMER => {
            unsafe {
                KillTimer(window, FEEDBACK_TIMER);
            }
            with_state(|state| {
                state
                    .panel
                    .sync_mic(state.mic.status(), std::mem::take(&mut state.preview_mic));
                state.update_levels();
            });
        }
        WM_TIMER if wparam == RECT_TIMER => {
            if crate::session::remote() {
                repair_remote_window();
                with_state(|s| {
                    if !s.added
                        && s.panel.icons.has(Item::Tray)
                        && std::time::Instant::now() >= s.next_install
                    {
                        s.install(window);
                    }
                });
                return 0;
            }
            crate::encoder::update(window);
            with_state(|state| {
                state
                    .panel
                    .update_msi(gamepad::msi_state() == gamepad::MsiState::Active);
                state.panel.update_mouse(state.mouse.power());
                let audio = state.redmi.as_ref().map(|w| w.read()).unwrap_or_default();
                let address = audio.address.filter(|_| state.panel.icons.has(Item::Redmi));
                let redmi_changed = state.last_redmi != address;
                state.last_redmi = address;
                state.panel.update_audio(audio);
                if let Ok(keyboard) = crate::panel::SKYFALL.try_lock() {
                    state.panel.update_keyboard(*keyboard);
                }
                state.panel.sync_mic(state.mic.status(), false);
                state.update_levels();
                if let Some(sample) = state
                    .watch
                    .as_ref()
                    .and_then(|watch| watch.updates.try_iter().last())
                {
                    state.panel.update(sample);
                    state.notify(Event::Battery(sample.battery()));
                }
                let level = state
                    .headset
                    .as_mut()
                    .and_then(crate::headset::Watch::sample);
                let changed = state.panel.update_headset(level);
                if changed
                    || redmi_changed
                    || state.audio_poll.elapsed() >= std::time::Duration::from_secs(2)
                {
                    state.audio_poll = std::time::Instant::now();
                    if state.panel.icons.has(Item::Headset) && level.is_some() {
                        let _ = state.volume_tx.send((Speaker::Hator, Change::Read));
                    }
                    state.redmi_change(Change::Read);
                }
                if changed {
                    state.notify(Event::Headset(level));
                }
                if !state.added
                    && state.panel.icons.has(Item::Tray)
                    && std::time::Instant::now() >= state.next_install
                {
                    state.install(window);
                } else if state.added || state.panel.icons.any_panel() {
                    if let Some(pad) = &state.shared {
                        state.panel.set_phase(pad.status.lock().unwrap().phase);
                    }
                    state.refresh_rect(window);
                }
            });
        }
        // DBT_DEVNODES_CHANGED arrives in bursts while a receiver changes modes.
        WM_DEVICECHANGE if wparam == 7 => unsafe {
            SetTimer(window, DEVICE_TIMER, 350, None);
        },
        WM_TIMER if wparam == DEVICE_TIMER => {
            unsafe {
                KillTimer(window, DEVICE_TIMER);
            }
            with_state(|state| {
                let _ = state.mic.tx.send(Action::Rescan);
                if let Some(watch) = &state.watch {
                    watch.refresh();
                }
                let _ = state.monitor_tx.send(Command::Devices);
            });
        }
        WM_DISPLAYCHANGE => {
            with_state(|state| {
                let _ = state.monitor_tx.send(Command::DisplayChanged);
            });
        }
        WM_WTSSESSION_CHANGE | WM_POWERBROADCAST
            if message == WM_WTSSESSION_CHANGE
                || matches!(
                    wparam as u32,
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_APMSUSPEND
                ) =>
        {
            if message == WM_WTSSESSION_CHANGE {
                crate::session::changed(wparam as u32);
            } else if wparam as u32 != PBT_APMSUSPEND {
                crate::session::refresh();
            }
            sync_session(window);
            with_state(|state| {
                let _ = state.mic.tx.send(Action::StopCheck);
                let _ = state.mic.tx.send(Action::Reconnect);
            });
            return 1;
        }
        WM_DESTROY => {
            crate::encoder::stop(window);
            unsafe {
                WTSUnRegisterSessionNotification(window);
            }
            with_state(|state| state.remove(window));
            unsafe { PostQuitMessage(0) };
        }
        _ => {
            let recreated = with_state(|state| {
                if state.taskbar_created == 0 || state.taskbar_created != message {
                    return false;
                }
                state.remove(window);
                state.install(window);
                state.notify(Event::TaskbarCreated);
                true
            })
            .unwrap_or(false);
            if !recreated {
                return unsafe { DefWindowProcW(window, message, wparam, lparam) };
            }
        }
    }
    0
}

fn popup(window: HWND, panel: bool) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, MENU_SHOW as usize,
            if panel { w!("Открыть") } else { w!("Открыть устройства") });
        if panel {
            AppendMenuW(menu, MF_STRING, MENU_RESTART as usize, w!("Перезапустить"));
        } else if !crate::session::remote() {
            AppendMenuW(menu, MF_STRING, MENU_GAMEPAD, w!("Настройки геймпада"));
            let submenu = CreatePopupMenu();
            if !submenu.is_null() {
                for (i, (label, cmd)) in PAD_COMMANDS.iter().enumerate() {
                    let checked = with_state(|s| {
                        s.shared.as_ref().is_some_and(|pad| match cmd {
                            Shortcut::Pause => {
                                pad.paused.load(std::sync::atomic::Ordering::Relaxed)
                            }
                            Shortcut::Autostart => {
                                pad.autostart.load(std::sync::atomic::Ordering::Relaxed)
                            }
                            _ => false,
                        })
                    })
                    .unwrap_or(false);
                    let wide: Vec<_> = label.encode_utf16().chain([0]).collect();
                    AppendMenuW(
                        submenu,
                        if checked { MF_CHECKED } else { MF_STRING },
                        PAD_BASE + i,
                        wide.as_ptr(),
                    );
                }
                AppendMenuW(menu, MF_POPUP, submenu as usize, w!("Действия геймпада"));
            }
        }
        AppendMenuW(menu, MF_STRING, MENU_EXIT as usize, if panel { w!("Выйти") } else { w!("Выход") });
        let mut point: POINT = zeroed();
        GetCursorPos(&mut point);
        SetForegroundWindow(window);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            window,
            null(),
        );
        DestroyMenu(menu);
        PostMessageW(window, WM_NULL, 0, 0);
        match selected as u32 {
            MENU_SHOW => {
                with_state(|state| state.notify(Event::Show));
            }
            id if id as usize == MENU_GAMEPAD => {
                with_state(|s| s.notify(Event::Gamepad));
            }
            id if id as usize >= PAD_BASE => {
                if let Some((_, cmd)) = PAD_COMMANDS.get(id as usize - PAD_BASE) {
                    with_state(|s| s.notify(Event::Shortcut(*cmd)));
                }
            }
            MENU_RESTART => {
                with_state(|state| state.notify(Event::Restart));
            }
            MENU_EXIT => {
                with_state(|state| state.notify(Event::Exit));
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam == WM_MOUSEWHEEL as usize {
        let event = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let delta = ((event.mouseData >> 16) as i16) as i32;
        let handled = with_state(|state| state.wheel(event.pt, delta)).unwrap_or(false);
        if handled {
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_accumulates_only_over_the_icon() {
        let (volume_tx, volume) = mpsc::channel();
        let (brightness_tx, brightness_rx) = mpsc::channel();
        let (event_tx, _) = mpsc::channel();
        let (monitor_tx, commands) = mpsc::channel();
        let (tx, mic_rx) = mpsc::channel();
        let mut state = State {
            mouse: Default::default(),
            mic: Client::new(tx),
            preview_mic: false,
            owner: null_mut(),
            audio_poll: std::time::Instant::now(),
            watch: None,
            headset: None,
            redmi: None,
            shared: None,
            context: Context::default(),
            event_tx,
            monitor_tx,
            taskbar_created: 0,
            added: true,
            next_install: std::time::Instant::now(),
            hook: null_mut(),
            rect: Some(RECT {
                left: 20,
                right: 40,
                top: 70,
                bottom: 90,
            }),
            panel: Default::default(),
            remainder: 0,
            target: None,
            last_redmi: None,
            volume_tx,
            volume_rx: mpsc::channel().1,
            brightness_tx,
            brightness_rx,
        };
        let icon = POINT { x: 30, y: 80 };
        let outside = POINT { x: 40, y: 80 };
        assert!(state.route_wheel(Some(WheelTarget::Microphone), -240));
        assert_eq!(mic_rx.try_recv().unwrap().1, Action::Step(-2));
        assert!(volume.try_recv().is_err());
        assert!(commands.try_recv().is_err());
        assert!(state.wheel(icon, 60));
        assert!(state.route_wheel(Some(WheelTarget::Volume), 60));
        assert!(volume.try_recv().is_err());
        assert!(state.route_wheel(Some(WheelTarget::Volume), 180));
        assert!(matches!(
            volume.try_recv(),
            Ok((Speaker::Hator, Change::Step(2)))
        ));
        assert!(commands.try_recv().is_err());

        assert!(state.wheel(icon, 60));
        assert!(!state.wheel(outside, 120));
        assert!(state.wheel(icon, 60));
        assert!(commands.try_recv().is_err());
        assert!(state.wheel(icon, 60));
        assert!(matches!(commands.try_recv(), Ok(Command::Step(5, Some(_)))));
        state.last_redmi = Some(42);
        assert!(state.route_wheel(Some(WheelTarget::Redmi), -240));
        assert!(matches!(
            volume.try_recv(),
            Ok((Speaker::Redmi(42), Change::Step(-2)))
        ));
        state.last_redmi = None;
        assert!(!state.route_wheel(Some(WheelTarget::Redmi), 120));
        assert!(volume.try_recv().is_err());
        assert!(state.wheel(icon, -240));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::Step(-10, Some(_)))
        ));
    }
}
