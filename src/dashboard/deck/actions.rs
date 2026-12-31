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
fn events(keys: &[u16]) -> Vec<INPUT> {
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
    events
}
fn send(keys: &[u16]) -> Result<(), String> {
    let events = events(keys);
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
        "toggle" | "set" => return super::audio::toggle(k),
        a if shadow::IDS.contains(&a) => return send(&shadow::keys(k, &shadow::config())?),
        "mute" => &[173],
        "play" => &[179],
        "prev" => &[177],
        "skip" => &[176],
        "up" => &[175],
        "down" => &[174],
        "hotkey" => {
            for key in sequence(&k.value)? {
                send(&key)?
            }
            return Ok(());
        }
        a if a.starts_with("soundpad") => return sound(k),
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
                    || !p.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("cmd")
                    })
                    || !p.is_file()
                {
                    return Err("Нужен полный путь к локальному EXE или CMD".into());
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

// Resolve old Soundpad titles against the current list, never guess an index.
fn request(command: String) -> Result<String, String> {
    use std::{
        io::{Read, Write},
        os::windows::fs::OpenOptionsExt,
    };

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let list = (|| -> std::io::Result<String> {
            let mut pipe = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(0x100000)
                .open(r"\\.\pipe\sp_remote_control")?;
            pipe.write_all(command.as_bytes())?;
            let mut data = Vec::new();
            let mut chunk = [0; 8192];
            while data.len() < 8 * 1024 * 1024 {
                let n = pipe.read(&mut chunk)?;
                if n == 0 {
                    break;
                }
                let offset = data.len().saturating_sub(12);
                data.extend_from_slice(&chunk[..n]);
                if data.starts_with(b"R-")
                    || data.ends_with(b"/>") && !data.windows(7).any(|w| w == b"<Sound ")
                    || data[offset..].windows(12).any(|w| w == b"</Soundlist>")
                {
                    break;
                }
            }
            if data.len() >= 8 * 1024 * 1024 {
                return Err(std::io::Error::other("Список Soundpad слишком велик"));
            }
            Ok(String::from_utf8_lossy(&data).into_owned())
        })();
        let _ = tx.send(list);
    });
    let xml = rx
        .recv_timeout(Duration::from_millis(600))
        .map_err(|_| "Soundpad не ответил")?
        .map_err(|e| format!("Проверь подключение Soundpad · {e}"))?;
    Ok(xml)
}
fn rc(s: &str) -> Result<(), String> {
    let r = request(s.into())?;
    if !r.starts_with("R-200") {
        return Err(format!(
            "Soundpad отклонил команду · {}",
            r.chars().take(60).collect::<String>()
        ));
    }
    Ok(())
}
pub fn titles() -> Result<Vec<(u32, String)>, String> {
    let xml = request("GetSoundlist()".into())?;
    if !xml.contains("<Soundlist")
        || !(xml.contains("</Soundlist>") || xml.trim().ends_with("/>") && !xml.contains("<Sound "))
    {
        return Err("Не удалось получить список".into());
    }
    Ok(sounds(&xml).collect())
}
fn sounds(xml: &str) -> impl Iterator<Item = (u32, String)> + '_ {
    xml.split("<Sound ").skip(1).filter_map(|item| {
        let tag = item.split('>').next()?;
        let attr = |name: &str| tag.split_once(name).and_then(|(_, v)| v.split('"').next());
        let i = attr("index=\"")?.parse::<u32>().ok().filter(|i| *i > 0)?;
        let title = attr("title=\"")?
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        Some((i, title))
    })
}
fn sound(k: &Key) -> Result<(), String> {
    let v = k.value.trim().trim_matches('"');
    match k.action.as_str() {
        "soundpadloadsoundlist" => {
            let file = Path::new(v);
            if !file.is_absolute()
                || !file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("spl"))
                || !file.is_file()
            {
                return Err("Выбери существующий список .spl".into());
            }
            let exe = ["ProgramFiles(x86)", "ProgramFiles"]
                .into_iter()
                .filter_map(std::env::var_os)
                .flat_map(|p| {
                    [
                        PathBuf::from(&p).join("Steam/steamapps/common/Soundpad/Soundpad.exe"),
                        PathBuf::from(&p).join("Soundpad/Soundpad.exe"),
                    ]
                })
                .find(|p| p.is_file())
                .ok_or("Soundpad.exe не найден")?;
            std::process::Command::new(exe)
                .arg(file)
                .spawn()
                .map_err(err)?;
            Ok(())
        }
        "soundpadplay" => {
            if v.is_empty() {
                return Err("Укажи звук".into());
            }
            let i = match v.parse::<u32>() {
                Ok(n) if n > 0 => n,
                _ => lookup(&request("GetSoundlist()".into())?, v)?,
            };
            if !k.options.sound_title.is_empty()
                && !titles()?
                    .iter()
                    .any(|(n, name)| *n == i && name == &k.options.sound_title)
            {
                return Err("Список звуков изменился. Обнови выбор".into());
            }
            rc(&format!("DoPlaySound({i})"))
        }
        "soundpadremove" => {
            let index = v
                .parse::<u32>()
                .ok()
                .filter(|i| *i > 0)
                .ok_or("Укажи номер звука")?;
            if !titles()?.iter().any(|v| {
                v.0 == index && (k.options.sound_title.is_empty() || k.options.sound_title == v.1)
            }) {
                return Err("Нет такого номера".into());
            }
            rc(&format!("DoSelectIndex({index})"))?;
            rc("DoRemoveSelectedEntries(false)")
        }
        "soundpadpause" => rc("DoTogglePause()"),
        "soundpadplayrand" => rc("DoPlayRandomSound(true, true)"),
        "soundpadstop" => rc("DoStopSound()"),
        "soundpadrecordptt" => rc("DoStartRecording()"),
        _ => Err("Нет такой команды Soundpad".into()),
    }
}
fn lookup(xml: &str, title: &str) -> Result<u32, String> {
    let mut found = sounds(xml).filter(|(_, name)| name == title);
    let (idx, _) = found.next().ok_or("Звук не найден в Soundpad")?;
    if found.next().is_some() {
        return Err("Есть совпадения. Укажи номер".into());
    }
    Ok(idx)
}
#[test]
fn sound_titles() {
    let s = r#"<Soundlist><Sound index="4" title="Тест" /></Soundlist>"#;
    assert_eq!(lookup(s, "Тест").unwrap(), 4);
    assert!(lookup(&s.repeat(2), "Тест").is_err());
    assert!(lookup(s, "Тес").is_err());
}

