//! Presence inferred from the GC30 V2 receiver's existing Raw Input stream.
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsiState {
    Absent,
    Receiver,
    Active,
}

#[derive(Default)]
struct Activity {
    receiver: Option<isize>,
    last: Option<Instant>,
}
static ACTIVITY: Mutex<Activity> = Mutex::new(Activity {
    receiver: None,
    last: None,
});

impl Activity {
    fn update(&mut self, device: isize, input: bool, now: Instant) {
        if self.receiver != Some(device) {
            self.receiver = Some(device);
            self.last = None;
        }
        if input {
            self.last = Some(now);
        }
    }
    fn state(&self, now: Instant) -> MsiState {
        if self.receiver.is_none() {
            MsiState::Absent
        } else if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(60))
        {
            MsiState::Active
        } else {
            MsiState::Receiver
        }
    }
}

pub fn msi_state() -> MsiState {
    ACTIVITY.lock().unwrap().state(Instant::now())
}
pub(crate) fn remove(device: isize) {
    let mut s = ACTIVITY.lock().unwrap();
    if s.receiver == Some(device) {
        *s = Activity::default();
    }
}

// 045E:028E is shared by Xbox controllers and virtual pads. Check the physical
// USB ancestor, revision and serial of this receiver once per HID handle.
pub(crate) fn matches_receiver(path: &str) -> bool {
    let Some(id) = super::hid::device_path_to_instance_id(&path.encode_utf16().collect::<Vec<_>>())
    else {
        return false;
    };
    let id: Vec<_> = id.encode_utf16().chain([0]).collect();
    let mut node = 0;
    unsafe {
        if CM_Locate_DevNodeW(&mut node, id.as_ptr(), 0) != CR_SUCCESS {
            return false;
        }
        for _ in 0..2 {
            let mut parent = 0;
            if CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS {
                return false;
            }
            node = parent;
        }
        let mut buf = [0u16; 512];
        if CM_Get_Device_IDW(node, buf.as_mut_ptr(), 512, 0) != CR_SUCCESS
            || !String::from_utf16_lossy(&buf)
                .trim_end_matches('\0')
                .eq_ignore_ascii_case(r"USB\VID_045E&PID_028E\00000000")
        {
            return false;
        }
        let mut bytes = 1024;
        let mut ty = 0;
        CM_Get_DevNode_Registry_PropertyW(
            node,
            CM_DRP_HARDWAREID,
            &mut ty,
            buf.as_mut_ptr().cast(),
            &mut bytes,
            0,
        ) == CR_SUCCESS
            && buf[..bytes as usize / 2].split(|v| *v == 0).any(|v| {
                String::from_utf16_lossy(v).eq_ignore_ascii_case(r"USB\VID_045E&PID_028E&REV_0601")
            })
    }
}

fn pressed(data: &[u8]) -> bool {
    if data.len() != 15 || data[0] != 0 {
        return false;
    }
    // Four centered stick axes and one combined trigger axis. Ignore drift.
    data[1..11]
        .chunks_exact(2)
        .any(|a| u16::from_le_bytes([a[0], a[1]]).abs_diff(32768) > 8000)
        || data[11] != 0
        || data[12] & 0x03 != 0
        || data[13] & 0x0f != 0
}
pub(crate) fn report(device: isize, data: &[u8]) {
    if data.len() == 15 && data[0] == 0 {
        ACTIVITY
            .lock()
            .unwrap()
            .update(device, pressed(data), Instant::now());
    }
}

