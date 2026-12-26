use crate::config::{screenshots_dir, Action, Config};
use std::fs::{self, File};
use std::io::BufWriter;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::ptr::{copy_nonoverlapping, null_mut};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
    DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, SRCCOPY,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_WHEEL, MOUSEINPUT, VK_0, VK_9, VK_A, VK_ADD,
    VK_APPS, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE,
    VK_F1, VK_F24, VK_HOME, VK_INSERT, VK_LEFT, VK_LWIN, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
    VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_NUMPAD0, VK_OEM_3,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP, VK_Z,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const CF_DIB: u32 = 8;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn execute_non_toggle(action: &Action, cfg: &Config) -> Option<String> {
    match action {
        Action::None | Action::Xbox { .. } | Action::NvidiaDirect { .. } => None,
        Action::Nvidia { command } => {
            let Some(keys) = crate::config::nvidia_keys(*command) else {
                return Some("NVIDIA · Сочетание отключено или недоступно".into());
            };
            send_hotkey(&keys).err()
        }
        Action::Discord { command } => {
            if !discord_is_active() {
                return Some("Для этой команды открой окно Discord".into());
            }
            send_hotkey(command.code()).err()
        }
        Action::GameBar { command } => send_hotkey(command.code()).err(),
        Action::Media { command } => send_hotkey(command.code()).err(),
        Action::Screenshot => {
            let dir = screenshots_dir(cfg);
            match take_screenshot(&dir) {
                Ok(path) => Some(format!("Screenshot saved: {}", path.display())),
                Err(e) => {
                    crate::log_line(&format!("screenshot error: {e}"));
                    Some(format!("Screenshot error: {e}"))
                }
            }
        }
        Action::Hotkey { keys } => {
            if let Err(e) = send_hotkey(keys) {
                crate::log_line(&format!("hotkey error ({keys}): {e}"));
                Some(format!("Hotkey error: {e}"))
            } else {
                None
            }
        }
        Action::Command { program, args } => {
            let prog = program.clone();
            let args = args.clone();
            thread::spawn(move || {
                if let Err(e) = Command::new(&prog)
                    .args(&args)
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                {
                    crate::log_line(&format!("command error ({prog}): {e}"));
                }
            });
            None
        }
        Action::DiscordOverlayMouse { .. } => None,
    }
}

fn discord_is_active() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut path = [0; 1024];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 || window != GetForegroundWindow() {
            return false;
        }
        let exe = PathBuf::from(String::from_utf16_lossy(&path[..len as usize]));
        exe.file_name().is_some_and(|n| {
            matches!(
                n.to_string_lossy().to_ascii_lowercase().as_str(),
                "discord.exe" | "discordptb.exe" | "discordcanary.exe"
            )
        })
    }
}

pub fn parse_hotkey(combo: &str) -> Result<Vec<(u16, bool)>, String> {
    let mut keys: Vec<(u16, bool)> = Vec::new();
    for raw in combo.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            return Err("Укажи клавишу между разделителями".into());
        }
        let key = parse_vk(token)?;
        if keys.contains(&key) {
            return Err(format!("Повтор клавиши {token}"));
        }
        keys.push(key);
    }
    if keys
        .iter()
        .all(|(vk, _)| matches!(*vk, VK_LWIN | VK_SHIFT | VK_CONTROL | VK_MENU))
    {
        return Err("Добавь основную клавишу".into());
    }
    Ok(keys)
}

pub fn send_hotkey(combo: &str) -> Result<(), String> {
    let keys = parse_hotkey(combo)?;

    let mut down = Vec::with_capacity(keys.len());
    for &(vk, ext) in &keys {
        down.push(make_key_input(vk, ext, false));
    }
    let mut up = Vec::with_capacity(keys.len());
    for &(vk, ext) in keys.iter().rev() {
        up.push(make_key_input(vk, ext, true));
    }

    let sent =
        unsafe { SendInput(down.len() as u32, down.as_ptr(), size_of::<INPUT>() as i32) } as usize;
    if sent == 0 {
        return Err("Windows отклонила сочетание".into());
    }
    thread::sleep(Duration::from_millis(35));
    let release = &up[up.len() - sent..];
    let released = unsafe { SendInput(sent as u32, release.as_ptr(), size_of::<INPUT>() as i32) };
    if sent != keys.len() || released as usize != sent {
        return Err("Windows приняла не все клавиши".into());
    }
    Ok(())
}

