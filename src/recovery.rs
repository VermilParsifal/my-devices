//! An OpenGL ICD can terminate its host before Rust can handle the error.
//! The launcher never initializes graphics. It sleeps in wait() for the UI.
use std::io::{self, Write};
use std::os::windows::{
    ffi::OsStrExt,
    io::{FromRawHandle, OwnedHandle},
};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, GetFileInformationByHandle};
use windows_sys::Win32::System::EventLog::{
    EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessId, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
use windows_sys::core::w;

const UI: &str = "--dashboard";
// Private statuses distinguish an orderly return from a driver calling ExitProcess(0).
const FINISHED: u8 = 73;
const GRAPHICS_ERROR: u8 = 74;
const RESTART: u8 = 75;
static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn request_restart() {
    RESTART_REQUESTED.store(true, Ordering::Release);
}

const RETRIES: [u64; 3] = [4, 10, 20];

pub fn run(dashboard: fn() -> eframe::Result) -> ExitCode {
    if std::env::args_os().nth(1).as_deref() == Some(UI.as_ref()) {
        return match dashboard() {
            Ok(()) if RESTART_REQUESTED.load(Ordering::Acquire) => ExitCode::from(RESTART),
            Ok(()) => ExitCode::from(FINISHED),
            Err(err) => {
                log(&format!("dashboard: {err}"));
                match err {
                    eframe::Error::Glutin(_)
                    | eframe::Error::NoGlutinConfigs(..)
                    | eframe::Error::OpenGL(_) => ExitCode::from(GRAPHICS_ERROR),
                    _ => ExitCode::FAILURE,
                }
            }
        };
    }
    match supervise() {
        Ok(status) => status,
        Err(err) => {
            log(&format!("launcher: {err}"));
            ExitCode::FAILURE
        }
    }
}

// Keep the launcher in Explorer's user session. Only the dashboard needs
// device administration. Pass known switches only, never a shell command.
fn start_dashboard(exe: &std::path::Path, minimized: bool) -> io::Result<OwnedHandle> {
    unsafe extern "C" {
        fn launch_dashboard(exe: *const u16, args: *const u16) -> *mut std::ffi::c_void;
    }
    let mut args = UI.to_owned();
    for flag in ["--minimized", "--keyboard", "--gamepad", "--settings"] {
        if (flag == "--minimized" && minimized) || std::env::args_os().skip(1).any(|s| s == flag) {
            args.push(' ');
            args.push_str(flag);
        }
    }
    let path: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    let args: Vec<_> = args.encode_utf16().chain([0]).collect();
    unsafe {
        let process = launch_dashboard(path.as_ptr(), args.as_ptr());
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedHandle::from_raw_handle(process))
    }
}

fn supervise() -> io::Result<ExitCode> {
    let exe = std::env::current_exe()?;
    let mut original = None;
    let mut failures = 0;
    let mut appearance = None;
    loop {
        // A rebuild can rename the running executable. Don't silently start a
        // replacement at the same path with the launcher's elevated token.
        let file = std::fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&exe)?;
        let mut info = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let id = (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        );
        if *original.get_or_insert(id) != id {
            return Err(io::Error::other("executable replaced, restart manually"));
        }
        let start = Instant::now();
        let child = start_dashboard(&exe, failures != 0)?;
        appearance.get_or_insert_with(crate::dashboard::taskbar::Worker::start);
        drop(file);
        let handle = child.as_raw_handle();
        let pid = unsafe { GetProcessId(handle) };
        let mut status = 0;
        if unsafe {
            WaitForSingleObject(handle, u32::MAX) != 0
                || GetExitCodeProcess(handle, &mut status) == 0
        } {
            return Err(io::Error::last_os_error());
        }
        let code = status as i32;
        if code == FINISHED as i32 || shutting_down() {
            return Ok(ExitCode::SUCCESS);
        }
        // The old UI has released its mutex and devices. Reuse the same
        // launcher and executable identity check for an explicit restart.
        if code == RESTART as i32 {
            failures = 0;
            continue;
        }
        // Only query the event log after an unexpected exit. Restrict PID reuse
        // to this instance's lifetime and to the last 90 seconds.
        let lost = || gpu_event(pid, start.elapsed().min(Duration::from_secs(90)));
        let gpu = lost() || {
            std::thread::sleep(Duration::from_millis(350));
            lost()
        };
        if start.elapsed() >= Duration::from_secs(120) {
            failures = 0;
        }
        let retry = retry_delay(code, gpu, failures);
        log(&format!(
            "pid={pid} exit={code:#x} NVIDIA_OpenGL={gpu} retry={retry:?}"
        ));
        let Some(delay) = retry else {
            return Ok(ExitCode::FAILURE);
        };
        std::thread::sleep(delay);
        if shutting_down() {
            return Ok(ExitCode::SUCCESS);
        }
        failures += 1;
    }
}

fn shutting_down() -> bool {
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

fn retry_delay(code: i32, gpu: bool, failures: usize) -> Option<Duration> {
    if code == FINISHED as i32 || (!gpu && code != GRAPHICS_ERROR as i32) {
        return None;
    }
    RETRIES.get(failures).copied().map(Duration::from_secs)
}

fn gpu_event(pid: u32, age: Duration) -> bool {
    let filter: Vec<_> = format!(
        "*[System[Provider[@Name='NVIDIA OpenGL Driver'] and EventID=1 and Level=2 \
         and Execution[@ProcessID={pid}] and TimeCreated[timediff(@SystemTime) <= {}]]]",
        age.as_millis()
    )
    .encode_utf16()
    .chain([0])
    .collect();
    unsafe {
        let query = EvtQuery(
            0,
            w!("Application"),
            filter.as_ptr(),
            EvtQueryChannelPath | EvtQueryReverseDirection,
        );
        if query == 0 {
            return false;
        }
        let mut event = 0;
        let mut count = 0;
        let found = EvtNext(query, 1, &mut event, 1000, 0, &mut count) != 0 && count == 1;
        if event != 0 {
            EvtClose(event);
        }
        EvtClose(query);
        found
    }
}

fn log(message: &str) {
    let Some(root) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = std::path::PathBuf::from(root).join("my-devices");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("recovery.log"))
    {
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(file, "{} {message}", time.as_secs());
    }
}

#[test]
fn only_graphics_failures_retry_and_budget_is_bounded() {
    assert_eq!(retry_delay(FINISHED.into(), true, 0), None);
    assert_eq!(retry_delay(1, false, 0), None);
    assert_eq!(retry_delay(0, true, 0), Some(Duration::from_secs(4)));
    assert_eq!(
        retry_delay(GRAPHICS_ERROR.into(), false, 1),
        Some(Duration::from_secs(10))
    );
    assert_eq!(retry_delay(-1, true, 2), Some(Duration::from_secs(20)));
    assert_eq!(retry_delay(1, true, 3), None);
}

#[test]
#[ignore = "requires a recent NVIDIA OpenGL event with a known PID"]
fn live_driver_event() {
    let pid = std::env::var("MY_DEVICES_EVENT_PID")
        .unwrap()
        .parse()
        .unwrap();
    assert!(gpu_event(pid, Duration::from_secs(86400)));
    assert!(!gpu_event(std::process::id(), Duration::from_secs(90)));
    assert!(!gpu_event(pid, Duration::ZERO));
}
