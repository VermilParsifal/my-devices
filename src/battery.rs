use std::fs::{File, OpenOptions};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::ptr::null;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, ReadFile, WriteFile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Level(Battery),
    ChargingWithoutLevel,
}
impl Power {
    pub fn charging(self) -> bool {
        match self {
            Self::Level(b) => b.charging,
            Self::ChargingWithoutLevel => true,
        }
    }
}

// Ultimate 2 Wireless D-Input report, same layout as d-inputrust::hid::decode_report.
fn decode_hid(report: &[u8]) -> Option<Battery> {
    if !matches!(report.first()?, 1 | 3 | 4) {
        return None;
    }
    let byte = *report.get(14)?;
    let percent = byte & 0x7f;
    (percent <= 100).then_some(Battery {
        percent,
        charging: byte & 0x80 != 0,
    })
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadState {
    #[default]
    Absent,
    Receiver,
    Connected(Option<Battery>),
}
impl PadState {
    pub fn battery(self) -> Option<Battery> {
        match self {
            Self::Connected(b) => b,
            _ => None,
        }
    }
    fn from_paths<'a>(paths: impl Iterator<Item = &'a [u16]>) -> Self {
        let mut state = Self::Absent;
        for path in paths {
            let path = String::from_utf16_lossy(path).to_ascii_lowercase();
            if path.starts_with(r"\\?\hid#vid_2dc8&pid_6013&")
                || path.starts_with(r"\\?\hid#vid_2dc8&pid_6013#")
            {
                if state == Self::Absent {
                    state = Self::Receiver;
                }
                continue;
            }
            let battery = if path.starts_with(r"\\?\hid#vid_2dc8&pid_6012#") {
                read_dinput(&path)
            } else if path.starts_with(r"\\?\hid#vid_2dc8&pid_310b&mi_") {
                read_receiver(&path)
            } else {
                continue;
            };
            state = Self::Connected(battery);
            if battery.is_some() {
                break;
            }
        }
        state
    }
}

fn read_dinput(path: &str) -> Option<Battery> {
    let file = open(path, false)?;
    let mut report = [0; 128];
    for _ in 0..4 {
        let n = transfer(&file, &mut report, false)?;
        if let Some(b) = decode_hid(&report[..n]) {
            return Some(b);
        }
    }
    None
}

fn sample() -> PadState {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
    unsafe {
        let mut guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);
        let mut len = 0;
        let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
        if CM_Get_Device_Interface_List_SizeW(&mut len, &guid, null(), flags) != CR_SUCCESS
            || len == 0
        {
            return PadState::Absent;
        }
        let mut paths = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(&guid, null(), paths.as_mut_ptr(), len, flags)
            != CR_SUCCESS
        {
            return PadState::Absent;
        }
        PadState::from_paths(paths.split(|c| *c == 0).filter(|p| !p.is_empty()))
    }
}
fn open(path: &str, write: bool) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(write)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .open(path)
        .ok()
}

fn read_receiver(path: &str) -> Option<Battery> {
    let _receiver = gamepad::RECEIVER_IO
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Only send status queries to the vendor collection, never keyboard or game input.
    let file = open(path, true)?;
    let mut caps: HIDP_CAPS = unsafe { std::mem::zeroed() };
    unsafe {
        let mut data = 0;
        if HidD_GetPreparsedData(file.as_raw_handle(), &mut data) == 0 {
            return None;
        }
        let status = HidP_GetCaps(data, &mut caps);
        HidD_FreePreparsedData(data);
        if status != HIDP_STATUS_SUCCESS
            || !matches!(caps.UsagePage, 0xff7a | 0xffa0)
            || caps.Usage != 1
            || caps.InputReportByteLength != 64
            || caps.OutputReportByteLength != 64
        {
            return None;
        }
    }
    if query(&file, 0x20)? == 0 {
        return None;
    }
    receiver_level(query(&file, 0x21)?)
}

fn receiver_level(raw: u8) -> Option<Battery> {
    let percent = raw & 127;
    (1..=100).contains(&percent).then_some(Battery {
        percent,
        charging: raw & 128 != 0,
    })
}

fn response(packet: &[u8], cmd: u8) -> Option<u8> {
    if !packet.starts_with(&[2, 4, 4, 0, cmd, 1]) {
        return None;
    }
    packet.get(18).copied()
}

fn query(file: &File, cmd: u8) -> Option<u8> {
    let mut packet = [0; 64];
    packet[..4].copy_from_slice(&[0x81, 4, cmd, 1]);
    if cmd == 0x21 {
        packet[6] = 6
    }
    if transfer(file, &mut packet, true)? != 64 {
        return None;
    }
    for _ in 0..5 {
        let n = transfer(file, &mut packet, false)?;
        if let Some(value) = response(&packet[..n], cmd) {
            return Some(value);
        }
    }
    None
}

