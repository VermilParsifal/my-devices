use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetHidGuid, HidD_GetPreparsedData,
    HidP_GetCaps, HIDD_ATTRIBUTES, HIDP_CAPS, PHIDP_PREPARSED_DATA,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, HWND,
    INVALID_HANDLE_VALUE, LPARAM, LRESULT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, RegisterRawInputDevices,
    HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RIDEV_DEVNOTIFY,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RIDI_DEVICEINFO, RIDI_DEVICENAME, RID_DEVICE_INFO, RID_INPUT,
    RIM_TYPEHID,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowLongPtrW,
    PostMessageW, RegisterClassW, SetWindowLongPtrW, TranslateMessage, GIDC_ARRIVAL, GIDC_REMOVAL,
    GWLP_USERDATA, HWND_MESSAGE, MSG, WM_APP, WM_INPUT, WM_INPUT_DEVICE_CHANGE, WNDCLASSW,
};

pub const VENDOR_ID: u16 = 0x2DC8;
pub const PRODUCT_ID_DINPUT: u16 = 0x6012;

const WM_REREGISTER_RAW_INPUT: u32 = WM_APP + 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputSource {
    RawInput,
    ReadFile,
}

impl InputSource {
    pub fn as_str(self) -> &'static str {
        match self {
            InputSource::RawInput => "RawInput",
            InputSource::ReadFile => "ReadFile",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct RawState {
    pub hat: u8,
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub lt: u8,
    pub rt: u8,
    pub a: bool,
    pub b: bool,
    pub x: bool,
    pub y: bool,
    pub lb: bool,
    pub rb: bool,
    pub back: bool,
    pub start: bool,
    pub guide: bool,
    pub l3: bool,
    pub r3: bool,
    pub l4: bool,
    pub r4: bool,
    pub pl: bool,
    pub pr: bool,
    pub battery_pct: Option<u8>,
    pub charging: bool,
    pub imu: Option<[i16; 6]>,
}

pub fn decode_report(data: &[u8]) -> Option<RawState> {
    if data.len() < 10 {
        return None;
    }
    if !matches!(data[0], 0x01 | 0x03 | 0x04) {
        return None;
    }
    let b8 = data[8];
    let b9 = data[9];
    let b10 = if data.len() > 10 { data[10] } else { 0 };

    let (battery_pct, charging) = if data.len() >= 15 {
        let pct = data[14] & 0x7F;
        let chg = (data[14] >> 7) != 0;
        (Some(pct.min(100)), chg)
    } else {
        (None, false)
    };

    let imu = if data.len() >= 27 {
        Some([
            i16::from_le_bytes([data[15], data[16]]),
            i16::from_le_bytes([data[17], data[18]]),
            i16::from_le_bytes([data[19], data[20]]),
            i16::from_le_bytes([data[21], data[22]]),
            i16::from_le_bytes([data[23], data[24]]),
            i16::from_le_bytes([data[25], data[26]]),
        ])
    } else {
        None
    };

    Some(RawState {
        hat: data[1],
        lx: data[2],
        ly: data[3],
        rx: data[4],
        ry: data[5],
        rt: data[6],
        lt: data[7],
        a: (b8 & 0x01) != 0,
        b: (b8 & 0x02) != 0,
        pr: (b8 & 0x04) != 0,
        x: (b8 & 0x08) != 0,
        y: (b8 & 0x10) != 0,
        pl: (b8 & 0x20) != 0,
        lb: (b8 & 0x40) != 0,
        rb: (b8 & 0x80) != 0,
        back: (b9 & 0x04) != 0,
        start: (b9 & 0x08) != 0,
        guide: (b9 & 0x10) != 0,
        l3: (b9 & 0x20) != 0,
        r3: (b9 & 0x40) != 0,
        l4: (b10 & 0x01) != 0,
        r4: (b10 & 0x02) != 0,
        battery_pct,
        charging,
        imu,
    })
}

#[derive(Clone)]
pub struct HidDeviceInfo {
    pub path: Vec<u16>,
    pub in_len: usize,
    pub out_len: usize,
}

/// Converts a Windows HID interface path like `\\?\hid#vid_2dc8&pid_6012#9&235896b&0&0000#{guid}`
/// into a PnP device instance ID like `HID\VID_2DC8&PID_6012\9&235896B&0&0000`.
pub fn device_path_to_instance_id(path: &[u16]) -> Option<String> {
    let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    let s = String::from_utf16_lossy(&path[..end]);
    let trimmed = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut parts = trimmed.split('#');
    let bus = parts.next()?;
    let hw = parts.next()?;
    let inst = parts.next()?;
    if bus.is_empty() || hw.is_empty() || inst.is_empty() {
        return None;
    }
    Some(format!("{bus}\\{hw}\\{inst}").to_ascii_uppercase())
}

/// Lists PnP instance IDs of all currently present 8BitDo Ultimate 2 D-Input (2DC8:6012) HID devices.
pub fn find_all_ultimate2_instance_ids() -> Vec<String> {
    unsafe {
        let mut hid_guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut hid_guid);

        let dev_info = SetupDiGetClassDevsW(
            &hid_guid,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if dev_info == INVALID_HANDLE_VALUE as isize {
            return Vec::new();
        }

        let mut ids = Vec::new();
        let mut idx = 0u32;
        let mut iface: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
        iface.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
        let needle = format!("vid_{VENDOR_ID:04x}&pid_{PRODUCT_ID_DINPUT:04x}");

        while SetupDiEnumDeviceInterfaces(dev_info, null(), &hid_guid, idx, &mut iface) != 0 {
            idx += 1;
            let mut req_bytes = 0u32;
            SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &iface,
                null_mut(),
                0,
                &mut req_bytes,
                null_mut(),
            );
            if req_bytes < 8 {
                continue;
            }
            let mut buf = vec![0u8; req_bytes as usize];
            let cb_size: u32 = if size_of::<*const c_void>() == 8 {
                8
            } else {
                6
            };
            buf[0..4].copy_from_slice(&cb_size.to_le_bytes());

            if SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &iface,
                buf.as_mut_ptr() as *mut _,
                req_bytes,
                null_mut(),
                null_mut(),
            ) == 0
            {
                continue;
            }

            let wide_ptr = buf.as_ptr().add(4) as *const u16;
            let max_u16 = (buf.len() - 4) / 2;
            let slice = std::slice::from_raw_parts(wide_ptr, max_u16);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(max_u16);
            let lower = String::from_utf16_lossy(&slice[..len]).to_ascii_lowercase();
            if lower.contains(&needle) {
                if let Some(id) = device_path_to_instance_id(&slice[..len]) {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }

        SetupDiDestroyDeviceInfoList(dev_info);
        ids
    }
}

pub fn find_ultimate2_dinput() -> Option<HidDeviceInfo> {
    find_interface(PRODUCT_ID_DINPUT)
}

pub fn find_config_interface() -> Option<HidDeviceInfo> {
    find_interface(0x310b)
}

fn find_interface(pid: u16) -> Option<HidDeviceInfo> {
    unsafe {
        let mut hid_guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut hid_guid);

        let dev_info = SetupDiGetClassDevsW(
            &hid_guid,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if dev_info == INVALID_HANDLE_VALUE as isize {
            return None;
        }

        let mut found: Option<HidDeviceInfo> = None;
        let mut fallback: Option<HidDeviceInfo> = None;
        let mut idx = 0u32;
        let mut iface: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
        iface.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;

        while SetupDiEnumDeviceInterfaces(dev_info, null(), &hid_guid, idx, &mut iface) != 0 {
            idx += 1;
            let mut req_bytes = 0u32;
            SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &iface,
                null_mut(),
                0,
                &mut req_bytes,
                null_mut(),
            );
            if req_bytes < 8 {
                continue;
            }
            let mut buf = vec![0u8; req_bytes as usize];
            let cb_size: u32 = if size_of::<*const c_void>() == 8 {
                8
            } else {
                6
            };
            buf[0..4].copy_from_slice(&cb_size.to_le_bytes());

            if SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &iface,
                buf.as_mut_ptr() as *mut _,
                req_bytes,
                null_mut(),
                null_mut(),
            ) == 0
            {
                continue;
            }

            let wide_ptr = buf.as_ptr().add(4) as *const u16;
            let max_u16 = (buf.len() - 4) / 2;
            let slice = std::slice::from_raw_parts(wide_ptr, max_u16);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(max_u16);
            let path_w = slice[..=len].to_vec();
            let path_lower = String::from_utf16_lossy(&slice[..len]).to_ascii_lowercase();
            if !path_lower.contains(&format!("vid_{VENDOR_ID:04x}")) {
                continue;
            }

            let h = CreateFileW(
                path_w.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                continue;
            }

            let mut attr: HIDD_ATTRIBUTES = std::mem::zeroed();
            attr.Size = size_of::<HIDD_ATTRIBUTES>() as u32;
            let ok_attr = HidD_GetAttributes(h, &mut attr) != 0;

            let mut caps: HIDP_CAPS = std::mem::zeroed();
            let mut ok_caps = false;
            if ok_attr && attr.VendorID == VENDOR_ID && attr.ProductID == pid {
                let mut pp: PHIDP_PREPARSED_DATA = 0;
                if HidD_GetPreparsedData(h, &mut pp) != 0 {
                    ok_caps = HidP_GetCaps(pp, &mut caps) != 0;
                    HidD_FreePreparsedData(pp);
                }
            }
            CloseHandle(h);

            if ok_attr
                && ok_caps
                && attr.VendorID == VENDOR_ID
                && attr.ProductID == pid
                && caps.InputReportByteLength > 0
            {
                let info = HidDeviceInfo {
                    path: path_w,
                    in_len: caps.InputReportByteLength as usize,
                    out_len: caps.OutputReportByteLength as usize,
                };
                if pid == 0x310b {
                    if caps.UsagePage == 0xff7a
                        && caps.Usage == 1
                        && info.in_len == 64
                        && info.out_len == 64
                    {
                        if found.is_some() {
                            found = None;
                            break;
                        }
                        found = Some(info);
                    }
                } else if caps.UsagePage == 0x0001 && matches!(caps.Usage, 0x0004 | 0x0005) {
                    found = Some(info);
                    break;
                } else if fallback.is_none() {
                    fallback = Some(info);
                }
            }
        }

        SetupDiDestroyDeviceInfoList(dev_info);
        found.or(fallback)
    }
}

