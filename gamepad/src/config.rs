use crate::drivers;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_VALUE_NAME: &str = "my-devices";
const TASK_NAME: &str = "my-devices";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub deadzone_percent: u8,
    /// Game-level Y-axis inversion (false = normal Xbox 360 direction; raw D-Input Y flip is automatic).
    pub invert_left_y: bool,
    pub invert_right_y: bool,
    pub enable_rumble: bool,
    pub haptic_feedback: bool,
    /// When enabled, short-tapping Home sends Win+G instead of native Xbox Guide button.
    pub home_toggles_game_bar: bool,
    /// Empty string = %USERPROFILE%\Pictures\my-devices
    pub screenshots_dir: String,
    pub overlay_hotkey: String,
    /// Cursor speed in pixels per second at full stick deflection
    pub overlay_mouse_speed: f32,
    /// Wheel notches per second at full stick deflection
    pub overlay_scroll_speed: f32,
    pub bindings: Bindings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Bindings {
    pub l4: Action,
    pub r4: Action,
    pub pl: Action,
    pub pr: Action,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    None,
    Screenshot,
    Hotkey {
        keys: String,
    },
    DiscordOverlayMouse {
        hotkey: Option<String>,
    },
    Command {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            l4: Action::Screenshot,
            r4: Action::Hotkey {
                keys: "Win+Alt+R".to_string(),
            },
            pl: Action::Hotkey {
                keys: "F13".to_string(),
            },
            pr: Action::Hotkey {
                keys: "F14".to_string(),
            },
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            deadzone_percent: 2,
            invert_left_y: false,
            invert_right_y: false,
            enable_rumble: true,
            haptic_feedback: true,
            home_toggles_game_bar: false,
            screenshots_dir: String::new(),
            overlay_hotkey: "Shift+Backtick".to_string(),
            overlay_mouse_speed: 900.0,
            overlay_scroll_speed: 18.0,
            bindings: Bindings::default(),
        }
    }
}

pub fn app_dir() -> PathBuf {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("my-devices")
        .join("gamepad");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.json")
}

pub fn log_path() -> PathBuf {
    app_dir().join("my-devices.log")
}

pub fn screenshots_dir(cfg: &Config) -> PathBuf {
    if !cfg.screenshots_dir.trim().is_empty() {
        return PathBuf::from(cfg.screenshots_dir.trim());
    }
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(app_dir);
    home.join("Pictures").join("my-devices")
}

pub fn load_or_create() -> Config {
    let path = config_path();
    if path.exists() {
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Config>(&text) {
                Ok(mut cfg) => {
                    cfg.deadzone_percent = cfg.deadzone_percent.min(50);
                    return cfg;
                }
                Err(e) => crate::log_line(&format!("config parse error ({}): {e}", path.display())),
            },
            Err(e) => crate::log_line(&format!("config read error ({}): {e}", path.display())),
        }
        return Config::default();
    }

    let cfg = Config::default();
    if let Ok(json) = serde_json::to_string_pretty(&cfg) {
        let _ = fs::write(&path, json + "\n");
    }
    cfg
}

pub fn save(cfg: &Config) -> Result<(), String> {
    let path = config_path();
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(&path, json + "\n").map_err(|e| e.to_string())
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn remove_legacy_run_value() {
    let key_name = to_wide(RUN_KEY);
    let val_name = to_wide(APP_VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            key_name.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        ) == ERROR_SUCCESS
        {
            let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            RegCloseKey(hkey);
        }
    }
}

