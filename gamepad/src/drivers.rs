use crate::config::to_wide;
use crate::hid;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const HIDHIDE_CLI_PATH: &str =
    r"C:\Program Files\Nefarius Software Solutions\HidHide\x64\HidHideCLI.exe";
const HIDHIDE_CLIENT_PATH: &str =
    r"C:\Program Files\Nefarius Software Solutions\HidHide\x64\HidHideClient.exe";
const VIGEM_SYS_PATH: &str = r"C:\Windows\System32\drivers\ViGEmBus.sys";

#[derive(Debug, Clone, Default)]
pub struct DriverStatus {
    pub vigembus_installed: bool,
    pub hidhide_installed: bool,
    pub hidhide_cloak_on: Option<bool>,
    pub hidhide_app_registered: bool,
    pub hidhide_device_hidden: bool,
    pub detected_instance_ids: Vec<String>,
}

impl DriverStatus {
    pub fn hidhide_ready(&self) -> bool {
        self.hidhide_installed
            && self.hidhide_cloak_on == Some(true)
            && self.hidhide_app_registered
            && self.hidhide_device_hidden
    }
}

pub fn vigembus_installed() -> bool {
    Path::new(VIGEM_SYS_PATH).exists()
}

pub fn hidhide_cli_path() -> Option<PathBuf> {
    let p = PathBuf::from(HIDHIDE_CLI_PATH);
    if p.exists() {
        Some(p)
    } else {
        None
    }
}

pub fn hidhide_client_path() -> Option<PathBuf> {
    let p = PathBuf::from(HIDHIDE_CLIENT_PATH);
    if p.exists() {
        Some(p)
    } else {
        None
    }
}

/// Fast local check of driver files and (ASCII-only, timed) HidHideCLI state queries.
pub fn probe_status() -> DriverStatus {
    let exe_lower = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let instance_ids = hid::find_all_ultimate2_instance_ids();

    let mut status = DriverStatus {
        vigembus_installed: vigembus_installed(),
        hidhide_installed: hidhide_cli_path().is_some(),
        detected_instance_ids: instance_ids,
        ..Default::default()
    };

    if let Some(cli) = hidhide_cli_path() {
        if let Some(out) = run_hidhide_cli_quick(&cli, "--cloak-state") {
            if out.contains("--cloak-on") {
                status.hidhide_cloak_on = Some(true);
            } else if out.contains("--cloak-off") {
                status.hidhide_cloak_on = Some(false);
            }
        }
        if let Some(out) = run_hidhide_cli_quick(&cli, "--app-list") {
            let lower = out.to_ascii_lowercase();
            if !exe_lower.is_empty() && lower.contains(&exe_lower) {
                status.hidhide_app_registered = true;
            }
        }
        if let Some(out) = run_hidhide_cli_quick(&cli, "--dev-list") {
            let lower = out.to_ascii_lowercase();
            if status.detected_instance_ids.is_empty() {
                status.hidhide_device_hidden = lower.contains("vid_2dc8&pid_6012");
            } else {
                status.hidhide_device_hidden = status
                    .detected_instance_ids
                    .iter()
                    .all(|id| lower.contains(&id.to_ascii_lowercase()));
            }
        }
    }

    status
}

fn run_hidhide_cli_quick(cli: &Path, arg: &str) -> Option<String> {
    let mut child = Command::new(cli)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if start.elapsed() > Duration::from_millis(1200) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
    let out = child.wait_with_output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(crate) fn is_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elev as *mut _ as *mut _,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        ok != 0 && elev.TokenIsElevated != 0
    }
}

pub(crate) fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub(crate) fn run_elevated_powershell(script: &str, show_window: bool) -> Result<(), String> {
    if is_elevated() {
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdin(Stdio::null());
        if !show_window {
            cmd.stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
        }
        return cmd
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Не удалось запустить PowerShell: {e}"));
    }
    let args = format!("-NoProfile -ExecutionPolicy Bypass -Command \"{script}\"");
    let verb = to_wide("runas");
    let file = to_wide("powershell.exe");
    let params = to_wide(&args);
    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            null(),
            if show_window { SW_SHOWNORMAL } else { SW_HIDE },
        )
    };
    if (rc as isize) > 32 {
        Ok(())
    } else {
        Err(format!(
            "Не удалось запустить от имени администратора (код {})",
            rc as isize
        ))
    }
}