/// Output-only HID handle used for rumble feedback (Output Report 0x05).
/// Input normally arrives via Raw Input (`WM_INPUT + RIDEV_INPUTSINK`) because
/// Windows 11 26H2 suppresses `ReadFile` on HID gamepads while Xbox Game Bar is open.
pub struct HidRumbleDevice {
    handle: HANDLE,
    write_event: HANDLE,
    pub out_len: usize,
    pub can_write: bool,
}

impl HidRumbleDevice {
    pub fn open(info: &HidDeviceInfo) -> Result<Self, String> {
        unsafe {
            let can_write = info.out_len > 0;
            let mut h = if can_write {
                CreateFileW(
                    info.path.as_ptr(),
                    GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    null_mut(),
                )
            } else {
                INVALID_HANDLE_VALUE
            };
            if h == INVALID_HANDLE_VALUE && can_write {
                h = CreateFileW(
                    info.path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    null_mut(),
                );
            }
            if h == INVALID_HANDLE_VALUE {
                return Err(format!("CreateFileW failed: WinError {}", GetLastError()));
            }

            let write_event = CreateEventW(null(), 1, 0, null());
            if write_event.is_null() {
                CloseHandle(h);
                return Err("CreateEventW failed".to_string());
            }

            Ok(Self {
                handle: h,
                write_event,
                out_len: info.out_len,
                can_write,
            })
        }
    }

