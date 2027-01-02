//! HTK3100UA over USB or the HATOR 1K receiver. Only the vendor feature collection
//! participates. Battery polling shares the configuration transaction lock.
mod settings;
pub(super) use settings::execute;
static BUS: std::sync::Mutex<()> = std::sync::Mutex::new(());
use crate::devices;
use std::fs::{File, OpenOptions};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::{ptr, thread, time::Duration};
use windows_sys::Win32::{
    Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*, Properties::*, Usb::*},
    System::IO::DeviceIoControl,
};
use windows_sys::core::GUID;

#[derive(Clone, Debug, Default)]
pub(super) struct Sample {
    pub level: Option<u8>,
    pub hz: Option<u32>,
    pub error: Option<&'static str>,
    pub(super) receiver: String,
}

fn interface(guid: &GUID, instance: *const u16, prefix: &str) -> Option<String> {
    let mut size = 0;
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(&mut size, guid, instance, flags) != CR_SUCCESS
            || size == 0
        {
            return None;
        }
        let mut list = vec![0; size as usize];
        if CM_Get_Device_Interface_ListW(guid, instance, list.as_mut_ptr(), size, flags)
            != CR_SUCCESS
        {
            return None;
        }
        let mut paths = list
            .split(|v| *v == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf16_lossy(s))
            .filter(|s| s.to_ascii_lowercase().starts_with(prefix));
        let path = paths.next()?;
        paths.next().is_none().then_some(path)
    }
}

impl Sample {
    pub fn wired(&self) -> bool {
        self.receiver.starts_with(devices::SKYFALL_USB)
    }
}

fn open(wired: bool) -> Option<File> {
    open_interface(wired, false)
}

fn open_interface(wired: bool, exclusive: bool) -> Option<File> {
    unsafe {
        let mut guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);
        let (prefix, product) = if wired {
            (r"\\?\hid#vid_379a&pid_1813&mi_02#", "SKYFALL 100 WL")
        } else {
            (r"\\?\hid#vid_379a&pid_1807&mi_02#", "Hator 2.4G 1K")
        };
        let path = interface(&guid, ptr::null(), prefix)?;
        let mut options = OpenOptions::new();
        options.access_mode(0);
        if exclusive {
            options.share_mode(0);
        }
        let file = options.open(path).ok()?;
        let handle = file.as_raw_handle();
        let mut name = [0u16; 128];
        if HidD_GetProductString(handle, name.as_mut_ptr().cast(), size_of_val(&name) as u32) == 0
            || devices::from_wide(&name) != product
        {
            return None;
        }
        let mut data = 0;
        if HidD_GetPreparsedData(handle, &mut data) == 0 {
            return None;
        }
        let mut caps = std::mem::zeroed();
        let status = HidP_GetCaps(data, &mut caps);
        HidD_FreePreparsedData(data);
        (status == HIDP_STATUS_SUCCESS
            && (caps.UsagePage, caps.Usage, caps.FeatureReportByteLength) == (0xffff, 2, 65))
            .then_some(file)
    }
}

fn request(file: &File, command: &[u8], reply: bool) -> Option<[u8; 64]> {
    exchange(file, command, reply, 10, 15)
}
fn exchange(file: &File, command: &[u8], reply: bool, before: u64, after: u64) -> Option<[u8; 64]> {
    let mut packet = [0u8; 65];
    packet[1..=command.len()].copy_from_slice(command);
    let h = file.as_raw_handle();
    thread::sleep(Duration::from_millis(before));
    if unsafe { HidD_SetFeature(h, packet.as_ptr().cast(), 65) } == 0 {
        return None;
    }
    if reply {
        thread::sleep(Duration::from_millis(after));
        packet.fill(0);
        if unsafe { HidD_GetFeature(h, packet.as_mut_ptr().cast(), 65) } == 0 {
            return None;
        }
    }
    packet[1..].try_into().ok()
}

fn battery(data: &[u8; 64]) -> Option<u8> {
    // F7 bytes 0..6 are live. Later bytes can echo the previous exchange.
    (matches!(data[6], 1 | 3) && data[3] == 0 && data[1] <= 100).then_some(data[1])
}

const NO_MODEL: &str = "Нет ответа на запрос модели. Повторим проверку автоматически.";
const OTHER_MODEL: &str = "Приёмник сообщает другую модель клавиатуры.";

