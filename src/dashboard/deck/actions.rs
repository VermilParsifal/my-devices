use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
fn code(name: &str) -> Option<u16> {
    let s = name.trim().to_ascii_uppercase();
    Some(match s.as_str() {
        "ALT" => 18,
        "CTRL" => 17,
        "WIN" => 91,
        "SHIFT" => 16,
        "ENTER" => 13,
        "TAB" => 9,
        "ESC" => 27,
        "SPACE" => 32,
        "INSERT" => 45,
        "DELETE" => 46,
        "BACKSPACE" => 8,
        "UP" => 38,
        "DOWN" => 40,
        "LEFT" => 37,
        "RIGHT" => 39,
        "HOME" => 36,
        "END" => 35,
        "PGUP" => 33,
        "PGDN" => 34,
        "PRINTSCREEN" => 44,
        _ if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => u16::from(s.as_bytes()[0]),
        _ if s.starts_with('F') => {
            111 + s[1..]
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=24).contains(n))?
        }
        _ => s
            .strip_prefix("VK")?
            .parse::<u16>()
            .ok()
            .filter(|n| (8..=254).contains(n))?,
    })
}
pub fn sequence(s: &str) -> Result<Vec<Vec<u16>>, String> {
    let seq = s
        .split(',')
        .map(|chord| chord.split('+').map(code).collect::<Option<Vec<_>>>())
        .collect::<Option<Vec<_>>>()
        .ok_or("Неизвестная клавиша")?;
    if seq.len() > 32 || seq.iter().any(|c| c.len() > 6) {
        return Err("До 32 сочетаний по 6 клавиш".into());
    }
    Ok(seq)
}
fn send(keys: &[u16]) -> Result<(), String> {
    let mut events = Vec::new();
    for &key in keys {
        let extended = matches!(key,33..=40|44..=46|91..=93|166..=183);
        let mut ev: INPUT = unsafe { std::mem::zeroed() };
        ev.r#type = INPUT_KEYBOARD;
        ev.Anonymous.ki.wVk = key;
        if extended {
            ev.Anonymous.ki.dwFlags = KEYEVENTF_EXTENDEDKEY
        }
        events.push(ev);
    }
    for i in (0..keys.len()).rev() {
        let mut ev = events[i];
        unsafe { ev.Anonymous.ki.dwFlags |= KEYEVENTF_KEYUP };
        events.push(ev)
    }
    let size = std::mem::size_of::<INPUT>() as i32;
    let n = unsafe { SendInput(events.len() as u32, events.as_ptr(), size) } as usize;
    if n != events.len() {
        let pending = n.min(events.len() - n);
        if pending > 0 {
            unsafe {
                SendInput(
                    pending as u32,
                    events[events.len() - pending..].as_ptr(),
                    size,
                );
            }
        }
        return Err("Windows заблокировала ввод".into());
    }
    Ok(())
}
pub fn run(k: &Key, mic: &microphone::Client) -> Result<(), String> {
    let keys: &[u16] = match k.action.as_str() {
        "mic" => return mic.tx.send(microphone::Action::Toggle).map_err(err),
        "mute" => &[173],
        "play" => &[179],
        "prev" => &[177],
        "skip" => &[176],
        "up" => &[175],
        "down" => &[174],
        "save" => &[18, 121],
        "record" => &[18, 120],
        "hotkey" => {
            for key in sequence(&k.value)? {
                send(&key)?
            }
            return Ok(());
        }
        "soundpadplay" => {
            let i = k
                .value
                .parse::<u32>()
                .ok()
                .filter(|i| *i > 0)
                .ok_or("Укажи номер звука")?;
            let exe =
                PathBuf::from(std::env::var_os("ProgramFiles(x86)").ok_or("Нет Program Files")?)
                    .join("Steam/steamapps/common/Soundpad/Soundpad.exe");
            std::process::Command::new(exe)
                .args(["-rc", &format!("DoPlaySound({i})")])
                .spawn()
                .map_err(err)?;
            return Ok(());
        }
        "open" | "website" => {
            let target = k.value.trim();
            if k.action == "website" {
                if !target.starts_with("https://") && !target.starts_with("http://") {
                    return Err("Укажи ссылку http или https".into());
                }
            } else {
                let p = Path::new(target);
                if !matches!(p.components().next(),Some(std::path::Component::Prefix(x)) if matches!(x.kind(),std::path::Prefix::Disk(_)))
                    || !p.is_absolute()
                    || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                    || !p.is_file()
                {
                    return Err("Нужен полный путь к локальному EXE".into());
                }
            }
            let wide: Vec<_> = target.encode_utf16().chain([0]).collect();
            use std::ptr::null;
            let r = unsafe {
                windows_sys::Win32::UI::Shell::ShellExecuteW(
                    std::ptr::null_mut(),
                    windows_sys::core::w!("open"),
                    wide.as_ptr(),
                    null(),
                    null(),
                    1,
                )
            };
            return if r as isize <= 32 {
                Err("Не удалось открыть".into())
            } else {
                Ok(())
            };
        }
        _ => return Ok(()),
    };
    send(keys)
}
#[test]
fn parse() {
    assert_eq!(
        sequence("Ctrl+F12, Insert, Win+Shift+S").unwrap(),
        [vec![17, 123], vec![45], vec![91, 16, 83]]
    );
    assert!(sequence("Ctrl+F25").is_err());
}