    pub fn send_rumble(&mut self, low: u8, high: u8) -> bool {
        if !self.can_write || self.out_len < 3 {
            return false;
        }
        let mut payload = vec![0u8; self.out_len];
        payload[0] = 0x05;
        payload[1] = low;
        payload[2] = high;
        unsafe {
            ResetEvent(self.write_event);
            let mut ov: OVERLAPPED = std::mem::zeroed();
            ov.hEvent = self.write_event;
            let mut written = 0u32;
            let ok = WriteFile(
                self.handle,
                payload.as_ptr(),
                payload.len() as u32,
                &mut written,
                &mut ov,
            );
            if ok != 0 {
                return true;
            }
            let err = GetLastError();
            if err != ERROR_IO_PENDING {
                return false;
            }
            let wait = WaitForSingleObject(self.write_event, 100);
            if wait != WAIT_OBJECT_0 {
                CancelIoEx(self.handle, &ov);
                GetOverlappedResult(self.handle, &ov, &mut written, 1);
                return false;
            }
            GetOverlappedResult(self.handle, &ov, &mut written, 0) != 0
        }
    }
}

impl Drop for HidRumbleDevice {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
            CloseHandle(self.write_event);
        }
    }
}

/// Lock-light bounded queue fed at 1000 Hz from Raw Input (or ReadFile fallback when Raw Input is silent).
pub struct RawInputQueue {
    inner: Mutex<VecDeque<(RawState, InputSource)>>,
    cv: Condvar,
}