enum Release {
    Keys(Vec<INPUT>),
    Sound(&'static str),
}
pub struct Hold {
    pub index: usize,
    start: Instant,
    release: Release,
}
impl Hold {
    pub fn begin(index: usize, k: &Key) -> Result<Self, String> {
        let release = if k.action == "ptt" {
            let keys = shadow::keys(k, &shadow::config())?;
            let mut events = events(&keys);
            let size = std::mem::size_of::<INPUT>() as i32;
            let n = unsafe { SendInput(keys.len() as u32, events.as_ptr(), size) } as usize;
            if n != keys.len() {
                if n > 0 {
                    unsafe {
                        SendInput(n as u32, events[events.len() - n..].as_ptr(), size);
                    }
                }
                return Err("Windows заблокировала ввод".into());
            }
            Release::Keys(events.split_off(n))
        } else {
            sound(k)?;
            Release::Sound(if k.action == "soundpadrecordptt" {
                "DoStopRecording()"
            } else {
                "DoStopSound()"
            })
        };
        Ok(Self {
            index,
            start: Instant::now(),
            release,
        })
    }
    pub fn expired(&self) -> bool {
        self.start.elapsed() >= Duration::from_secs(60)
    }
}
impl Drop for Hold {
    fn drop(&mut self) {
        match &self.release {
            Release::Keys(v) => unsafe {
                SendInput(
                    v.len() as u32,
                    v.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                );
            },
            Release::Sound(s) => {
                let _ = rc(s);
            }
        }
    }
}