/// Checks whether the elevated autostart scheduled task (`my-devices`) is registered.
pub fn is_autostart_enabled() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(drivers::CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Registers or removes an elevated interactive logon task in Windows Task Scheduler
/// (so my-devices starts as Administrator on login with no UAC prompt).
/// Also removes any legacy HKCU\...\Run entry (which Windows blocks for elevated apps).
pub fn set_autostart(enable: bool) -> Result<(), String> {
    if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe_q = drivers::ps_quote(&exe.to_string_lossy());
        let task_q = drivers::ps_quote(TASK_NAME);
        let script = format!(
            "$ErrorActionPreference = 'Stop'; \
             $exe = {exe_q}; \
             $user = [Security.Principal.WindowsIdentity]::GetCurrent().Name; \
             $dir = Split-Path -Parent $exe; \
             $action = New-ScheduledTaskAction -Execute $exe -Argument '--minimized' -WorkingDirectory $dir; \
             $trigger = New-ScheduledTaskTrigger -AtLogOn -User $user; \
             $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest; \
             $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew; \
             Register-ScheduledTask -TaskName {task_q} -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null"
        );
        drivers::run_elevated_powershell_wait(&script, Duration::from_secs(10))?;
        remove_legacy_run_value();
        Ok(())
    } else {
        let task_q = drivers::ps_quote(TASK_NAME);
        let script = format!(
            "Unregister-ScheduledTask -TaskName {task_q} -Confirm:$false -ErrorAction SilentlyContinue"
        );
        let res = drivers::run_elevated_powershell_wait(&script, Duration::from_secs(8));
        remove_legacy_run_value();
        res
    }
}

const NV_SHADOWPLAY_KEY: &str = "Software\\NVIDIA Corporation\\Global\\ShadowPlay\\NVSPCAPS";

/// Reads current NVIDIA Overlay / ShadowPlay hotkeys straight from the registry
/// (falls back to standard NVIDIA defaults if the key is absent).
pub fn read_nvidia_presets() -> Vec<(String, String)> {
    let items: [(&str, &str, &str); 8] = [
        ("NVIDIA: Запись старт/стоп", "ManualHKey", "Alt+F9"),
        ("NVIDIA: Сохранить повтор", "DVRHKey", "Alt+F10"),
        ("NVIDIA: Вкл/выкл повтор", "IRToggleHKey", "Alt+Shift+F10"),
        ("NVIDIA: Скриншот", "ScreenshotHKey", "Alt+F1"),
        ("NVIDIA: Оверлей", "GFEOverlayHKeyV2", "Alt+Z"),
        ("NVIDIA: Статистика (вкл/выкл)", "PMOCOverlayHKey", "Alt+R"),
        (
            "NVIDIA: Статистика (режим)",
            "PMOCOverlayCycleHKey",
            "Alt+Shift+R",
        ),
        ("NVIDIA: Микрофон", "MicToggleHKey", "Ctrl+Alt+M"),
    ];

    let key_name = to_wide(NV_SHADOWPLAY_KEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            key_name.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        ) == ERROR_SUCCESS
    };

    let mut result = Vec::with_capacity(items.len());
    for (label, prefix, fallback) in items {
        let combo = if opened {
            read_nv_hotkey(hkey, prefix).unwrap_or_else(|| fallback.to_string())
        } else {
            fallback.to_string()
        };
        result.push((format!("{label} ({combo})"), combo));
    }

    if opened {
        unsafe { RegCloseKey(hkey) };
    }
    result
}

fn read_reg_u32_le(hkey: HKEY, value_name: &str) -> Option<u32> {
    let name_w = to_wide(value_name);
    let mut buf = [0u8; 4];
    let mut size: u32 = 4;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            &mut size,
        )
    };
    if rc == ERROR_SUCCESS && size == 4 {
        Some(u32::from_le_bytes(buf))
    } else {
        None
    }
}

fn read_nv_hotkey(hkey: HKEY, prefix: &str) -> Option<String> {
    let count = read_reg_u32_le(hkey, &format!("{prefix}Count"))?;
    if count == 0 || count > 6 {
        return None;
    }
    let mut parts = Vec::with_capacity(count as usize);
    for i in 0..count {
        let vk = read_reg_u32_le(hkey, &format!("{prefix}{i}"))?;
        parts.push(vk_to_token(vk)?);
    }
    Some(parts.join("+"))
}

fn vk_to_token(vk: u32) -> Option<String> {
    let s = match vk {
        16 | 160 | 161 => "Shift",
        17 | 162 | 163 => "Ctrl",
        18 | 164 | 165 => "Alt",
        91 | 92 => "Win",
        32 => "Space",
        44 => "PrintScreen",
        45 => "Insert",
        46 => "Delete",
        192 => "Backtick",
        65..=90 => return Some(((vk as u8) as char).to_string()),
        48..=57 => return Some(((vk as u8) as char).to_string()),
        112..=135 => return Some(format!("F{}", vk - 111)),
        _ => return None,
    };
    Some(s.to_string())
}