impl RawInputQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(VecDeque::with_capacity(64)),
            cv: Condvar::new(),
        })
    }

    fn push(&self, state: RawState, source: InputSource) {
        let mut q = self.inner.lock().unwrap();
        if q.len() >= 64 {
            q.pop_front();
        }
        q.push_back((state, source));
        drop(q);
        self.cv.notify_one();
    }

    pub fn clear(&self) {
        self.inner.lock().unwrap().clear();
    }

    pub fn pop_timeout(&self, timeout: Duration) -> Option<(RawState, InputSource)> {
        let mut q = self.inner.lock().unwrap();
        if let Some(item) = q.pop_front() {
            return Some(item);
        }
        let (mut q, _) = self.cv.wait_timeout(q, timeout).unwrap();
        q.pop_front()
    }
}

pub struct RawInputReader {
    pub queue: Arc<RawInputQueue>,
    hwnd: AtomicIsize,
    wm_input_total: AtomicU64,
    wm_input_target: AtomicU64,
    wm_input_decoded: AtomicU64,
    wm_input_rejected: AtomicU64,
    device_arrivals: AtomicU64,
    device_removals: AtomicU64,
    last_raw_packet_at: Mutex<Option<Instant>>,
}

impl RawInputReader {
    pub fn re_register(&self) {
        let hwnd = self.hwnd.load(Ordering::Acquire) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_REREGISTER_RAW_INPUT, 0, 0);
            }
        }
    }

    pub fn recent_raw_packet(&self, max_age: Duration) -> bool {
        self.last_raw_packet_at
            .lock()
            .unwrap()
            .is_some_and(|t| t.elapsed() <= max_age)
    }

    pub fn stats_summary(&self) -> String {
        format!(
            "wm_total={} wm_target={} decoded={} rejected={} arrivals={} removals={}",
            self.wm_input_total.load(Ordering::Relaxed),
            self.wm_input_target.load(Ordering::Relaxed),
            self.wm_input_decoded.load(Ordering::Relaxed),
            self.wm_input_rejected.load(Ordering::Relaxed),
            self.device_arrivals.load(Ordering::Relaxed),
            self.device_removals.load(Ordering::Relaxed),
        )
    }

    fn note_raw_packet(&self) {
        *self.last_raw_packet_at.lock().unwrap() = Some(Instant::now());
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Ultimate,
    Msi,
    Other,
}

