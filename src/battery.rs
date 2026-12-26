use std::fs::OpenOptions;

use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::ptr::null;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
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

fn read_dinput() -> Option<Battery> {
    use windows_sys::Win32::Devices::{
        DeviceAndDriverInstallation::*, HumanInterfaceDevice::HidD_GetHidGuid,
    };
    use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, GetLastError};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, ReadFile};
    use windows_sys::Win32::System::IO::{
        CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
    };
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
        let path = paths
            .split(|c| *c == 0)
            .map(String::from_utf16_lossy)
            .find(|s| {
                s.to_ascii_lowercase()
                    .starts_with(r"\\?\hid#vid_2dc8&pid_6012#")
            })?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)
            .ok()?;
        let handle = file.as_raw_handle();
        let mut io: OVERLAPPED = std::mem::zeroed();
        let mut report = [0u8; 128];
        let mut bytes = 0;
        // Only one read on this private handle, so the handle itself is the wait object.
        if ReadFile(
            handle,
            report.as_mut_ptr(),
            report.len() as u32,
            &mut bytes,
            &mut io,
        ) == 0
        {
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
        decode_hid(&report[..bytes as usize])
    }
}

pub struct Watch {
    _stop: Sender<()>,
    pub updates: Receiver<Option<Battery>>,
}

impl Watch {
    pub fn start() -> Option<Self> {
        let (stop, quit) = mpsc::channel();
        let (tx, updates) = mpsc::channel();
        thread::Builder::new()
            .name("gamepad-battery".into())
            .spawn(move || {
                let mut previous = None;
                loop {
                    let current = read_dinput();
                    if current != previous && tx.send(current).is_err() {
                        break;
                    }
                    previous = current;
                    if quit.recv_timeout(Duration::from_secs(5))
                        != Err(mpsc::RecvTimeoutError::Timeout)
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            _stop: stop,
            updates,
        })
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
    #[ignore = "requires a connected controller"]
    fn live_battery() {
        println!("{:?}", read_dinput().expect("no live battery reading"));
    }
}
