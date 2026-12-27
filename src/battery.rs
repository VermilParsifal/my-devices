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

fn sample() -> Option<Battery> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
    unsafe {
        let mut guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);
        let mut len = 0;
        let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
        if CM_Get_Device_Interface_List_SizeW(&mut len, &guid, null(), flags) != CR_SUCCESS
            || len == 0
        {
            return None;
        }
        let mut paths = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(&guid, null(), paths.as_mut_ptr(), len, flags)
            != CR_SUCCESS
        {
            return None;
        }
        paths
            .split(|c| *c == 0)
            .filter(|p| !p.is_empty())
            .find_map(|p| {
                let path = String::from_utf16_lossy(p).to_ascii_lowercase();
                if path.starts_with(r"\\?\hid#vid_2dc8&pid_6012#") {
                    let file = open(&path, false)?;
                    let mut report = [0; 128];
                    for _ in 0..4 {
                        let n = transfer(&file, &mut report, false)?;
                        if let Some(b) = decode_hid(&report[..n]) {
                            return Some(b);
                        }
                    }
                } else if path.starts_with(r"\\?\hid#vid_2dc8&pid_310b&mi_") {
                    return read_receiver(&path);
                }
                None
            })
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
    let raw = query(&file, 0x21)?;
    let percent = raw & 127;
    (1..=100).contains(&percent).then_some(Battery {
        percent,
        charging: raw & 128 != 0 && percent < 100,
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
    pub updates: Receiver<Option<Battery>>,
}

impl Watch {
    pub fn refresh(&self) {
        let _ = self.wake.send(());
    }
    pub fn start(shared: std::sync::Arc<gamepad::SharedState>) -> Option<Self> {
        Self::with_reader(move || {
            let status = shared.snapshot();
            status
                .battery_pct
                .map(|percent| Battery {
                    percent,
                    charging: status.charging,
                })
                .or_else(sample)
        })
    }

    fn with_reader(mut read: impl FnMut() -> Option<Battery> + Send + 'static) -> Option<Self> {
        let (wake, requests) = mpsc::channel();
        let (tx, updates) = mpsc::channel();
        thread::Builder::new()
            .name("gamepad-battery".into())
            .spawn(move || {
                let mut previous = None;
                loop {
                    let current = read();
                    if current != previous && tx.send(current).is_err() {
                        break;
                    }
                    previous = current;
                    let delay = if current.is_some() { 5 } else { 2 };
                    if requests.recv_timeout(Duration::from_secs(delay))
                        == Err(mpsc::RecvTimeoutError::Disconnected)
                    {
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
        let mut readings = [full, None, full].into_iter();
        let watch = Watch::with_reader(move || readings.next().unwrap_or(None)).unwrap();
        for expected in [full, None, full] {
            assert_eq!(
                watch.updates.recv_timeout(Duration::from_secs(1)).unwrap(),
                expected
            );
            watch.refresh();
        }
    }

    #[test]
    #[ignore = "requires a connected controller"]
    fn live_battery() {
        println!("{:?}", sample().expect("no live battery reading"));
    }
}