fn verify(file: &File, status: &[u8; 64]) -> Option<bool> {
    query_model(
        *status,
        |cmd, reply| request(file, cmd, reply),
        thread::sleep,
    )
}

// Called under BUS. Only the read-only model query may bypass a stuck ready bit.
fn query_model(
    mut status: [u8; 64],
    mut exchange: impl FnMut(&[u8], bool) -> Option<[u8; 64]>,
    mut wait: impl FnMut(Duration),
) -> Option<bool> {
    battery(&status)?;
    for _ in 0..3 {
        if status[0] == 0 && status[5] == 1 {
            break;
        }
        wait(Duration::from_millis(100));
        status = exchange(&[0xf7], true)?;
        battery(&status)?;
    }
    if status[0] != 0 || status[5] > 1 {
        return None;
    }
    let recovering = status[5] == 0;
    exchange(&[0xf6, 10], false)?;
    if recovering {
        wait(Duration::from_millis(100));
        let routed = exchange(&[0xf7], true)?;
        battery(&routed)?;
        if routed[0] != 0 || routed[5] > 1 {
            return None;
        }
    }
    wait(Duration::from_millis(70));
    exchange(&[0x8f, 0, 0, 0, 0, 0, 0, !0x8f], false)?;
    for _ in 0..6 {
        wait(Duration::from_millis(105));
        let next = exchange(&[0xf7], true)?;
        battery(&next)?;
        if next[0] == 1 {
            let data = exchange(&[0xfc], true)?;
            return (data[0] == 0x8f)
                .then(|| u32::from_le_bytes(data[1..5].try_into().unwrap()) == 3057);
        }
    }
    None
}

