use super::*;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    },
    System::{
        Threading::{CreateEventW, WaitForSingleObject},
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
    },
};

pub(super) struct Port(OwnedHandle);

impl Port {
    pub fn open() -> Result<Self, String> {
        let dev = crate::hid::find_config_interface()
            .ok_or("Подключи один Ultimate 2 Wireless в XInput и нажми «Прочитать».")?;
        unsafe {
            let h = CreateFileW(
                dev.path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                return Err("Нет доступа к RGB. Закрой Ultimate Software V2.".into());
            }
            let mut port = Self(OwnedHandle::from_raw_handle(h));
            let info = port.exchange(frame(0x100, 0, 0, 0, &[]))?;
            if !matches!(word(&info, 22), 0x6012 | 0x6013) {
                return Err("Модель геймпада не поддерживается".into());
            }
            Ok(port)
        }
    }
    fn transfer(&self, buf: &mut Packet, write: bool, timeout: u32) -> Result<(), String> {
        unsafe {
            let h = self.0.as_raw_handle();
            let event = CreateEventW(null(), 1, 0, null());
            if event.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let _event = OwnedHandle::from_raw_handle(event);
            let mut op: OVERLAPPED = std::mem::zeroed();
            op.hEvent = event;
            let ok = if write {
                WriteFile(h, buf.as_ptr(), 64, null_mut(), &mut op)
            } else {
                ReadFile(h, buf.as_mut_ptr(), 64, null_mut(), &mut op)
            };
            let mut size = 0;
            if ok == 0 {
                if GetLastError() != ERROR_IO_PENDING {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                if WaitForSingleObject(event, timeout) != WAIT_OBJECT_0 {
                    CancelIoEx(h, &op);
                    // Keep the buffer and OVERLAPPED alive until cancellation completes.
                    GetOverlappedResult(h, &op, &mut size, 1);
                    return Err("Геймпад не ответил вовремя. Прочитай данные заново.".into());
                }
            }
            if GetOverlappedResult(h, &op, &mut size, 1) == 0 || size != 64 {
                return Err("Связь с геймпадом прервана".into());
            }
            Ok(())
        }
    }
}

impl Link for Port {
    fn exchange(&mut self, mut p: Packet) -> Result<Packet, String> {
        self.transfer(&mut p, true, 900)?;
        let mut r = [0; 64];
        let cmd = word(&p, 2);
        let timeout = if matches!(cmd, 6 | 0x104) { 4000 } else { 1200 };
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout);
        loop {
            let remaining = deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_millis() as u32;
            if remaining == 0 {
                return Err(format!("Нет подтверждения команды {cmd:#06x}"));
            }
            self.transfer(&mut r, false, remaining)
                .map_err(|e| format!("{e} (команда {cmd:#06x})"))?;
            if r[..4] == [2, 4, 4, 0] && r[4..6] == p[2..4] && (cmd != 2 || r[14..18] == p[14..18])
            {
                return Ok(r);
            }
        }
    }
}
