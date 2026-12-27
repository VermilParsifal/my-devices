use super::*;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::sync::mpsc;
use windows_sys::Win32::UI::{Input::*, WindowsAndMessaging::*};
use windows_sys::core::w;

#[derive(Default)]
pub(super) struct Meter {
    pending: Option<mpsc::Receiver<Result<u32, &'static str>>>,
    result: Option<Result<u32, &'static str>>,
}

impl Meter {
    pub fn show(&mut self, ui: &mut Ui) {
        ui.add_space(8.);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(rx) = &self.pending {
                match rx.try_recv() {
                    Ok(v) => {
                        self.result = Some(v);
                        self.pending = None;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.pending = None;
                        self.result = Some(Err("Замер прерван"));
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        ui.ctx().request_repaint_after(Duration::from_millis(150))
                    }
                }
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        self.pending.is_none(),
                        egui::Button::new("Измерить частоту"),
                    )
                    .clicked()
                {
                    let (tx, rx) = mpsc::channel();
                    self.pending = Some(rx);
                    self.result = None;
                    std::thread::spawn(move || {
                        let _ = tx.send(measure());
                    });
                    ui.ctx().request_repaint();
                }
                if self.pending.is_some() {
                    ui.spinner();
                    ui.label("Двигай мышью по кругу 5 секунд");
                } else if let Some(result) = self.result {
                    match result {
                        Ok(hz) => ui.colored_label(READY, format!("Пик за 0,5 с · {hz} Гц")),
                        Err(e) => ui.colored_label(SUN, e),
                    };
                }
            });
            ui.small("Оставь окно активным. Windows может занижать частоту в фоне.");
        });
    }
}

// Only count non-zero motion from this receiver. Do not store coordinates or clicks.
fn pulsar(handle: windows_sys::Win32::Foundation::HANDLE) -> bool {
    let mut path = [0u16; 512];
    let mut n = path.len() as u32;
    let len = unsafe {
        GetRawInputDeviceInfoW(handle, RIDI_DEVICENAME, path.as_mut_ptr().cast(), &mut n)
    };
    (len as usize) < path.len()
        && String::from_utf16_lossy(&path[..len as usize])
            .to_ascii_lowercase()
            .starts_with(r"\\?\hid#vid_258a&pid_002f&mi_00")
}

fn measure() -> Result<u32, &'static str> {
    const ERROR: &str = "Не удалось запустить замер";
    unsafe {
        let size = size_of::<RAWINPUTDEVICE>() as u32;
        let mut registered: [RAWINPUTDEVICE; 32] = zeroed();
        let mut len = registered.len() as u32;
        let used = GetRegisteredRawInputDevices(registered.as_mut_ptr(), &mut len, size);
        if used as usize > registered.len() {
            return Err(ERROR);
        }
        let old = registered[..used as usize]
            .iter()
            .find(|d| d.usUsagePage == 1 && d.usUsage == 2)
            .copied();
        let hwnd = CreateWindowExW(
            0,
            w!("STATIC"),
            w!(""),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null_mut(),
        );
        if hwnd.is_null() {
            return Err(ERROR);
        }
        let mut device = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        if RegisterRawInputDevices(&device, 1, size) == 0 {
            DestroyWindow(hwnd);
            return Err(ERROR);
        }
        let mut start = Instant::now();
        let end = start + Duration::from_secs(5);
        let mut peak = 0;
        let mut reports = 0u32;
        let mut last = null_mut();
        let mut valid = false;
        let mut msg: MSG = zeroed();
        while Instant::now() < end {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 25, QS_RAWINPUT);
            while PeekMessageW(&mut msg, hwnd, WM_INPUT, WM_INPUT, PM_REMOVE) != 0 {
                let mut raw: RAWINPUT = zeroed();
                let mut bytes = size_of::<RAWINPUT>() as u32;
                if GetRawInputData(
                    msg.lParam as HRAWINPUT,
                    RID_INPUT,
                    (&mut raw as *mut RAWINPUT).cast(),
                    &mut bytes,
                    size_of::<RAWINPUTHEADER>() as u32,
                ) != u32::MAX
                    && raw.header.dwType == RIM_TYPEMOUSE
                {
                    if raw.header.hDevice != last {
                        last = raw.header.hDevice;
                        valid = pulsar(last);
                    }
                    if valid && (raw.data.mouse.lLastX != 0 || raw.data.mouse.lLastY != 0) {
                        reports += 1;
                    }
                }
                DispatchMessageW(&msg);
            }
            let elapsed = start.elapsed();
            if elapsed >= Duration::from_millis(500) {
                peak = peak.max((reports as f64 / elapsed.as_secs_f64()).round() as u32);
                reports = 0;
                start = Instant::now();
            }
        }
        device.dwFlags = RIDEV_REMOVE;
        device.hwndTarget = null_mut();
        // Raw Input registrations are process-wide. Restore winit's target.
        let restore = old.unwrap_or(device);
        let restored = RegisterRawInputDevices(&restore, 1, size);
        DestroyWindow(hwnd);
        if restored == 0 {
            return Err("Не удалось восстановить регистрацию мыши");
        }
        if peak < 10 {
            Err("Мало движения, повтори замер")
        } else {
            Ok(peak)
        }
    }
}

#[test]
#[ignore = "requires a Pulsar receiver and continuous motion"]
fn live_rate() {
    println!("{:?}", measure());
}
