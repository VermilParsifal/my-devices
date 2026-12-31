use super::osd;
// AKP153R v1. Reference: 4ndv/mirajazz examples/akp153r.rs.
// Windows includes an extra byte for the unnumbered HID report.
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

pub(super) const STRIP_EDGES: [u16; 5] = [0, 101, 203, 304, 406];
// Keep the upper portrait area intact, and align internal cuts to JPEG blocks.
pub(super) const GIF_EDGES: [u16; 6] = [0, 64, 160, 256, 336, 406];
const KEYS: [u8; 18] = [
    13, 10, 7, 4, 1, 16, 14, 11, 8, 5, 2, 17, 15, 12, 9, 6, 3, 18,
];
pub(super) fn button_origin(i: usize) -> Option<(u16, u16)> {
    if i >= 18 || i % 6 == 5 {
        return None;
    }
    Some((49 + 149 * (i / 6) as u16, 738 - 148 * (i % 6) as u16))
}
fn input(packet: &[u8]) -> Option<usize> {
    if !packet.starts_with(b"\0ACK\0\0OK") {
        return None;
    }
    let key = *packet.get(10)?;
    KEYS.iter().position(|&x| x == key).filter(|k| k % 6 != 5)
}
pub(super) fn path() -> io::Result<String> {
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
            .filter(|s| {
                s.starts_with(r"\\?\hid#vid_1209&pid_0001#")
                    || s.starts_with(r"\\?\hid#vid_0300&pid_1020#")
            });
        let path = found.next().ok_or(io::ErrorKind::NotFound)?;
        if found.next().is_some() {
            return Err(io::Error::other("Подключено несколько AKP153R"));
        }
        Ok(path)
    }
}

// 293S decodes after the final JPEG report. The USB write itself can
// finish before the panel is ready. Keep the 512-byte payload contiguous.
fn draw_interval(width: u16, height: u16) -> std::time::Duration {
    std::time::Duration::from_micros(8500 + u64::from(width) * u64::from(height) * 4)
}

#[test]
fn draw_budget_tracks_area() {
    assert_eq!(draw_interval(102, 85).as_micros(), 43180);
    assert_eq!(draw_interval(85, 85).as_micros(), 37400);
    assert!(draw_interval(8, 8) < draw_interval(85, 85));
}