struct RawInputCtx {
    reader: Arc<RawInputReader>,
    device_cache: HashMap<isize, Source>,
    scratch: Vec<u8>,
    logged_first_decoded: bool,
    logged_first_rejected: bool,
}

unsafe fn register_raw_input_device(hwnd: HWND, reason: &str) {
    let rid_remove = RAWINPUTDEVICE {
        usUsagePage: 0x0001,
        usUsage: 0x0005,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: null_mut(),
    };
    let _ = RegisterRawInputDevices(&rid_remove, 1, size_of::<RAWINPUTDEVICE>() as u32);

    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x0001,
        usUsage: 0x0005,
        dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
        hwndTarget: hwnd,
    };
    let ok = RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32);
    if ok == 0 {
        crate::log_line(&format!(
            "RawInput register ({reason}) failed: WinError {}",
            GetLastError()
        ));
    } else {
        crate::log_line(&format!(
            "RawInput register ({reason}) ok=1; {}",
            describe_raw_input_devices()
        ));
    }
}

/// Returns a concise summary of HID devices currently visible to Raw Input in this process.
pub fn describe_raw_input_devices() -> String {
    unsafe {
        let elem_sz = size_of::<RAWINPUTDEVICELIST>() as u32;
        let mut count = 0u32;
        if GetRawInputDeviceList(null_mut(), &mut count, elem_sz) != 0 || count == 0 {
            return format!("raw_hid=0 (err={})", GetLastError());
        }
        let mut list: Vec<RAWINPUTDEVICELIST> = vec![std::mem::zeroed(); count as usize];
        let got = GetRawInputDeviceList(list.as_mut_ptr(), &mut count, elem_sz);
        if got == u32::MAX {
            return format!("raw_hid_err={}", GetLastError());
        }
        let mut hid_total = 0u32;
        let mut matches = Vec::new();
        for item in &list[..got as usize] {
            if item.dwType != RIM_TYPEHID {
                continue;
            }
            hid_total += 1;
            let mut rdi: RID_DEVICE_INFO = std::mem::zeroed();
            rdi.cbSize = size_of::<RID_DEVICE_INFO>() as u32;
            let mut rdi_sz = rdi.cbSize;
            let rc = GetRawInputDeviceInfoW(
                item.hDevice,
                RIDI_DEVICEINFO,
                &mut rdi as *mut _ as *mut c_void,
                &mut rdi_sz,
            );
            if rc != u32::MAX && rdi.dwType == RIM_TYPEHID {
                let vid = rdi.Anonymous.hid.dwVendorId;
                let pid = rdi.Anonymous.hid.dwProductId;
                if vid == VENDOR_ID as u32 || (vid == 0x045E && pid == 0x028E) {
                    let name = raw_device_name(item.hDevice).unwrap_or_default();
                    let up = rdi.Anonymous.hid.usUsagePage;
                    let u = rdi.Anonymous.hid.usUsage;
                    matches.push(format!("{vid:04X}:{pid:04X}(up={up:02X},u={u:02X},{name})"));
                }
            }
        }
        if matches.is_empty() {
            format!("raw_hid={hid_total} matches=[]")
        } else {
            format!("raw_hid={hid_total} matches=[{}]", matches.join("; "))
        }
    }
}