fn make_key_input(vk: u16, extended: bool, key_up: bool) -> INPUT {
    let mut flags = 0u32;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn parse_vk(raw: &str) -> Result<(u16, bool), String> {
    let k = raw.to_ascii_lowercase();
    let res = match k.as_str() {
        "win" | "lwin" | "super" | "meta" => (VK_LWIN, true),
        "ctrl" | "control" => (VK_CONTROL, false),
        "alt" | "menu" => (VK_MENU, false),
        "shift" => (VK_SHIFT, false),
        "printscreen" | "prtscn" | "prtscr" | "prtsc" | "snapshot" => (VK_SNAPSHOT, true),
        "space" => (VK_SPACE, false),
        "enter" | "return" => (VK_RETURN, false),
        "esc" | "escape" => (VK_ESCAPE, false),
        "tab" => (VK_TAB, false),
        "backspace" | "back" => (VK_BACK, false),
        "capslock" => (VK_CAPITAL, false),
        "backtick" | "grave" | "`" | "tilde" => (VK_OEM_3, false),
        "apps" | "contextmenu" => (VK_APPS, true),
        "insert" | "ins" => (VK_INSERT, true),
        "delete" | "del" => (VK_DELETE, true),
        "home" => (VK_HOME, true),
        "end" => (VK_END, true),
        "pageup" | "pgup" => (VK_PRIOR, true),
        "pagedown" | "pgdn" => (VK_NEXT, true),
        "up" => (VK_UP, true),
        "down" => (VK_DOWN, true),
        "left" => (VK_LEFT, true),
        "right" => (VK_RIGHT, true),
        "mediaplaypause" | "playpause" => (VK_MEDIA_PLAY_PAUSE, true),
        "medianext" | "nexttrack" => (VK_MEDIA_NEXT_TRACK, true),
        "mediaprev" | "prevtrack" => (VK_MEDIA_PREV_TRACK, true),
        "mediastop" => (VK_MEDIA_STOP, true),
        "volumemute" | "mute" => (VK_VOLUME_MUTE, true),
        "volumeup" => (VK_VOLUME_UP, true),
        "volumedown" => (VK_VOLUME_DOWN, true),
        "numadd" => (VK_ADD, false),
        "numsub" => (VK_SUBTRACT, false),
        "nummul" => (VK_MULTIPLY, false),
        "numdiv" => (VK_DIVIDE, true),
        _ => {
            if let Some(num) = k.strip_prefix('f') {
                if let Ok(n) = num.parse::<u16>() {
                    if (1..=24).contains(&n) {
                        let vk = VK_F1 + (n - 1);
                        debug_assert!(vk <= VK_F24);
                        return Ok((vk, false));
                    }
                }
            }
            if let Some(num) = k.strip_prefix("num") {
                if let Ok(n) = num.parse::<u16>() {
                    if n <= 9 {
                        return Ok((VK_NUMPAD0 + n, false));
                    }
                }
            }
            if k.len() == 1 {
                let b = k.as_bytes()[0];
                if b.is_ascii_alphabetic() {
                    let vk = VK_A + (b.to_ascii_uppercase() - b'A') as u16;
                    debug_assert!(vk <= VK_Z);
                    return Ok((vk, false));
                }
                if b.is_ascii_digit() {
                    let vk = VK_0 + (b - b'0') as u16;
                    debug_assert!(vk <= VK_9);
                    return Ok((vk, false));
                }
            }
            return Err(format!("Неизвестная клавиша «{raw}»"));
        }
    };
    Ok(res)
}

pub fn mouse_move(dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(1, &input, size_of::<INPUT>() as i32);
    }
}

pub fn mouse_left(down: bool) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: if down {
                    MOUSEEVENTF_LEFTDOWN
                } else {
                    MOUSEEVENTF_LEFTUP
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(1, &input, size_of::<INPUT>() as i32);
    }
}

pub fn mouse_wheel(delta: i32) {
    if delta == 0 {
        return;
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(1, &input, size_of::<INPUT>() as i32);
    }
}