#[test]
fn receiver_packets_do_not_extend_activity() {
    let mut s = Activity::default();
    let t = Instant::now();
    assert_eq!(s.state(t), MsiState::Absent);
    let mut r = [0, 0, 128, 255, 127, 0, 128, 255, 127, 0, 128, 0, 0, 0, 0];
    s.update(1, pressed(&r), t);
    assert_eq!(s.state(t), MsiState::Receiver);
    r[11] = 1;
    s.update(1, pressed(&r), t);
    r[11] = 0;
    s.update(1, pressed(&r), t + Duration::from_secs(59));
    assert_eq!(s.state(t + Duration::from_secs(59)), MsiState::Active);
    assert_eq!(s.state(t + Duration::from_secs(60)), MsiState::Receiver);
    r[2] = 130;
    assert!(!pressed(&r));
    r[2] = 255;
    assert!(pressed(&r));
    s.update(2, false, t);
    assert_eq!(s.state(t), MsiState::Receiver);
}

// Raw HID combines the two triggers. Only the visible tester needs XInput.
// Optional XInputGetCapabilitiesEx (ordinal 108), never guess by slot number.
fn is_gc30(slot: u32) -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type Query = unsafe extern "system" fn(u32, u32, u32, *mut u32) -> u32;
    static QUERY: std::sync::OnceLock<Option<Query>> = std::sync::OnceLock::new();
    let Some(query) = QUERY.get_or_init(|| unsafe {
        let module = GetModuleHandleW(windows_sys::core::w!("xinput1_4.dll"));
        if module.is_null() {
            return None;
        }
        GetProcAddress(module, 108usize as *const u8).map(|f| std::mem::transmute::<_, Query>(f))
    }) else {
        return false;
    };
    let mut caps = [0u32; 16];
    // XINPUT_CAPABILITIES (20 bytes), then VID, PID and revision.
    unsafe {
        query(1, slot, 0, caps.as_mut_ptr()) == 0
            && caps[5] == 0x028e045e
            && caps[6] as u16 == 0x0601
    }
}
pub fn msi_input() -> Option<crate::hid::RawState> {
    if msi_state() == MsiState::Absent {
        return None;
    }
    static CACHE: Mutex<Option<(Instant, Option<u32>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap();
    if cache.is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(2)) {
        let mut matches = (0..4).filter(|&i| is_gc30(i));
        let slot = matches.next().filter(|_| matches.next().is_none());
        *cache = Some((Instant::now(), slot));
    }
    let slot = cache.as_ref()?.1?;
    if !is_gc30(slot) {
        *cache = None;
        return None;
    }
    read_extended(slot)
}

// The regular XInputGetState masks Guide even when the receiver reports it.
fn read_extended(slot: u32) -> Option<crate::hid::RawState> {
    use windows_sys::Win32::{
        System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
        UI::Input::XboxController::XINPUT_STATE,
    };
    type Read = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;
    static READ: std::sync::OnceLock<Option<Read>> = std::sync::OnceLock::new();
    let Some(read) = READ.get_or_init(|| unsafe {
        let module = GetModuleHandleW(windows_sys::core::w!("xinput1_4.dll"));
        if module.is_null() {
            return None;
        }
        GetProcAddress(module, 100usize as *const u8).map(|f| std::mem::transmute::<_, Read>(f))
    }) else {
        return crate::motors::read(slot);
    };
    let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
    if unsafe { read(slot, &mut state) } != 0 {
        return crate::motors::read(slot);
    }
    Some(crate::motors::decode(state.Gamepad))
}

#[test]
fn guide_is_independent_of_a() {
    let mut pad: windows_sys::Win32::UI::Input::XboxController::XINPUT_GAMEPAD =
        unsafe { std::mem::zeroed() };
    for (buttons, guide, a) in [
        (0, false, false),
        (0x0400, true, false),
        (0x1400, true, true),
        (0x1000, false, true),
    ] {
        pad.wButtons = buttons;
        let s = crate::motors::decode(pad);
        assert_eq!((s.guide, s.a), (guide, a));
    }
}
#[test]
#[ignore]
fn gc30_hardware() {
    let _reader = crate::hid::spawn_raw_input_reader();
    std::thread::sleep(Duration::from_secs(1));
    println!("receiver={:?} input={:?}", msi_state(), msi_input());
    assert!(msi_input().is_some());
}
