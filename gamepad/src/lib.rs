mod actions;
mod bindings;
mod bridge;
mod config;
mod controller;
mod discord;
mod drivers;
mod gui;
mod hid;
mod lighting;
mod motors;
mod msi;
pub use msi::{msi_state, MsiState, msi_input};
pub use controller::draw_gc30;
mod nvidia;

pub use bridge::{BridgePhase, SharedState};
pub use gui::{Gamepad, Shortcut};

/// A clear charging bit does not tell us whether the USB cable is present.
pub fn charge_label(percent: u8, charging: bool) -> String {
    match (percent, charging) {
        (_, true) => format!("Заряд {percent}% · Заряжается"),
        (100, false) => "100% · Полный заряд".into(),
        (_, false) => format!("Заряд {percent}% · Не заряжается"),
    }
}

#[test]
fn full_charge_without_a_power_flag_does_not_imply_a_cable() {
    assert_eq!(charge_label(100, false), "100% · Полный заряд");
    assert_eq!(charge_label(100, true), "Заряд 100% · Заряжается");
}

use std::sync::Arc;
// Battery and profile commands share the receiver's HID reply queue.
pub static RECEIVER_IO: std::sync::Mutex<()> = std::sync::Mutex::new(());
use windows_sys::core::w;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;

struct Session {
    worker: std::thread::JoinHandle<()>,
    mutex: usize,
}

impl Session {
    fn start(shared: Arc<SharedState>) -> Option<Self> {
        // Coordinate with older installations of the standalone bridge.
        let handle =
            unsafe { CreateMutexW(std::ptr::null(), 0, w!("Local\\d-inputrust-singleton")) };
        if handle.is_null() {
            return None;
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        Some(Self {
            worker: bridge::spawn_bridge(shared),
            mutex: handle as usize,
        })
    }
    fn stop(self) {
        let _ = self.worker.join();
        unsafe {
            CloseHandle(self.mutex as _);
        }
    }
}

fn log_line(message: &str) {
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(config::log_path())
    {
        let _ = writeln!(file, "{:?} {message}", std::time::SystemTime::now());
    }
}
