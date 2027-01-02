#![windows_subsystem = "windows"]

mod activity;
mod battery;
mod dashboard;
mod devices;
mod encoder;
mod functions;
mod headset;
mod redmi;
mod icon;
mod mic_tray;
mod microphone;
mod monitors;
mod mouse;
mod panel;
mod recovery;
mod session;
mod tray;

use eframe::egui::{IconData, ViewportBuilder};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::core::w;

fn main() -> std::process::ExitCode {
    recovery::run(dashboard)
}

fn dashboard() -> eframe::Result {
    let instance = unsafe { CreateMutexW(std::ptr::null(), 0, w!("Local\\my-devices-dashboard")) };
    if !instance.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        tray::show_running_instance();
        unsafe { CloseHandle(instance) };
        return Ok(());
    }
    session::refresh();
    let result = eframe::run_native(
        "my-devices",
        eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_inner_size([1120.0, 820.0])
                .with_min_inner_size([600.0, 490.0])
                .with_icon(IconData {
                    rgba: icon::sun_rgba(32),
                    width: 32,
                    height: 32,
                }),
            ..Default::default()
        },
        Box::new(|creation| Ok(Box::new(dashboard::Dashboard::new(&creation.egui_ctx)))),
    );
    if !instance.is_null() {
        unsafe { CloseHandle(instance) };
    }
    result
}
