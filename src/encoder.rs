//! Single Raw Input listener for the Skyfall encoder and My Devices assignments.
use crate::functions::Action;
use std::{
    fs,
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::*,
    UI::Input::{KeyboardAndMouse::*, *},
};
static ENABLED: AtomicBool = AtomicBool::new(false);
static BOUND: AtomicBool = AtomicBool::new(false);
pub fn dir() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("my-devices/Skyfall")
}
pub fn save(path: &Path, data: &serde_json::Value) -> Result<(), &'static str> {
    let tmp = path.with_extension("json.tmp");
    fs::create_dir_all(dir())
        .and_then(|_| fs::write(&tmp, serde_json::to_vec_pretty(data).unwrap()))
        .and_then(|_| fs::rename(tmp, path))
        .map_err(|_| "Не удалось сохранить настройки энкодера.")
}
pub fn enable(on: bool) -> Result<(), &'static str> {
    save(&dir().join("encoder-enabled.json"), &on.into())?;
    ENABLED.store(on, Ordering::Release);
    Ok(())
}
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}
static MIC: AtomicBool = AtomicBool::new(false);
static SHOW: AtomicBool = AtomicBool::new(false);
impl Action {
    fn config(self) -> (&'static str, &'static AtomicBool) {
        match self {
            Self::ToggleFifine => ("fifine-action.json", &MIC),
            Self::ShowDevices => ("show-devices.json", &SHOW),
        }
    }
    pub fn enabled(self) -> bool {
        self.config().1.load(Ordering::Acquire)
    }
    pub fn enable(self, on: bool) -> Result<(), &'static str> {
        let (file, flag) = self.config();
        save(&dir().join(file), &on.into())?;
        flag.store(on, Ordering::Release);
        Ok(())
    }
    pub fn f_number(self) -> u8 {
        match self {
            Self::ToggleFifine => 21,
            Self::ShowDevices => 13,
        }
    }
    pub fn binding(self) -> [u8; 4] {
        [0, 0, 91 + self.f_number(), 0]
    }
    // Probe only. Keep the device filter and do not consume other keyboards.
    pub fn check_key(self) -> Result<(), &'static str> {
        let id = 0x4900 + self.f_number() as i32;
        unsafe {
            if RegisterHotKey(
                null_mut(),
                id,
                MOD_NOREPEAT,
                (VK_F1 + self.f_number() as u16 - 1) as u32,
            ) == 0
            {
                return Err(match self {
                    Self::ToggleFifine => "F21 занята другой программой.",
                    Self::ShowDevices => "F13 занята другой программой.",
                });
            }
            UnregisterHotKey(null_mut(), id);
        }
        Ok(())
    }
}
pub fn mic_enabled() -> bool {
    Action::ToggleFifine.enabled()
}
pub fn enable_mic(on: bool) -> Result<(), &'static str> {
    Action::ToggleFifine.enable(on)
}
pub fn check_mic_key() -> Result<(), &'static str> {
    Action::ToggleFifine.check_key()
}
fn reserve(h: HWND) -> Result<(), &'static str> {
    for k in 0..3 {
        if unsafe { RegisterHotKey(h, 0x4910 + k, MOD_NOREPEAT, VK_F18 as u32 + k as u32) } == 0 {
            for i in 0..k {
                unsafe { UnregisterHotKey(h, 0x4910 + i) };
            }
            return Err("F18–F20 заняты другой программой.");
        }
    }
    Ok(())
}
fn release(h: HWND) {
    for k in 0..3 {
        unsafe { UnregisterHotKey(h, 0x4910 + k) };
    }
}
pub fn check_hotkeys() -> Result<(), &'static str> {
    if !BOUND.load(Ordering::Acquire) {
        reserve(null_mut())?;
        release(null_mut());
    }
    Ok(())
}

