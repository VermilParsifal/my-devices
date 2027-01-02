pub mod presets;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::Context;
use windows_sys::Win32::Devices::Display::{
    DestroyPhysicalMonitor, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
    SetVCPFeature,
};
use windows_sys::Win32::Foundation::{BOOL, GetLastError, HANDLE, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

use crate::devices::{self, Presence};

pub const WHEEL_STEP: i32 = 5;
const BRIGHTNESS: u8 = 0x10;
const DISPLAY_COUNT: usize = 4;
const MODEL_NAMES: [&str; DISPLAY_COUNT] = ["DEL40F3", "LHCFFFF", "DEL40F3", "HRE0030"];
pub const DISPLAY_NAMES: [&str; DISPLAY_COUNT] =
    ["Dell P2317H", "2E Gaming G3024B", "Dell P2317H", "Haier TV"];
pub const DISPLAY_LABELS: [&str; DISPLAY_COUNT] =
    ["Dell 1", "Ультраширокий", "Dell 2", "Телевизор"];

#[derive(Clone, Copy, Default)]
pub struct Display {
    pub connected: bool,
    pub brightness: Option<u32>,
    pub error: Option<u32>,
}

#[derive(Default)]
pub struct Snapshot {
    pub displays: [Display; DISPLAY_COUNT],
    pub layout: Vec<Placement>,
    pub devices: Vec<Presence>,
}

#[derive(Clone)]
pub struct Placement {
    pub slot: Option<usize>,
    pub source: String,
    pub bounds: [i32; 4],
    pub primary: bool,
}

pub enum Command {
    Devices,
    Refresh,
    DisplayChanged,
    Set { slot: usize, percent: u32 },
    Step(i32, Option<Sender<u32>>),
    Toggle(Sender<u32>),
}

pub fn start(context: Context) -> (Sender<Command>, Receiver<Snapshot>) {
    let (command_tx, command_rx) = mpsc::channel();
    let (update_tx, update_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("display-controls".into())
        .spawn(move || run(&context, &command_rx, &update_tx))
        .expect("start the display worker");
    let _ = command_tx.send(Command::Refresh);
    (command_tx, update_rx)
}

// The tray reads the monitor worker's last snapshot without another DDC request.
static PANEL_LEVEL: AtomicU32 = AtomicU32::new(50);
pub fn panel_level() -> u32 {
    PANEL_LEVEL.load(Ordering::Relaxed)
}

// DDC can become ready several seconds after Windows publishes a new desktop.
// Retry reads only. Never replay slider, toggle or wheel commands after a reset.
const RETRY_SECS: [u64; 3] = [2, 5, 10];

fn incomplete(screens: &[Screen; DISPLAY_COUNT]) -> bool {
    screens[..3]
        .iter()
        .any(|s| s.connected && s.physical.is_none())
        || !screens.iter().any(|s| s.connected)
}

#[test]
fn ddc_retries_during_reset_but_not_for_a_tv_without_brightness() {
    let mut screens: [Screen; DISPLAY_COUNT] = Default::default();
    assert!(incomplete(&screens));
    screens[3].connected = true;
    assert!(!incomplete(&screens));
    screens[0].connected = true;
    assert!(incomplete(&screens));
}

fn run(context: &Context, commands: &Receiver<Command>, updates: &Sender<Snapshot>) {
    let mut displays = [(); DISPLAY_COUNT].map(|()| Screen::default());
    let mut layout = Vec::new();
    let mut presence = Vec::new();
    let mut last_scan = Instant::now();
    let mut retry_at: Option<Instant> = None;
    let mut retry = 0;
    loop {
        let first = if let Some(at) = retry_at {
            match commands.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(command) => command,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    retry += 1;
                    Command::Refresh
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else if let Ok(command) = commands.recv() {
            command
        } else {
            break;
        };
        let mut batch = vec![first];
        let deadline = Instant::now() + Duration::from_millis(45);
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            match commands.recv_timeout(remaining) {
                Ok(command) => batch.push(command),
                Err(_) => break,
            }
        }

        let changed = batch.iter().any(|c| matches!(c, Command::DisplayChanged));
        let refresh = changed || layout.len() != active_count()
            || batch
                .iter()
                .any(|command| matches!(command, Command::Refresh));
        let wheel_on_old_snapshot = last_scan.elapsed() >= Duration::from_secs(20)
            && batch
                .iter()
                .any(|command| matches!(command, Command::Step(..) | Command::Toggle(_)));
        if changed || retry_at.is_none() {
            retry = 0;
        }
        if refresh || wheel_on_old_snapshot {
            (displays, layout) = discover();
            presence = devices::scan();
            last_scan = Instant::now();
        } else if batch.iter().any(|c| matches!(c, Command::Devices)) {
            presence = devices::scan();
        }
        let mut desired = displays.each_ref().map(Screen::percent);
        let mut feedback = None;
        for command in batch {
            match command {
                Command::Set { slot, percent } => {
                    if let Some(value @ Some(_)) = desired.get_mut(slot) {
                        *value = Some(percent.min(100));
                    }
                }
                Command::Step(delta, reply) => {
                    feedback = reply.or(feedback);
                    for percent in desired.iter_mut().flatten() {
                        *percent = (*percent as i32).saturating_add(delta).clamp(0, 100) as u32;
                    }
                }
                Command::Toggle(reply) => {
                    feedback = Some(reply);
                    let primary = layout.iter().find(|p| p.primary).and_then(|p| p.slot);
                    toggle_brightness(&mut desired, primary);
                }
                Command::Refresh | Command::DisplayChanged | Command::Devices => {}
            }
        }
        for (display, value) in displays.iter_mut().zip(desired) {
            if let Some(percent) = value {
                display.set(percent);
            }
        }
        if refresh || wheel_on_old_snapshot {
            retry_at = RETRY_SECS
                .get(retry)
                .filter(|_| changed || incomplete(&displays))
                .map(|&s| Instant::now() + Duration::from_secs(s));
        }
        let update = Snapshot {
            displays: displays.each_ref().map(Screen::snapshot),
            layout: layout.clone(),
            devices: presence.clone(),
        };
        if let Some(value) = update.panel_brightness() {
            PANEL_LEVEL.store(value, Ordering::Relaxed);
            if let Some(tx) = feedback {
                let _ = tx.send(value);
            }
        }
        if updates.send(update).is_err() {
            break;
        }
        context.request_repaint();
    }
}

fn toggle_brightness(levels: &mut [Option<u32>; DISPLAY_COUNT], primary: Option<usize>) {
    let monitors = &mut levels[..3];
    let reference = primary
        .and_then(|i| monitors.get(i))
        .copied()
        .flatten()
        .or_else(|| monitors.iter().flatten().next().copied());
    if let Some(current) = reference {
        for level in monitors.iter_mut().flatten() {
            *level = if current >= 50 { 0 } else { 100 };
        }
    }
}

#[test]
fn toggle_syncs_monitors_and_leaves_tv_alone() {
    let mut levels = [Some(5), Some(50), None, Some(74)];
    toggle_brightness(&mut levels, Some(1));
    assert_eq!(levels, [Some(0), Some(0), None, Some(74)]);
    toggle_brightness(&mut levels, Some(3));
    assert_eq!(levels, [Some(100), Some(100), None, Some(74)]);
    toggle_brightness(&mut levels, None);
    assert_eq!(levels, [Some(0), Some(0), None, Some(74)]);
}
impl Snapshot {
    fn panel_brightness(&self) -> Option<u32> {
        let primary = self.layout.iter().find(|p| p.primary).and_then(|p| p.slot);
        let available = |d: &Display| d.brightness.filter(|_| d.error.is_none());
        primary
            .and_then(|i| self.displays[..3].get(i))
            .and_then(available)
            .or_else(|| self.displays[..3].iter().find_map(available))
    }
}

struct Physical(HANDLE);

impl Drop for Physical {
    fn drop(&mut self) {
        unsafe { DestroyPhysicalMonitor(self.0) };
    }
}

#[derive(Default)]
struct Screen {
    connected: bool,
    physical: Option<Physical>,
    raw: u32,
    maximum: u32,
    error: Option<u32>,
}

impl Screen {
    fn read(&mut self, logical: HMONITOR) {
        let mut count = 0;
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(logical, &mut count) } == 0
            || count != 1
        {
            return;
        }
        let mut physical: PHYSICAL_MONITOR = unsafe { zeroed() };
        if unsafe { GetPhysicalMonitorsFromHMONITOR(logical, 1, &mut physical) } == 0 {
            return;
        }
        let physical = Physical(physical.hPhysicalMonitor);
        let ok = unsafe {
            GetVCPFeatureAndVCPFeatureReply(
                physical.0,
                BRIGHTNESS,
                null_mut(),
                &mut self.raw,
                &mut self.maximum,
            )
        } != 0;
        if ok && self.maximum != 0 {
            self.physical = Some(physical);
        } else {
            self.error = Some(unsafe { GetLastError() });
        }
    }

    fn percent(&self) -> Option<u32> {
        self.physical.as_ref().map(|_| {
            ((self.raw as u64 * 100 + self.maximum as u64 / 2) / self.maximum as u64).min(100)
                as u32
        })
    }

    fn set(&mut self, percent: u32) {
        let Some(physical) = &self.physical else {
            return;
        };
        let new_value = ((percent as u64 * self.maximum as u64 + 50) / 100) as u32;
        if self.raw == new_value || self.percent() == Some(percent) {
            return;
        }
        if unsafe { SetVCPFeature(physical.0, BRIGHTNESS, new_value) } != 0 {
            self.raw = new_value;
            self.error = None;
        } else {
            self.error = Some(unsafe { GetLastError() });
        }
    }

    fn snapshot(&self) -> Display {
        Display {
            connected: self.connected,
            brightness: self.percent(),
            error: self.error,
        }
    }
}

struct DisplayPath {
    handle: HMONITOR,
    id: String,
    placement: Placement,
}

pub(crate) fn active_count() -> usize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS};
    unsafe { GetSystemMetrics(SM_CMONITORS).max(0) as usize }
}