unsafe fn raw_device_name(hdev: HANDLE) -> Option<String> {
    let mut len = 0u32;
    let rc = GetRawInputDeviceInfoW(hdev, RIDI_DEVICENAME, null_mut(), &mut len);
    if rc == u32::MAX || len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    let rc2 = GetRawInputDeviceInfoW(
        hdev,
        RIDI_DEVICENAME,
        buf.as_mut_ptr() as *mut c_void,
        &mut len,
    );
    if rc2 == u32::MAX {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

/// Spawns a dedicated message-only (`HWND_MESSAGE`) window thread registered for
/// background Raw Input (`RIDEV_INPUTSINK | RIDEV_DEVNOTIFY`, Generic Desktop / Gamepad 0x01:0x05),
/// Only 2DC8:6012 enters the bridge. MSI reports update activity separately.
pub fn spawn_raw_input_reader() -> Arc<RawInputReader> {
    let reader = Arc::new(RawInputReader {
        queue: RawInputQueue::new(),
        hwnd: AtomicIsize::new(0),
        wm_input_total: AtomicU64::new(0),
        wm_input_target: AtomicU64::new(0),
        wm_input_decoded: AtomicU64::new(0),
        wm_input_rejected: AtomicU64::new(0),
        device_arrivals: AtomicU64::new(0),
        device_removals: AtomicU64::new(0),
        last_raw_packet_at: Mutex::new(None),
    });
    let r_thread = Arc::clone(&reader);
    thread::Builder::new()
        .name("d-inputrust-rawinput".to_string())
        .spawn(move || unsafe {
            let hinst = GetModuleHandleW(null());
            let cls_name = crate::config::to_wide("d_inputrust_rawinput_wnd");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(raw_wnd_proc),
                hInstance: hinst,
                lpszClassName: cls_name.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let title = crate::config::to_wide("d-inputrust raw input");
            let hwnd = CreateWindowExW(
                0,
                cls_name.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                crate::log_line("Failed to create Raw Input message window");
                return;
            }

            let ctx = Box::new(RawInputCtx {
                reader: Arc::clone(&r_thread),
                device_cache: HashMap::new(),
                scratch: vec![0u8; 256],
                logged_first_decoded: false,
                logged_first_rejected: false,
            });
            let ctx_ptr = Box::into_raw(ctx);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
            r_thread.hwnd.store(hwnd as isize, Ordering::Release);

            register_raw_input_device(hwnd, "startup");

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            r_thread.hwnd.store(0, Ordering::Release);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ctx_ptr));
        })
        .expect("spawn raw input reader");
    reader
}