fn transfer(file: &File, report: &mut [u8], write: bool) -> Option<usize> {
    use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, GetLastError};
    use windows_sys::Win32::System::IO::{
        CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
    };
    unsafe {
        let handle = file.as_raw_handle();
        let mut io: OVERLAPPED = std::mem::zeroed();

        let mut bytes = 0;
        // Only one read on this private handle, so the handle itself is the wait object.
        let ok = if write {
            WriteFile(
                handle,
                report.as_ptr(),
                report.len() as u32,
                &mut bytes,
                &mut io,
            )
        } else {
            ReadFile(
                handle,
                report.as_mut_ptr(),
                report.len() as u32,
                &mut bytes,
                &mut io,
            )
        };
        if ok == 0 {
            if GetLastError() != ERROR_IO_PENDING {
                return None;
            }
            if GetOverlappedResultEx(handle, &io, &mut bytes, 250, 0) == 0 {
                CancelIoEx(handle, &io);
                // Wait for cancellation before releasing the stack buffers.
                GetOverlappedResult(handle, &io, &mut bytes, 1);
                return None;
            }
        }
        Some(bytes as usize)
    }
}

pub struct Watch {
    wake: Sender<()>,
    pub updates: Receiver<PadState>,
}

impl Watch {
    pub fn refresh(&self) {
        let _ = self.wake.send(());
    }
    pub fn start(shared: std::sync::Arc<gamepad::SharedState>) -> Option<Self> {
        Self::with_reader(move || {
            // Poll only the in-memory bridge at UI speed. Keep USB queries slow.
            let current = {
                let s = shared.status.lock().unwrap();
                s.battery_pct.map(|percent| Battery {
                    percent,
                    charging: s.charging,
                })
            };
            if let Some(b) = current {
                return (PadState::Connected(Some(b)), Duration::from_millis(300));
            }
            let state = sample();
            (
                state,
                Duration::from_secs(if state.battery().is_some() { 5 } else { 2 }),
            )
        })
    }

    fn with_reader(
        mut read: impl FnMut() -> (PadState, Duration) + Send + 'static,
    ) -> Option<Self> {
        let (wake, requests) = mpsc::channel();
        let (tx, updates) = mpsc::channel();
        thread::Builder::new()
            .name("gamepad-battery".into())
            .spawn(move || {
                let mut previous = PadState::Absent;
                loop {
                    let (current, delay) = read();
                    if current != previous && tx.send(current).is_err() {
                        break;
                    }
                    previous = current;

                    if requests.recv_timeout(delay) == Err(mpsc::RecvTimeoutError::Disconnected) {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { wake, updates })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receiver_is_distinct_from_absence_and_never_implies_power() {
        let path: Vec<_> = r"\\?\HID#VID_2DC8&PID_6013&MI_00#test"
            .encode_utf16()
            .collect();
        assert_eq!(
            PadState::from_paths(std::iter::once(path.as_slice())),
            PadState::Receiver
        );
        assert_eq!(PadState::from_paths(std::iter::empty()), PadState::Absent);
        assert_eq!(PadState::Receiver.battery(), None);
    }
    #[test]
    fn charging_can_change_at_constant_full_level() {
        for charging in [false, true, false] {
            let mut packet = [0u8; 34];
            packet[0] = 1;
            packet[14] = 100 | (u8::from(charging) << 7);
            let expected = Some(Battery {
                percent: 100,
                charging,
            });
            assert_eq!(decode_hid(&packet), expected);
            assert_eq!(receiver_level(packet[14]), expected);
        }
    }
    #[test]
    fn reads_dinput_charging_bit() {
        let mut packet = [0u8; 15];
        packet[0] = 1;
        packet[14] = 0x80 | 73;
        assert_eq!(
            decode_hid(&packet),
            Some(Battery {
                percent: 73,
                charging: true
            })
        );
        assert_eq!(decode_hid(&packet[..14]), None);
        packet[0] = 9;
        assert_eq!(decode_hid(&packet), None);
    }

    #[test]
    fn checks_reply_type_and_size() {
        let mut packet = [0; 64];
        packet[..6].copy_from_slice(&[2, 4, 4, 0, 0x21, 1]);
        packet[18] = 78;
        assert_eq!(response(&packet, 0x21), Some(78));
        assert_eq!(response(&packet, 0x20), None);
        assert_eq!(response(&packet[..18], 0x21), None);
    }
    #[test]
    fn reconnect_republishes_the_same_charge() {
        let full = Some(Battery {
            percent: 100,
            charging: false,
        });
        let states = [
            PadState::Connected(full),
            PadState::Receiver,
            PadState::Connected(full),
            PadState::Absent,
        ];
        let mut readings = states.into_iter();
        let watch = Watch::with_reader(move || {
            (readings.next().unwrap_or_default(), Duration::from_secs(5))
        })
        .unwrap();
        for expected in states {
            assert_eq!(
                watch.updates.recv_timeout(Duration::from_secs(1)).unwrap(),
                expected
            );
            watch.refresh();
        }
    }

    #[test]
    #[ignore = "requires only the 8BitDo receiver with controller docked or off"]
    fn live_receiver_without_controller() {
        assert_eq!(sample(), PadState::Receiver);
    }

    #[test]
    #[ignore = "requires a connected controller"]
    fn live_battery() {
        println!("{:?}", sample().battery().expect("no live battery reading"));
    }
}