fn display_paths() -> Vec<DisplayPath> {
    let mut paths = Vec::<DisplayPath>::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(enumerate),
            (&mut paths as *mut Vec<DisplayPath>) as LPARAM,
        );
    }
    paths
}

// Cursor actions need current geometry only, without DDC or brightness reads.
pub(crate) fn cursor_layout() -> Vec<([i32; 4], bool, bool)> {
    display_paths()
        .into_iter()
        .map(|p| {
            let tv = p.id.split('\\').nth(1) == Some(MODEL_NAMES[3]);
            (p.placement.bounds, p.placement.primary, tv)
        })
        .collect()
}

fn discover() -> ([Screen; DISPLAY_COUNT], Vec<Placement>) {
    let mut paths = display_paths();
    paths.sort_by(|a, b| a.id.cmp(&b.id));
    let mut screens = [(); DISPLAY_COUNT].map(|()| Screen::default());
    for path in &mut paths {
        let model = path.id.split('\\').nth(1);
        if let Some(slot) = MODEL_NAMES
            .iter()
            .zip(&screens)
            .position(|(expected, screen)| !screen.connected && model == Some(*expected))
        {
            path.placement.slot = Some(slot);
            let display = &mut screens[slot];
            display.connected = true;
            if MODEL_NAMES[slot] != "HRE0030" {
                display.read(path.handle);
            }
        }
    }
    (
        screens,
        paths.into_iter().map(|path| path.placement).collect(),
    )
}