pub(crate) fn run_elevated_powershell_wait(script: &str, timeout: Duration) -> Result<(), String> {
    if !is_elevated() {
        return run_elevated_powershell(script, false);
    }
    let mut child = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Не удалось запустить PowerShell: {e}"))?;

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let out = child.wait_with_output().ok();
                let err_txt = out
                    .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("код {status}"));
                return Err(err_txt);
            }
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Таймаут PowerShell".to_string());
                }
                thread::sleep(Duration::from_millis(30));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Registers current my-devices.exe in HidHide whitelist, hides all 2DC8:6012 HID devices, and enables cloaking.
pub fn configure_hidhide() -> Result<(), String> {
    let cli = hidhide_cli_path().ok_or_else(|| "HidHide не установлен".to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut ids = hid::find_all_ultimate2_instance_ids();
    ids.sort();
    ids.dedup();

    // Note: script uses single quotes inside PS command; avoid unescaped double quotes for -Command "..."
    let cli_q = ps_quote(&cli.to_string_lossy());
    let exe_q = ps_quote(&exe.to_string_lossy());
    let mut script = format!("$cli = {cli_q}; $exe = {exe_q}; $null | & $cli --app-reg $exe; ");

    if ids.is_empty() {
        // Fallback: discover any HID\VID_2DC8&PID_6012 device via PnP (works regardless of locale)
        script.push_str(
            "Get-PnpDevice -Class HIDClass -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match '^HID\\\\VID_2DC8&PID_6012\\\\' } | ForEach-Object { $null | & $cli --dev-hide $_.InstanceId }; ",
        );
    } else {
        for id in &ids {
            script.push_str(&format!("$null | & $cli --dev-hide {}; ", ps_quote(id)));
        }
    }
    script.push_str("$null | & $cli --cloak-on");

    run_elevated_powershell(&script, false)
}

/// Enables or disables HidHide device cloaking.
pub fn set_hidhide_cloak(enable: bool) -> Result<(), String> {
    let cli = hidhide_cli_path().ok_or_else(|| "HidHide не установлен".to_string())?;
    let flag = if enable { "--cloak-on" } else { "--cloak-off" };
    let script = format!("$null | & {} {flag}", ps_quote(&cli.to_string_lossy()));
    run_elevated_powershell(&script, false)
}

#[cfg(feature = "bundled-drivers")]
mod bundled;
#[cfg(feature = "bundled-drivers")]
pub use bundled::install_missing_drivers;

// Plain cargo builds without the optional offline payload retain the online installer.
#[cfg(not(feature = "bundled-drivers"))]
pub fn install_missing_drivers(need_vigem: bool, need_hidhide: bool) -> Result<(), String> {
    if !need_vigem && !need_hidhide {
        return Ok(());
    }
    let mut script =
        String::from("$Host.UI.RawUI.WindowTitle = 'my-devices — установка драйверов'; ");
    if need_vigem {
        script.push_str(
            "Write-Host 'Установка ViGEmBus...' -ForegroundColor Cyan; winget install --id ViGEm.ViGEmBus -e --accept-package-agreements --accept-source-agreements; ",
        );
    }
    if need_hidhide {
        script.push_str(
            "Write-Host 'Установка HidHide...' -ForegroundColor Cyan; winget install --id Nefarius.HidHide -e --accept-package-agreements --accept-source-agreements; ",
        );
    }
    script.push_str(
        "Write-Host ''; Write-Host 'Готово! Если ставился HidHide — перезагрузи ПК, затем нажми «Настроить HidHide» в my-devices.' -ForegroundColor Green; Read-Host 'Нажми Enter для закрытия'",
    );
    run_elevated_powershell(&script, true)
}

pub fn open_hidhide_client() -> Result<(), String> {
    let client = hidhide_client_path().ok_or_else(|| "HidHideClient.exe не найден".to_string())?;
    Command::new(client)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}