unsafe extern "system" fn raw_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RawInputCtx;
    match msg {
        WM_INPUT => {
            if !ptr.is_null() {
                handle_raw_input(&mut *ptr, lparam as HRAWINPUT);
            }
            0
        }
        WM_INPUT_DEVICE_CHANGE => {
            if !ptr.is_null() {
                handle_device_change(&mut *ptr, wparam as u32, lparam as HANDLE);
            }
            0
        }
        WM_REREGISTER_RAW_INPUT => {
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                ctx.device_cache.clear();
                ctx.logged_first_decoded = false;
                ctx.logged_first_rejected = false;
                register_raw_input_device(hwnd, "re-register");
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn handle_device_change(ctx: &mut RawInputCtx, event: u32, hdev: HANDLE) {
    let key = hdev as isize;
    if event == GIDC_REMOVAL {
        crate::msi::remove(key);
        let was_target = ctx.device_cache.remove(&key) == Some(Source::Ultimate);
        if was_target {
            ctx.reader.device_removals.fetch_add(1, Ordering::Relaxed);
            crate::log_line(&format!("RawInput removal: 2DC8:6012 (hdev={key:#x})"));
        }
    } else if event == GIDC_ARRIVAL {
        ctx.device_cache.remove(&key);
        let mut rdi: RID_DEVICE_INFO = std::mem::zeroed();
        rdi.cbSize = size_of::<RID_DEVICE_INFO>() as u32;
        let mut rdi_sz = rdi.cbSize;
        let rc = GetRawInputDeviceInfoW(
            hdev,
            RIDI_DEVICEINFO,
            &mut rdi as *mut _ as *mut c_void,
            &mut rdi_sz,
        );
        if rc != u32::MAX && rdi.dwType == RIM_TYPEHID {
            let vid = rdi.Anonymous.hid.dwVendorId;
            let pid = rdi.Anonymous.hid.dwProductId;
            if vid == VENDOR_ID as u32 {
                ctx.reader.device_arrivals.fetch_add(1, Ordering::Relaxed);
                let name = raw_device_name(hdev).unwrap_or_default();
                crate::log_line(&format!(
                    "RawInput arrival: {vid:04X}:{pid:04X} (hdev={key:#x} {name})"
                ));
                if pid == PRODUCT_ID_DINPUT as u32 {
                    ctx.device_cache.insert(key, Source::Ultimate);
                }
            }
        }
    }
}

unsafe fn handle_raw_input(ctx: &mut RawInputCtx, hraw: HRAWINPUT) {
    ctx.reader.wm_input_total.fetch_add(1, Ordering::Relaxed);

    let hdr_sz = size_of::<RAWINPUTHEADER>() as u32;
    let mut size: u32 = 0;
    if GetRawInputData(hraw, RID_INPUT, null_mut(), &mut size, hdr_sz) != 0 || size < hdr_sz {
        return;
    }
    if ctx.scratch.len() < size as usize {
        ctx.scratch.resize(size as usize, 0);
    }
    if GetRawInputData(
        hraw,
        RID_INPUT,
        ctx.scratch.as_mut_ptr() as *mut c_void,
        &mut size,
        hdr_sz,
    ) != size
    {
        return;
    }

    let ri = &*(ctx.scratch.as_ptr() as *const RAWINPUT);
    if ri.header.dwType != RIM_TYPEHID {
        return;
    }

    let hdev_key = ri.header.hDevice as isize;
    let source = *ctx.device_cache.entry(hdev_key).or_insert_with(|| {
        let mut rdi: RID_DEVICE_INFO = std::mem::zeroed();
        rdi.cbSize = size_of::<RID_DEVICE_INFO>() as u32;
        let mut rdi_sz = size_of::<RID_DEVICE_INFO>() as u32;
        let rc = GetRawInputDeviceInfoW(
            ri.header.hDevice,
            RIDI_DEVICEINFO,
            &mut rdi as *mut _ as *mut c_void,
            &mut rdi_sz,
        );
        if rc == u32::MAX || rdi.dwType != RIM_TYPEHID {
            return Source::Other;
        }
        let h = rdi.Anonymous.hid;
        match (h.dwVendorId as u16, h.dwProductId as u16) {
            (VENDOR_ID, PRODUCT_ID_DINPUT) => Source::Ultimate,
            (0x045e, 0x028e)
                if raw_device_name(ri.header.hDevice)
                    .is_some_and(|name| crate::msi::matches_receiver(&name)) =>
            {
                Source::Msi
            }
            _ => Source::Other,
        }
    });
    match source {
        Source::Other => return,
        Source::Ultimate => {
            ctx.reader.wm_input_target.fetch_add(1, Ordering::Relaxed);
        }
        Source::Msi => {}
    }
    let dw_size = ri.data.hid.dwSizeHid as usize;
    let dw_count = ri.data.hid.dwCount as usize;
    if dw_size == 0 || dw_count == 0 {
        return;
    }

    let data_ptr = std::ptr::addr_of!(ri.data.hid.bRawData) as *const u8;
    let data_offset = data_ptr as usize - ctx.scratch.as_ptr() as usize;
    let total_needed = dw_size.saturating_mul(dw_count);
    if data_offset + total_needed > size as usize {
        return;
    }

    for i in 0..dw_count {
        let slice = std::slice::from_raw_parts(data_ptr.add(i * dw_size), dw_size);
        if source == Source::Msi {
            crate::msi::report(hdev_key, slice);
            continue;
        }
        if let Some(state) = decode_report(slice) {
            if !ctx.logged_first_decoded {
                ctx.logged_first_decoded = true;
                crate::log_line(&format!(
                    "RawInput first packet: sz={dw_size} count={dw_count} rid=0x{:02X} bat={:?}",
                    slice[0], state.battery_pct
                ));
            }
            ctx.reader.wm_input_decoded.fetch_add(1, Ordering::Relaxed);
            ctx.reader.note_raw_packet();
            ctx.reader.queue.push(state, InputSource::RawInput);
        } else {
            ctx.reader.wm_input_rejected.fetch_add(1, Ordering::Relaxed);
            if !ctx.logged_first_rejected {
                ctx.logged_first_rejected = true;
                let preview: Vec<String> =
                    slice.iter().take(8).map(|b| format!("{b:02X}")).collect();
                crate::log_line(&format!(
                    "RawInput rejected report: sz={dw_size} bytes=[{}]",
                    preview.join(" ")
                ));
            }
        }
    }
}

/// Guard for an optional overlapped `ReadFile` fallback reader thread.
/// Automatically spawned only when Raw Input delivers 0 packets while 2DC8:6012 is present.
pub struct ReadFallbackGuard {
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl ReadFallbackGuard {
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for ReadFallbackGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub fn spawn_read_fallback(info: HidDeviceInfo, reader: Arc<RawInputReader>) -> ReadFallbackGuard {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_t = Arc::clone(&stop);
    let join = thread::Builder::new()
        .name("d-inputrust-hid-fallback".to_string())
        .spawn(move || unsafe {
            let mut h = CreateFileW(
                info.path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                h = CreateFileW(
                    info.path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    null_mut(),
                );
            }
            if h == INVALID_HANDLE_VALUE {
                crate::log_line(&format!(
                    "ReadFile fallback CreateFileW failed: WinError {}",
                    GetLastError()
                ));
                return;
            }
            let ev = CreateEventW(null(), 1, 0, null());
            if ev.is_null() {
                CloseHandle(h);
                crate::log_line("ReadFile fallback CreateEventW failed");
                return;
            }

            let mut buf = vec![0u8; info.in_len.max(64)];
            let mut logged_first = false;
            let mut logged_timeout = false;
            let started = Instant::now();
            let mut got_any = false;
            crate::log_line("ReadFile fallback reader started");

            while !stop_t.load(Ordering::Acquire) {
                if reader.recent_raw_packet(Duration::from_millis(250)) {
                    crate::log_line("ReadFile fallback stopping (RawInput active)");
                    break;
                }

                ResetEvent(ev);
                let mut ov: OVERLAPPED = std::mem::zeroed();
                ov.hEvent = ev;
                let mut read = 0u32;
                let ok = ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut read, &mut ov);
                let have_data = if ok != 0 {
                    true
                } else {
                    let err = GetLastError();
                    if err != ERROR_IO_PENDING {
                        crate::log_line(&format!("ReadFile fallback error: WinError {err}"));
                        break;
                    }
                    let wait = WaitForSingleObject(ev, 100);
                    if wait == WAIT_OBJECT_0 {
                        GetOverlappedResult(h, &ov, &mut read, 0) != 0
                    } else {
                        CancelIoEx(h, &ov);
                        let _ = GetOverlappedResult(h, &ov, &mut read, 1);
                        if wait == WAIT_TIMEOUT
                            && !got_any
                            && !logged_timeout
                            && started.elapsed() >= Duration::from_millis(1200)
                        {
                            logged_timeout = true;
                            crate::log_line("ReadFile fallback: WAIT_TIMEOUT (0 packets in 1.2s)");
                        }
                        false
                    }
                };

                if have_data && read > 0 {
                    let slice = &buf[..read as usize];
                    if let Some(state) = decode_report(slice) {
                        got_any = true;
                        if !logged_first {
                            logged_first = true;
                            crate::log_line(&format!(
                                "ReadFile fallback first packet: sz={read} rid=0x{:02X} bat={:?}",
                                slice[0], state.battery_pct
                            ));
                        }
                        reader.queue.push(state, InputSource::ReadFile);
                    }
                }
            }

            CloseHandle(ev);
            CloseHandle(h);
        })
        .expect("spawn hid read fallback");

    ReadFallbackGuard {
        stop,
        join: Some(join),
    }
}
