//! AKP153R v1. Reference: 4ndv/mirajazz examples/akp153r.rs.
//! Windows includes an extra byte for the unnumbered HID report.
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr::null,
};
use windows_sys::Win32::{
    Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*},
    Foundation::*,
    Storage::FileSystem::*,
    System::{IO::*, Threading::*},
};

const KEYS: [u8; 18] = [
    13, 10, 7, 4, 1, 16, 14, 11, 8, 5, 2, 17, 15, 12, 9, 6, 3, 18,
];
fn input(packet: &[u8]) -> Option<usize> {
    if !packet.starts_with(b"\0ACK\0\0OK") {
        return None;
    }
    let key = *packet.get(10)?;
    KEYS.iter().position(|&x| x == key).filter(|k| k % 6 != 5)
}
fn path() -> io::Result<String> {
    unsafe {
        let mut guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);
        let mut n = 0;
        let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
        if CM_Get_Device_Interface_List_SizeW(&mut n, &guid, null(), flags) != CR_SUCCESS || n == 0
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut buf = vec![0; n as usize];
        if CM_Get_Device_Interface_ListW(&guid, null(), buf.as_mut_ptr(), n, flags) != CR_SUCCESS {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut found = buf
            .split(|&c| c == 0)
            .map(|p| String::from_utf16_lossy(p).to_ascii_lowercase())
            .filter(|s| s.starts_with(r"\\?\hid#vid_0300&pid_1020#"));
        let path = found.next().ok_or(io::ErrorKind::NotFound)?;
        if found.next().is_some() {
            return Err(io::Error::other("Подключено несколько AKP153R"));
        }
        Ok(path)
    }
}

pub(super) struct Pad {
    writer: File,
    reader: File,
    event: HANDLE,
}
impl Drop for Pad {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.event);
        }
    }
}
impl Pad {
    pub fn firmware(&self) -> String {
        let mut b = [0u8; 513];
        if unsafe { HidD_GetInputReport(self.writer.as_raw_handle(), b.as_mut_ptr().cast(), 513) }
            == 0
        {
            return String::new();
        }
        String::from_utf8_lossy(b[1..].split(|&v| v == 0).next().unwrap_or_default())
            .chars()
            .filter(char::is_ascii_graphic)
            .take(32)
            .collect()
    }
    pub fn connect() -> io::Result<Self> {
        let path = path()?;
        let writer = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        let reader = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)?;
        unsafe {
            let mut data = 0;
            if HidD_GetPreparsedData(reader.as_raw_handle(), &mut data) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut caps = std::mem::zeroed();
            let status = HidP_GetCaps(data, &mut caps);
            HidD_FreePreparsedData(data);
            if status != HIDP_STATUS_SUCCESS
                || (
                    caps.UsagePage,
                    caps.Usage,
                    caps.InputReportByteLength,
                    caps.OutputReportByteLength,
                ) != (0xffa0, 1, 513, 513)
            {
                return Err(io::Error::other("Другая ревизия AKP153R"));
            }
            let event = CreateEventW(null(), 1, 0, null());
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut pad = Self {
                writer,
                reader,
                event,
            };
            pad.cmd(b"DIS")?;
            // DIS alone leaves white gaps between slots on V2.293S.
            pad.cmd(b"CLE\0\0\0\xff")?;
            pad.cmd(b"STP")?;
            Ok(pad)
        }
    }
    fn packet(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        let mut buf = [0; 513];
        let mut dst = &mut buf[1..];
        for p in parts {
            dst.write_all(p)?
        }
        if self.writer.write(&buf)? != 513 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(())
    }
    pub fn cmd(&mut self, cmd: &[u8]) -> io::Result<()> {
        self.packet(&[b"CRT\0\0", cmd])
    }
    pub fn draw(&mut self, index: usize, jpg: &[u8]) -> io::Result<()> {
        let len = u16::try_from(jpg.len()).map_err(|_| io::ErrorKind::InvalidData)?;
        self.packet(&[b"CRT\0\0BAT\0\0", &len.to_be_bytes(), &[KEYS[index]]])?;
        for block in jpg.chunks(512) {
            self.packet(&[block])?
        }
        Ok(())
    }
    pub fn read(&self) -> io::Result<Option<usize>> {
        unsafe {
            let mut buf = [0; 513];
            let mut op: OVERLAPPED = std::mem::zeroed();
            op.hEvent = self.event;
            let h = self.reader.as_raw_handle();
            let mut n = 0;
            if ReadFile(h, buf.as_mut_ptr(), 513, &mut n, &mut op) == 0 {
                if GetLastError() != ERROR_IO_PENDING {
                    return Err(io::Error::last_os_error());
                }
                if WaitForSingleObject(self.event, 80) != WAIT_OBJECT_0 {
                    CancelIoEx(h, &op);
                }
                // Always drain cancellation before dropping op and buf.
                if GetOverlappedResult(h, &op, &mut n, 1) == 0 {
                    if GetLastError() == ERROR_OPERATION_ABORTED {
                        return Ok(None);
                    }
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(input(&buf[..n as usize]))
        }
    }
}
#[test]
fn positions() {
    for i in 0..18 {
        let mut p = *b"\0ACK\0\0OK\0\0\0";
        p[10] = KEYS[i];
        assert_eq!(input(&p), (i % 6 != 5).then_some(i));
    }
    assert_eq!(input(b"\0ACK\0\0OK"), None);
}

#[test]
fn stream_dock_ordinals_match_physical_keys() {
    // The five button columns in a Stream Dock manifest enumerate hardware
    // IDs, top to bottom from the right. Display slots are a separate column.
    for row in 0..3 {
        for col in 0..5 {
            let id = 1 + row * 5 + col;
            let cell = (id - 1) % 3 * 6 + 4 - (id - 1) / 3;
            assert_eq!(KEYS[cell], id as u8);
            let mut packet = *b"\0ACK\0\0OK\0\0\0";
            packet[10] = id as u8;
            assert_eq!(input(&packet), Some(cell));
        }
        assert_eq!(KEYS[row * 6 + 5], 16 + row as u8);
    }
}