pub(super) struct Pad {
    pub osd: Option<osd::State>,
    version: String,
    edges: Edges,
    read_idle: bool,
    writer: File,
    reader: File,
    event: HANDLE,
    timer: HANDLE,
    next_write: Option<std::time::Instant>,
}
impl Drop for Pad {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.event);
            if !self.timer.is_null() {
                CloseHandle(self.timer);
            }
        }
    }
}
impl Pad {
    pub fn firmware(&self) -> String {
        if self.osd.is_some() {
            return self.version.clone();
        }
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
        let custom = path.contains("vid_1209&pid_0001");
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
                ) != if custom {
                    (0xff00, 1, 19, 1024)
                } else {
                    (0xffa0, 1, 513, 513)
                }
            {
                return Err(io::Error::other("Другая ревизия AKP153R"));
            }
            let mut version = String::new();
            let mut osd = None;
            if custom {
                let mut feature = [0u8; 32];
                feature[0] = 3;
                if caps.FeatureReportByteLength != 32
                    || HidD_GetFeature(reader.as_raw_handle(), feature.as_mut_ptr().cast(), 32) == 0
                {
                    return Err(io::Error::other("OSD1 недоступен"));
                }
                version = osd::version(&feature)?;
                osd = Some(osd::State::from_feature(&feature));
            }
            let event = CreateEventW(null(), 1, 0, null());
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut pad = Self {
                version,
                edges: Default::default(),
                read_idle: false,
                osd,
                writer,
                reader,
                event,
                timer: std::ptr::null_mut(),
                next_write: None,
            };
            if custom {
                osd::send(
                    &mut pad.writer,
                    &[1, 0, 0, 0, 0, 3, 0, 0, 0, 0, 224, 1, 86, 3, 0, 0],
                )?;
                return Ok(pad);
            }
            pad.cmd(b"DIS")?;
            // DIS alone leaves white gaps between slots on V2.293S.
            pad.cmd(b"CLE\0\0\0\xff")?;
            pad.cmd(b"STP")?;
            Ok(pad)
        }
    }
    fn packet(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        // A key can wake the reader early. Dispatch it immediately, but keep
        // the remaining decoder interval before the next output report.
        if let Some(deadline) = self.next_write.take() {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if !remaining.is_zero() {
                std::thread::sleep(remaining);
            }
        }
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
    pub fn osd_batch(&mut self, mut data: Vec<u8>, present: bool) -> io::Result<u64> {
        let state = self
            .osd
            .as_mut()
            .filter(|s| s.cache_supported)
            .ok_or(io::ErrorKind::InvalidInput)?;
        if present {
            state.append_fence(&mut data);
        }
        osd::send(&mut self.writer, &data)?;
        Ok(data.len().div_ceil(1021) as u64)
    }
    pub fn cmd(&mut self, cmd: &[u8]) -> io::Result<()> {
        if let Some(state) = &mut self.osd {
            return match cmd {
                [b'L', b'I', b'G', 0, 0, n] => osd::send(&mut self.writer, &[8, *n]),
                b"STP" => {
                    let mut data = Vec::new();
                    state.append_fence(&mut data);
                    osd::send(&mut self.writer, &data)
                }
                b"HAN" | b"CONNECT" => Ok(()),
                _ => Err(io::ErrorKind::InvalidInput.into()),
            };
        }
        self.packet(&[b"CRT\0\0", cmd])
    }
    // V2.293S.00.003 draws directly onto the visible frame. STP would erase it.
    pub fn direct(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        jpg: &[u8],
    ) -> io::Result<u64> {
        if self.osd.is_some()
            || jpg.is_empty()
            || width == 0
            || width > 102
            || height == 0
            || height > 85
            || x > 480 - width
            || y > 854 - height
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let len = u16::try_from(jpg.len()).map_err(|_| io::ErrorKind::InvalidData)?;
        self.packet(&[
            b"CRT\0\0DRA\0\0",
            &len.to_be_bytes(),
            &[1],
            &width.to_be_bytes(),
            &height.to_be_bytes(),
            &x.to_be_bytes(),
            &y.to_be_bytes(),
        ])?;
        for block in jpg.chunks(512) {
            self.packet(&[block])?;
        }
        self.next_write = Some(std::time::Instant::now() + draw_interval(width, height));
        Ok(1 + jpg.len().div_ceil(512) as u64)
    }
    pub fn draw(&mut self, index: usize, jpg: &[u8]) -> io::Result<()> {
        if self.osd.is_some() {
            return osd::send(&mut self.writer, jpg);
        }
        let len = u16::try_from(jpg.len()).map_err(|_| io::ErrorKind::InvalidData)?;
        self.packet(&[b"CRT\0\0BAT\0\0", &len.to_be_bytes(), &[KEYS[index]]])?;
        for block in jpg.chunks(512) {
            self.packet(&[block])?
        }
        Ok(())
    }
    pub fn releases(&mut self) -> u32 {
        self.osd.as_mut().map_or_else(
            || std::mem::take(&mut self.edges.up),
            |o| std::mem::take(&mut o.released),
        )
    }
    // An OSD1 fence acknowledges the restored frame and all earlier reports.
    // On native firmware wait for the read queue to actually run dry.
    pub fn input_drained(&self) -> bool {
        self.osd
            .as_ref()
            .map_or(self.read_idle, |s| s.deadline.is_none())
    }
    pub fn read(&mut self, drawing: bool, animated: bool) -> io::Result<Option<usize>> {
        self.read_idle = false;
        unsafe {
            if self
                .osd
                .as_ref()
                .and_then(|s| s.deadline)
                .is_some_and(|d| std::time::Instant::now() >= d)
            {
                return Err(io::Error::other("OSD1 не подтвердил вывод кадра"));
            }
            if let Some(k) = self.osd.as_mut().and_then(osd::State::take) {
                return Ok(Some(k));
            }
            let mut buf = [0; 513];
            let mut op: OVERLAPPED = std::mem::zeroed();
            op.hEvent = self.event;
            let h = self.reader.as_raw_handle();
            let mut n = 0;
            if ReadFile(
                h,
                buf.as_mut_ptr(),
                if self.osd.is_some() { 19 } else { 513 },
                &mut n,
                &mut op,
            ) == 0
            {
                if GetLastError() != ERROR_IO_PENDING {
                    return Err(io::Error::last_os_error());
                }
                let timeout = if drawing {
                    0
                } else if animated {
                    4
                } else {
                    80
                };
                let wait = match self.next_write {
                    Some(deadline) => {
                        let left = deadline.saturating_duration_since(std::time::Instant::now());
                        if self.timer.is_null() {
                            self.timer = CreateWaitableTimerExW(
                                null(),
                                null(),
                                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                                TIMER_ALL_ACCESS,
                            );
                        }
                        let due = -((left.as_nanos() / 100).max(1) as i64);
                        if left.is_zero() {
                            WaitForSingleObject(self.event, 0)
                        } else if !self.timer.is_null()
                            && SetWaitableTimer(self.timer, &due, 0, None, null(), 0) != 0
                        {
                            WaitForMultipleObjects(2, [self.event, self.timer].as_ptr(), 0, 100)
                        } else {
                            WaitForSingleObject(self.event, left.as_millis() as u32 + 1)
                        }
                    }
                    None => WaitForSingleObject(self.event, timeout),
                };
                // A completed wait no longer constrains idle polling.
                if self
                    .next_write
                    .is_some_and(|t| std::time::Instant::now() >= t)
                {
                    self.next_write = None;
                }
                if wait != WAIT_OBJECT_0 {
                    CancelIoEx(h, &op);
                }
                // Always drain cancellation before dropping op and buf.
                if GetOverlappedResult(h, &op, &mut n, 1) == 0 {
                    if GetLastError() == ERROR_OPERATION_ABORTED {
                        self.read_idle = true;
                        return Ok(None);
                    }
                    return Err(io::Error::last_os_error());
                }
            }
            if let Some(state) = &mut self.osd {
                return state.process(&buf[..n as usize]);
            }
            Ok(self.edges.process(&buf[..n as usize]))
        }
    }
}
#[test]
fn direct_button_coordinates_match_bat() {
    for (row, x) in [49, 198, 347].into_iter().enumerate() {
        for (col, y) in [738, 590, 442, 294, 146].into_iter().enumerate() {
            assert_eq!(button_origin(6 * row + col), Some((x, y)));
        }
        assert_eq!(button_origin(6 * row + 5), None);
    }
    assert_eq!(button_origin(18), None);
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

#[derive(Default)]
struct Edges {
    held: u32,
    up: u32,
    dual: bool,
}
impl Edges {
    fn process(&mut self, packet: &[u8]) -> Option<usize> {
        let i = input(packet)?;
        let mask = 1 << i;
        // Older reports only identify the key. Dual-edge 293S adds a state byte.
        match packet.get(11) {
            Some(1) => {
                self.dual = true;
                if self.held & mask != 0 {
                    return None;
                }
                self.held |= mask;
                Some(i)
            }
            Some(0) if self.dual => {
                self.held &= !mask;
                self.up |= mask;
                None
            }
            _ => Some(i),
        }
    }
}
#[test]
fn native_edges() {
    let mut e = Edges::default();
    let mut p = [0; 12];
    p[..8].copy_from_slice(b"\0ACK\0\0OK");
    p[10] = 13;
    assert_eq!(e.process(&p), Some(0));
    p[11] = 1;
    assert_eq!(e.process(&p), Some(0));
    p[11] = 0;
    assert_eq!(e.process(&p), None);
    assert_eq!(e.up, 1);
}