use std::{
    cell::RefCell,
    sync::{Mutex, mpsc},
};
static ZOOM: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<Option<(std::time::Instant, String)>> = Mutex::new(None);
fn report(text: impl Into<String>) {
    if let Ok(mut value) = STATUS.lock() {
        *value = Some((std::time::Instant::now(), text.into()));
    }
}
thread_local! {static STATE:RefCell<Listener>=RefCell::new(Listener::default());}
#[derive(Default)]
struct Listener {
    requested: (bool, bool, bool),
    show_down: Option<usize>,
    show_ready: bool,
    listening: bool,
    mic_down: Option<usize>,
    mic_ready: bool,
    old: Option<RAWINPUTDEVICE>,
    volume: Option<mpsc::Sender<(usize, i32)>>,
}
pub fn status() -> String {
    if let Ok(value) = STATUS.lock()
        && let Some((when, text)) = &*value
        && when.elapsed().as_secs() < 4
    {
        return text.clone();
    }
    if !BOUND.load(Ordering::Acquire) {
        "Энкодер · проверь F18–F20"
    } else if ZOOM.load(Ordering::Acquire) {
        "Энкодер · Масштаб"
    } else {
        "Энкодер · Discord"
    }
    .to_owned()
}
fn device(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        r"\\?\hid#vid_379a&pid_1807&mi_",
        r"\\?\hid#vid_379a&pid_1813&mi_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}
fn from_skyfall(h: HANDLE) -> bool {
    let mut name = [0u16; 512];
    let mut size = name.len() as u32;
    let n =
        unsafe { GetRawInputDeviceInfoW(h, RIDI_DEVICENAME, name.as_mut_ptr().cast(), &mut size) };
    n < 512 && device(&String::from_utf16_lossy(&name[..n as usize]))
}
fn register(d: &RAWINPUTDEVICE) -> bool {
    unsafe { RegisterRawInputDevices(d, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}
impl Listener {
    fn start(&mut self, h: HWND) -> Result<(), &'static str> {
        let err = "Энкодер · ошибка Raw Input";
        let encoder = enabled() && reserve(h).is_ok();
        self.mic_ready = mic_enabled() && check_mic_key().is_ok();
        self.show_ready = Action::ShowDevices.enabled() && Action::ShowDevices.check_key().is_ok();
        if !encoder && !self.mic_ready && !self.show_ready {
            return Err("Skyfall · конфликт горячих клавиш.");
        }
        let mut devices: [RAWINPUTDEVICE; 32] = unsafe { std::mem::zeroed() };
        let mut len = devices.len() as u32;
        let n = unsafe {
            GetRegisteredRawInputDevices(
                devices.as_mut_ptr(),
                &mut len,
                size_of::<RAWINPUTDEVICE>() as u32,
            )
        } as usize;
        if n > devices.len() {
            if encoder {
                release(h);
            }
            return Err(err);
        }
        self.old = devices[..n]
            .iter()
            .find(|d| d.usUsagePage == 1 && d.usUsage == 6)
            .copied();
        if !register(&RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 6,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: h,
        }) {
            if encoder {
                release(h);
            }
            return Err(err);
        }
        self.listening = true;
        if !encoder {
            return Ok(());
        }
        let (tx, rx) = mpsc::channel();
        self.volume = Some(tx);

        std::thread::spawn(move || {
            let mut mixer = crate::functions::Mixer::default();
            while let Ok((epoch, step)) = rx.recv() {
                if !valid(epoch) {
                    continue;
                }
                let msg = mixer.turn(step);
                if valid(epoch) && !ZOOM.load(Ordering::Acquire) {
                    report(msg);
                }
            }
        });
        BOUND.store(true, Ordering::Release);
        Ok(())
    }
    fn stop(&mut self, h: HWND) {
        if BOUND.swap(false, Ordering::AcqRel) {
            release(h);
        }
        self.mic_ready = false;
        self.mic_down = None;
        self.show_down = None;
        self.show_ready = false;
        if std::mem::take(&mut self.listening) {
            register(&self.old.take().unwrap_or(RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 6,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: null_mut(),
            }));
        }
        self.volume = None;
    }
    fn input(&mut self, l: LPARAM) -> Option<Action> {
        if !self.listening {
            return None;
        }
        let mut input: RAWINPUT = unsafe { std::mem::zeroed() };
        let mut len = size_of::<RAWINPUT>() as u32;
        let n = unsafe {
            GetRawInputData(
                l as _,
                RID_INPUT,
                (&raw mut input).cast(),
                &mut len,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if n == u32::MAX || input.header.dwType != RIM_TYPEKEYBOARD {
            return None;
        }
        let key = unsafe { input.data.keyboard };
        if key.VKey != VK_F13 && !(VK_F18..=VK_F21).contains(&key.VKey) {
            return None;
        }
        let dev = input.header.hDevice;
        if dev.is_null() || !from_skyfall(dev) {
            return None;
        }
        let epoch = crate::session::generation();
        let assignment = match key.VKey {
            VK_F13 => Some((Action::ShowDevices, self.show_ready, &mut self.show_down)),
            VK_F21 => Some((Action::ToggleFifine, self.mic_ready, &mut self.mic_down)),
            _ => None,
        };
        if let Some((action, ready, down)) = assignment {
            if !ready || !action.enabled() {
                return None;
            }
            return action_press(action, down, dev as usize, key.Flags)
                .filter(|_| !crate::session::locked(epoch));
        }
        let i = (key.VKey - VK_F18) as usize;
        if !valid(epoch) || !trigger(key.Flags) {
            return None;
        }
        if i == 1 {
            let next = !ZOOM.load(Ordering::Acquire);
            if save(&dir().join("encoder-zoom.json"), &next.into()).is_err() {
                report("Не удалось сохранить режим");
                return None;
            }
            ZOOM.store(next, Ordering::Release);
            report(if next {
                "Энкодер · Масштаб"
            } else {
                "Энкодер · Discord"
            });
        } else if ZOOM.load(Ordering::Acquire) {
            if let Err(msg) = crate::functions::zoom(i == 2) {
                report(msg)
            }
        } else if let Some(tx) = &self.volume {
            let _ = tx.send((epoch, if i == 2 { 1 } else { -1 }));
        }
        None
    }
}
fn action_press(
    action: Action,
    held: &mut Option<usize>,
    dev: usize,
    flags: u16,
) -> Option<Action> {
    if flags & 1 != 0 {
        if *held == Some(dev) {
            *held = None;
        }
        return None;
    }
    (held.replace(dev) != Some(dev)).then_some(action)
}
fn valid(epoch: usize) -> bool {
    enabled()
        && BOUND.load(Ordering::Acquire)
        && crate::session::generation() == epoch
        && !crate::session::locked(epoch)
}
// RegisterHotKey consumes the make packet. Each detent still provides a
// device-tagged break. Never dispatch WM_HOTKEY or repeated make packets.
fn trigger(flags: u16) -> bool {
    flags & 1 != 0
}
fn read(name: &str) -> bool {
    fs::read(dir().join(name))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(false)
}
pub fn init(h: HWND) {
    for action in crate::functions::CATALOG {
        let (file, flag) = action.config();
        flag.store(read(file), Ordering::Release);
    }
    ZOOM.store(read("encoder-zoom.json"), Ordering::Release);
    ENABLED.store(read("encoder-enabled.json"), Ordering::Release);
    update(h)
}
pub fn update(h: HWND) {
    STATE.with_borrow_mut(|s| {
        let requested = if crate::session::remote() {
            (false, false, false)
        } else {
            (enabled(), mic_enabled(), Action::ShowDevices.enabled())
        };
        if s.requested == requested {
            return;
        }
        s.stop(h);
        s.requested = requested;
        if requested.0 || requested.1 || requested.2 {
            if let Err(msg) = s.start(h) {
                report(msg);
            }
        }
    })
}
pub fn input(l: LPARAM) -> Option<Action> {
    STATE.with_borrow_mut(|s| s.input(l))
}
pub fn stop(h: HWND) {
    STATE.with_borrow_mut(|s| s.stop(h))
}
#[test]
fn filters_devices_and_repeats() {
    assert!(device(r"\\?\HID#VID_379A&PID_1807&MI_00#test"));
    assert!(!device(r"\\?\HID#VID_379A&PID_6300&MI_00#test"));
    assert_eq!([0, 0, 0, 1].into_iter().filter(|f| trigger(*f)).count(), 1);
    assert_eq!([1; 100].into_iter().filter(|f| trigger(*f)).count(), 100);
}

#[test]
fn assignments_ignore_typematic_and_release() {
    assert_eq!(Action::ShowDevices.binding(), [0, 0, 104, 0]);
    assert_eq!(Action::ToggleFifine.binding(), [0, 0, 112, 0]);
    for &action in crate::functions::CATALOG {
        let mut held = None;
        for _ in 0..10 {
            assert_eq!(action_press(action, &mut held, 5, 0), Some(action));
            assert_eq!(action_press(action, &mut held, 5, 0), None);
            assert_eq!(action_press(action, &mut held, 5, 1), None);
        }
    }
}