unsafe extern "system" fn enumerate(handle: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let paths = unsafe { &mut *(data as *mut Vec<DisplayPath>) };
    let mut monitor_info: MONITORINFOEXW = unsafe { zeroed() };
    monitor_info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(handle, &mut monitor_info.monitorInfo) } != 0 {
        let info = monitor_info.monitorInfo;
        let rect = info.rcMonitor;
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return 1;
        }
        let mut device: DISPLAY_DEVICEW = unsafe { zeroed() };
        device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        unsafe { EnumDisplayDevicesW(monitor_info.szDevice.as_ptr(), 0, &mut device, 0) };
        paths.push(DisplayPath {
            handle,
            id: devices::from_wide(&device.DeviceID),
            placement: Placement {
                slot: None,
                source: devices::from_wide(&monitor_info.szDevice),
                bounds: [rect.left, rect.top, rect.right, rect.bottom],
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
            },
        });
    }
    1
}

#[test]
fn feedback_uses_primary_then_first_available_monitor() {
    let mut s = Snapshot::default();
    s.layout.push(Placement {
        slot: Some(1),
        source: String::new(),
        bounds: [0; 4],
        primary: true,
    });
    s.displays[0].brightness = Some(35);
    s.displays[1].brightness = Some(60);
    s.displays[3].brightness = Some(80);
    assert_eq!(s.panel_brightness(), Some(60));
    s.displays[1].error = Some(1);
    assert_eq!(s.panel_brightness(), Some(35));
    s.displays[0].brightness = None;
    assert_eq!(s.panel_brightness(), None);
}

#[test]
#[ignore = "reads the current desktop, DDC brightness and device presence without writing"]
fn live_discovery() {
    let (screens, layout) = discover();
    assert_eq!(active_count(), layout.len());
    for p in &layout {
        println!(
            "{} {:?} primary={} {:?}",
            p.source,
            p.bounds,
            p.primary,
            p.slot
                .map(|i| (DISPLAY_NAMES[i], screens[i].percent(), screens[i].error))
        );
    }
    for (device, presence) in devices::DEVICES.iter().zip(devices::scan()) {
        println!("{} {presence:?}", device.name);
    }
    assert!(!incomplete(&screens));
}