// One complete reply can survive an interrupted model read across app restarts.
// Only the background status reader may discard it, under BUS and with the
// service interface closed to other readers/writers. Never use it as identity.
fn stalled_reply(status: &[u8; 64]) -> bool {
    battery(status).is_some() && status[0] == 1 && status[4] == 1 && status[5] == 1
}
fn recover_status(
    first: [u8; 64],
    mut read: impl FnMut(u8) -> Option<[u8; 64]>,
) -> Option<[u8; 64]> {
    if !stalled_reply(&first) { return None; }
    for _ in 0..2 {
        let next = read(0xf7)?;
        if next[..7] != first[..7] { return None; }
    }
    read(0xfc)?;
    let fresh = read(0xf7)?;
    (fresh[0] == 0 && fresh[5] == 1 && battery(&fresh).is_some()).then_some(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn radio_status_requires_online_keyboard() {
        let mut s = [0u8; 64];
        s[1] = 85;
        s[2] = 33;
        assert_eq!(battery(&s), None);
        s[6] = 1;
        assert_eq!(battery(&s), Some(85));
        s[3] = 1;
        assert_eq!(battery(&s), None);
        s[3] = 0;
        s[6] = 3;
        s[1] = 101;
        assert_eq!(battery(&s), None);
    }

    #[test]
    fn recover_stalled_receiver_with_read_only_probe() {
        let mut busy = [0; 64];
        busy[..7].copy_from_slice(&[0, 17, 0, 0, 1, 0, 1]);
        let mut ready = busy;
        ready[0] = 1;
        ready[5] = 1;
        let mut id = [0; 64];
        id[..9].copy_from_slice(&[143, 241, 11, 0, 0, 5, 0, 4, 1]);
        let mut replies = [busy, busy, busy, busy, busy, ready].into_iter();
        let mut commands = Vec::new();
        let result = query_model(
            busy,
            |cmd, reply| {
                commands.push(cmd[0]);
                match cmd {
                    [0xf7] if reply => replies.next(),
                    [0xf6, 10] | [143, 0, 0, 0, 0, 0, 0, 112] if !reply => Some([0; 64]),
                    [0xfc] if reply => Some(id),
                    _ => panic!("unexpected command"),
                }
            },
            |_| {},
        );
        assert_eq!(result, Some(true));
        assert_eq!(commands, [247, 247, 247, 246, 247, 143, 247, 247, 252]);
    }

    #[test]
    fn never_probe_sleeping_keyboard_or_take_pending_reply() {
        let mut status = [0; 64];
        status[..7].copy_from_slice(&[1, 17, 0, 0, 1, 0, 1]);
        assert_eq!(
            query_model(
                status,
                |cmd, _| {
                    assert_eq!(cmd, [247]);
                    Some(status)
                },
                |_| {}
            ),
            None
        );
        status[3] = 1;
        assert_eq!(query_model(status, |_, _| panic!(), |_| {}), None);
    }

    #[test]
    fn stale_response_is_discarded_only_after_stable_online_status() {
        let mut pending = [0; 64];
        pending[..7].copy_from_slice(&[1, 47, 0, 0, 1, 1, 1]);
        let mut ready = pending;
        ready[0] = 0;
        let mut old = [0; 64];
        old[0] = 143;
        let mut sequence = [(247,pending),(247,pending),(252,old),(247,ready)].into_iter();
        assert_eq!(recover_status(pending, |cmd| {
            let (expected, result) = sequence.next().unwrap();
            assert_eq!(cmd, expected);
            Some(result)
        }), Some(ready));
        assert!(sequence.next().is_none());
        assert!(recover_status(pending, |c| {assert_eq!(c,247); Some(ready)}).is_none());
        assert!(recover_status(pending, |_| Some(pending)).is_none());
        for (index, value) in [(3,1),(5,0),(6,0),(0,0)] {
            let mut busy = pending;
            busy[index]=value;
            assert!(recover_status(busy, |_|panic!()).is_none());
        }
    }

    #[test]
    fn descriptor_checks_endpoint_and_size() {
        let mut b = [0u8; 46];
        b[12..16].copy_from_slice(&[0x9a, 0x37, 7, 0x18]);
        b[23] = 1;
        b[27] = 1;
        b[31] = 1;
        b[35..42].copy_from_slice(&[7, 5, 0x81, 3, 8, 0, 1]);
        assert_eq!(parse_rate(&b), Some(1000));
        assert_eq!(parse_rate(&b[..45]), None);
        b[37] = 0x82;
        assert_eq!(parse_rate(&b), None);
        b[37] = 0x81;
        b[12] = 0;
        assert_eq!(parse_rate(&b), None);
    }

    #[test]
    #[ignore = "requires an active HTK3100UA and its radio receiver"]
    fn live_skyfall() {
        let first = read(&Sample::default());
        println!("{first:?}");
        assert!(first.level.is_some());
        assert_eq!(first.hz, Some(1000));
        let second = read(&first);
        println!("{second:?}");
        assert!(second.level.is_some());
    }
}

// A verified animation session already polls F7. Do not probe the model
// between two LED packets when the receiver is busy transmitting.
static LIVE_LEVEL: std::sync::Mutex<Option<(std::time::Instant, u8)>> = std::sync::Mutex::new(None);
pub(super) fn read(previous: &Sample) -> Sample {
    if !previous.wired()
        && !previous.receiver.is_empty()
        && let Ok(cache) = LIVE_LEVEL.lock()
        && let Some((at, level)) = *cache
        && at.elapsed() < Duration::from_millis(800)
    {
        return Sample {
            level: Some(level),
            error: None,
            ..previous.clone()
        };
    }
    let _guard = BUS.lock().unwrap_or_else(|e| e.into_inner());
    let mut result = Sample::default();
    let Some(ids) = devices::connected_ids() else {
        return result;
    };
    let Some(id) = devices::skyfall_usb(&ids).or_else(|| devices::skyfall_receiver(&ids)) else {
        return result;
    };
    result.receiver = id.to_owned();
    let known = id == previous.receiver;
    result.hz = if known && previous.hz.is_some() {
        previous.hz
    } else {
        usb_rate(id)
    };
    if result.wired() {
        result.error = open(true)
            .ok_or("Не удалось открыть Skyfall по USB.")
            .and_then(|file| settings::verify_usb(&file))
            .err();
        return result;
    }
    let Some(file) = open(false) else {
        result.error = Some("Не удалось открыть служебный интерфейс приёмника.");
        return result;
    };
    let Some(status) = request(&file, &[0xf7], true) else {
        result.error = Some("Приёмник не ответил. Повтори чтение.");
        return result;
    };
    let recovered = stalled_reply(&status);
    let (file, status) = if recovered {
        // Normal transactions are much shorter than this grace period.
        thread::sleep(Duration::from_millis(450));
        drop(file);
        let Some(exclusive) = open_interface(false, true) else {
            result.error = Some("Приёмник занят. Закрой SyncHUB.");
            return result;
        };
        let Some(fresh) = recover_status(status, |cmd| {
            thread::sleep(Duration::from_millis(120));
            request(&exclusive, &[cmd], true)
        }) else {
            result.error = Some(NO_MODEL);
            return result;
        };
        (exclusive, fresh)
    } else {
        (file, status)
    };
    if let Some(level) = battery(&status) {
        if recovered || !known || previous.level.is_none() || status[5] == 0 {
            match verify(&file, &status) {
                Some(true) => (),
                Some(false) => {
                    result.error = Some(OTHER_MODEL);
                    return result;
                }
                None => {
                    result.error = Some(NO_MODEL);
                    // F7 still carries live battery data on an identified receiver.
                    if known && previous.level.is_some() {
                        result.level = Some(level);
                    }
                    return result;
                }
            }
        }
        result.level = Some(level);
    }
    result
}

// Query the active interrupt endpoint of this specific receiver's parent hub.
// This describes USB scheduling. It does not measure wireless key latency.
fn usb_rate(id: &str) -> Option<u32> {
    unsafe {
        let wide: Vec<_> = id.encode_utf16().chain([0]).collect();
        let (mut node, mut parent, mut kind, mut port) = (0, 0, 0, 0u32);
        let mut len = 4;
        let mut parent_id = [0; 256];
        if CM_Locate_DevNodeW(&mut node, wide.as_ptr(), 0) != CR_SUCCESS
            || CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS
            || CM_Get_Device_IDW(parent, parent_id.as_mut_ptr(), 256, 0) != CR_SUCCESS
            || CM_Get_DevNode_PropertyW(
                node,
                &DEVPKEY_Device_Address,
                &mut kind,
                ptr::addr_of_mut!(port).cast(),
                &mut len,
                0,
            ) != CR_SUCCESS
            || kind != DEVPROP_TYPE_UINT32
            || len != 4
            || port == 0
        {
            return None;
        }
        let path = interface(&GUID_DEVINTERFACE_USB_HUB, parent_id.as_ptr(), "")?;
        let hub = OpenOptions::new().access_mode(0).open(path).ok()?;
        let mut data = [0u8; 1024];
        let mut count = 0;
        if DeviceIoControl(
            hub.as_raw_handle(),
            IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
            ptr::addr_of!(port).cast(),
            4,
            data.as_mut_ptr().cast(),
            data.len() as u32,
            &mut count,
            ptr::null_mut(),
        ) == 0
        {
            return None;
        }
        parse_rate(data.get(..count as usize)?)
    }
}

fn parse_rate(data: &[u8]) -> Option<u32> {
    type Info = USB_NODE_CONNECTION_INFORMATION_EX;
    const FIRST: usize = std::mem::offset_of!(Info, PipeList);
    if data.len() < size_of::<Info>() {
        return None;
    }
    // Packed Windows structures contain only integer fields.
    let info = unsafe { ptr::read_unaligned(data.as_ptr().cast::<Info>()) };
    if info.ConnectionStatus != DeviceConnected
        || info.DeviceDescriptor.idVendor != 0x379a
        || !matches!(info.DeviceDescriptor.idProduct, 0x1807 | 0x1813)
        || info.Speed as i32 != UsbFullSpeed
        || info.NumberOfOpenPipes as usize > (data.len() - FIRST) / size_of::<USB_PIPE_INFO>()
    {
        return None;
    }
    for pipe in data[FIRST..]
        .chunks_exact(size_of::<USB_PIPE_INFO>())
        .take(info.NumberOfOpenPipes as usize)
    {
        let ep = unsafe { ptr::read_unaligned(pipe.as_ptr().cast::<USB_PIPE_INFO>()) }
            .EndpointDescriptor;
        if ep.bEndpointAddress == 0x81
            && ep.bmAttributes & 3 == 3
            && ep.wMaxPacketSize == 8
            && matches!(ep.bInterval, 1 | 2 | 4 | 8)
        {
            return Some(1000 / u32::from(ep.bInterval));
        }
    }
    None
}