/// Captures the monitor containing the active foreground window (zero keyboard events sent!).
/// Saves a PNG file to `dir` AND copies a DIB bitmap to the Windows clipboard.
pub fn take_screenshot(dir: &PathBuf) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("create_dir_all: {e}"))?;

    unsafe {
        let fg = GetForegroundWindow();
        let monitor = MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut mi) == 0 {
            return Err("GetMonitorInfoW failed".to_string());
        }

        let x = mi.rcMonitor.left;
        let y = mi.rcMonitor.top;
        let width = mi.rcMonitor.right - mi.rcMonitor.left;
        let height = mi.rcMonitor.bottom - mi.rcMonitor.top;
        if width <= 0 || height <= 0 {
            return Err(format!("invalid monitor size {width}x{height}"));
        }

        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return Err("GetDC failed".to_string());
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(null_mut(), screen_dc);
            return Err("CreateCompatibleDC failed".to_string());
        }

        // Top-down 32-bit BGRA DIB for direct PNG conversion
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed()],
        };

        let mut bits: *mut std::ffi::c_void = null_mut();
        let hbm = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbm.is_null() || bits.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);
            return Err("CreateDIBSection failed".to_string());
        }

        let old = SelectObject(mem_dc, hbm);
        let blt_ok = BitBlt(
            mem_dc,
            0,
            0,
            width,
            height,
            screen_dc,
            x,
            y,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(mem_dc, old);

        if blt_ok == 0 {
            DeleteObject(hbm);
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);
            return Err("BitBlt failed".to_string());
        }

        let byte_len = (width as usize) * (height as usize) * 4;
        let bgra = std::slice::from_raw_parts(bits as *const u8, byte_len);

        // Copy bottom-up DIB into Windows clipboard (CF_DIB)
        let _ = copy_bgra_to_clipboard(bgra, width, height);

        // Convert BGRA -> RGBA for PNG
        let mut rgba = vec![0u8; byte_len];
        for (src, dst) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }

        DeleteObject(hbm);
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);

        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        let filename = format!(
            "shot_{:04}{:02}{:02}_{:02}{:02}{:02}_{:03}.png",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
        );
        let path = dir.join(filename);
        let file = File::create(&path).map_err(|e| format!("File::create: {e}"))?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut png_writer = encoder
            .write_header()
            .map_err(|e| format!("png header: {e}"))?;
        png_writer
            .write_image_data(&rgba)
            .map_err(|e| format!("png write: {e}"))?;
        Ok(path)
    }
}

unsafe fn copy_bgra_to_clipboard(
    top_down_bgra: &[u8],
    width: i32,
    height: i32,
) -> Result<(), String> {
    let header_size = size_of::<BITMAPINFOHEADER>();
    let row_bytes = (width as usize) * 4;
    let total_size = header_size + top_down_bgra.len();

    let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, total_size);
    if hmem.is_null() {
        return Err("GlobalAlloc failed".to_string());
    }
    let dst_ptr = GlobalLock(hmem) as *mut u8;
    if dst_ptr.is_null() {
        GlobalFree(hmem);
        return Err("GlobalLock failed".to_string());
    }

    let hdr = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: width,
        biHeight: height, // positive = bottom-up DIB for maximum clipboard compatibility
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: top_down_bgra.len() as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    copy_nonoverlapping(&hdr as *const _ as *const u8, dst_ptr, header_size);

    let pixels_dst = dst_ptr.add(header_size);
    for y in 0..(height as usize) {
        let src_row = top_down_bgra
            .as_ptr()
            .add((height as usize - 1 - y) * row_bytes);
        let dst_row = pixels_dst.add(y * row_bytes);
        copy_nonoverlapping(src_row, dst_row, row_bytes);
    }
    GlobalUnlock(hmem);

    if OpenClipboard(null_mut()) == 0 {
        GlobalFree(hmem);
        return Err("OpenClipboard failed".to_string());
    }
    EmptyClipboard();
    if SetClipboardData(CF_DIB, hmem).is_null() {
        CloseClipboard();
        GlobalFree(hmem);
        return Err("SetClipboardData failed".to_string());
    }
    CloseClipboard();
    Ok(())
}
#[cfg(test)]
mod binding_tests {
    use super::*;
    use crate::bindings::{Choice, GameBar, Media};
    #[test]
    fn hotkeys_validate_before_any_input() {
        for text in ["", "Ctrl+", "Alt+Alt+F4", "Shift", "F25", "Ctrl++V"] {
            assert!(parse_hotkey(text).is_err());
        }
        for key in GameBar::ALL
            .iter()
            .map(|a| a.code())
            .chain(Media::ALL.iter().map(|a| a.code()))
            .chain(["Ctrl+Shift+M", "F24", "Shift+Backtick"])
        {
            assert!(parse_hotkey(key).is_ok(), "{key}");
        }
    }
}
