//! Host-side Steam events. No client addresses, window titles or input are retained.
use super::*;
use std::io::{Read, Seek, SeekFrom};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, FILETIME, SYSTEMTIME},
        Storage::FileSystem::FileTimeToLocalFileTime,
        System::{
            Registry::*, SystemInformation::GetLocalTime, Threading::*, Time::SystemTimeToFileTime,
        },
    },
    core::w,
};

fn seconds(t: FILETIME) -> u64 {
    ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) / 10_000_000
}
fn timestamp(t: &SYSTEMTIME) -> u64 {
    let mut ft = unsafe { std::mem::zeroed() };
    unsafe { SystemTimeToFileTime(t, &mut ft) };
    seconds(ft)
}
fn now() -> u64 {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    timestamp(&t)
}
fn steam() -> Option<(PathBuf, u64)> {
    unsafe {
        let mut pid = 0u32;
        let mut size = 4;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam\\ActiveProcess"),
            w!("pid"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut pid).cast(),
            &mut size,
        ) != 0
            || pid == 0
        {
            return None;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let mut times: [FILETIME; 4] = std::mem::zeroed();
        let mut local = std::mem::zeroed();
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0
            && GetProcessTimes(
                h,
                &mut times[0],
                &mut times[1],
                &mut times[2],
                &mut times[3],
            ) != 0
            && FileTimeToLocalFileTime(&times[0], &mut local) != 0;
        CloseHandle(h);
        if !ok {
            return None;
        }
        let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
        if !path.file_name()?.eq_ignore_ascii_case("steam.exe") {
            return None;
        }
        Some((
            path.parent()?.join("logs/streaming_log.txt"),
            seconds(local),
        ))
    }
}
fn event(line: &str) -> Option<(u64, &str)> {
    let (stamp, rest) = line.strip_prefix('[')?.split_once("][")?;
    let (_, text) = rest.split_once("] ")?;
    let mut n = stamp.split(['-', ' ', ':']).map(|v| v.parse::<u16>().ok());
    let t = SYSTEMTIME {
        wYear: n.next()??,
        wMonth: n.next()??,
        wDay: n.next()??,
        wHour: n.next()??,
        wMinute: n.next()??,
        wSecond: n.next()??,
        wDayOfWeek: 0,
        wMilliseconds: 0,
    };
    Some((timestamp(&t), text))
}
#[derive(Default)]
pub struct Monitor {
    birth: u64,
    offset: u64,
    pub started: u64,
    last: u64,
    pub previous: String,
}
impl Monitor {
    fn line(&mut self, line: &str) {
        let Some((at, text)) = event(line) else {
            return;
        };
        if at < self.birth || at == 0 {
            return;
        }
        if text.starts_with("Streaming started to ") {
            self.started = at;
            self.last = at;
            self.previous.clear();
        } else if text.starts_with(">>> Stopped desktop stream")
            || text.starts_with("Restoring default audio device: ")
            || text.starts_with("Streaming initialized and listening")
        {
            self.started = 0;
        } else if self.started != 0 {
            if let Some(name) = text.strip_prefix("Saving default audio device: ") {
                self.previous = name.to_owned();
            }
            if text.starts_with("Audio mix: start=")
                || text.starts_with("SynchronizeClientState()")
                || text.starts_with("CLIENT: Got control packet ")
                || text.starts_with(">>> Capture resolution set to ")
            {
                self.last = at;
            }
        }
    }
    fn read(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        let mut file = fs::File::open(path)?;
        let end = file.metadata()?.len();
        if end < self.offset {
            self.offset = 0;
        }
        if self.offset == end {
            return Ok(());
        }
        let start = self.offset.max(end.saturating_sub(2 * 1024 * 1024));
        file.seek(SeekFrom::Start(start))?;
        let mut buf = Vec::new();
        file.take(end - start).read_to_end(&mut buf)?;
        if let Some(i) = buf.iter().rposition(|b| *b == b'\n') {
            for line in String::from_utf8_lossy(&buf[..=i]).lines() {
                self.line(line)
            }
            self.offset = start + i as u64 + 1;
        }
        Ok(())
    }
    fn active(&self, time: u64) -> bool {
        self.started != 0 && self.last.abs_diff(time) < 100
    }
    pub fn scan(&mut self) -> bool {
        let Some((path, birth)) = steam() else {
            *self = Self::default();
            return false;
        };
        if self.birth != birth {
            *self = Self {
                birth,
                ..Default::default()
            };
            let _ = self.read(&path.with_file_name("streaming_log.previous.txt"));
            self.offset = 0;
        }
        let _ = self.read(&path);
        self.active(now())
    }
}

#[test]
fn only_current_host_stream() {
    let mut m = Monitor::default();
    let msg = |s: &str| format!("[2027-01-02 08:00:47][12.123] {s}");
    let t = event(&msg("start")).unwrap().0;
    m.line(&msg("Streaming initialized and listening on port 27031"));
    m.line(&msg("CLIENT: Got control packet test"));
    assert!(!m.active(t));
    m.birth = t + 1;
    m.line(&msg("Streaming started to test"));
    assert!(!m.active(t));
    m.birth = t;
    m.line(&msg("Streaming started to test"));
    assert!(m.active(t + 1));
    assert!(!m.active(t + 120));
    m.line(&msg(">>> Stopped desktop stream"));
    assert!(!m.active(t + 2));
}
#[test]
#[ignore = "read local Steam host log during streaming"]
fn live_play_host() {
    let mut m = Monitor::default();
    assert!(m.scan());
    assert!(m.scan());
    println!("start={} prior={}", m.started, m.previous);
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Return {
    session: u64,
    output: audio::Defaults,
    restored: bool,
}
fn path() -> Result<PathBuf> {
    Ok(audio_file()?.with_file_name("remote-play.json"))
}
impl Return {
    fn read() -> Result<Option<Self>> {
        let file = path()?;
        if !file.exists() {
            return Ok(None);
        }
        let data = fs::read(file).map_err(|e| e.to_string())?;
        serde_json::from_slice(&data)
            .map(Some)
            .map_err(|e| e.to_string())
    }
    fn save(&self) -> Result<()> {
        let file = path()?;
        let tmp = file.with_extension("tmp");
        fs::create_dir_all(file.parent().unwrap())
            .and_then(|_| fs::write(&tmp, serde_json::to_vec(self)?))
            .and_then(|_| fs::rename(tmp, file))
            .map_err(|e| format!("Не удалось сохранить выход до Remote Play ({e})"))
    }
}
fn virtual_device(name: &str) -> bool {
    name.contains("Steam Streaming")
}
pub fn physical(outputs: &audio::Defaults) -> bool {
    outputs[1].is_some() && outputs.iter().flatten().all(|d| !virtual_device(&d.1.name))
}
fn all(device: audio::Output) -> audio::Defaults {
    std::array::from_fn(|_| Some(device.clone()))
}
fn steam_device(input: bool) -> Result<audio::Output> {
    let name = if input {
        "(Steam Streaming Microphone)"
    } else {
        "(Steam Streaming Speakers)"
    };
    let mut devices = audio::endpoints(input)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|v| v.1.name.ends_with(name));
    let first = devices
        .next()
        .ok_or_else(|| format!("Устройство {name} недоступно"))?;
    if devices.next().is_some() {
        return Err(format!("Несколько устройств {name}"));
    }
    Ok(first)
}
fn previous(name: &str, local: Option<&audio::Defaults>) -> Result<audio::Defaults> {
    if let Some(prev) = local
        && physical(prev)
        && (name.is_empty() || prev[1].as_ref().is_some_and(|v| v.1.name == name))
    {
        return Ok(prev.clone());
    }
    if !name.is_empty() && !virtual_device(name) {
        let list = audio::endpoints(false).map_err(|e| e.to_string())?;
        let mut matches = list
            .into_iter()
            .filter(|v| v.1.name.eq_ignore_ascii_case(name));
        if let Some(device) = matches.next()
            && matches.next().is_none()
        {
            return Ok(all(device));
        }
    }
    let current = audio::render_defaults().map_err(|e| e.to_string())?;
    if physical(&current) {
        return Ok(current);
    }
    local
        .cloned()
        .ok_or("Не определён прежний аудиовыход. Настройки оставлены без изменений".into())
}
fn route(input: bool, device: audio::Output) -> Result<()> {
    if !crate::session::local_console() {
        return Err("Подключён RDP".into());
    }
    if !audio::set_defaults(input, &all(device))? {
        return Err("Windows не подтвердила смену звука".into());
    }
    Ok(())
}
pub fn enter(
    m: &mut Monitor,
    saved: &mut Option<Screens>,
    local: Option<&audio::Defaults>,
) -> Result<String> {
    let session = m.started;
    let old = Return::read()?;
    if old
        .as_ref()
        .is_some_and(|v| v.session == session && v.restored)
    {
        return Ok("Remote Play · ручной выбор экранов сохранён".into());
    }
    // Steam can replace the default output just before the host start event.
    let until = Instant::now() + Duration::from_secs(5);
    let (speaker, mic) = loop {
        if !m.scan() || session != m.started {
            return Err("Трансляция завершена".into());
        }
        let devices = steam_device(false).and_then(|s| Ok((s, steam_device(true)?)));
        if until <= Instant::now() || devices.is_ok() && !m.previous.is_empty() {
            break devices?;
        }
        thread::sleep(Duration::from_millis(250));
    };
    let output = match &old {
        Some(v) if !v.restored => v.output.clone(),
        _ => previous(&m.previous, local)?,
    };
    let before = Screens::current()?;
    let before_in = audio::defaults(true).map_err(|e| e.to_string())?;
    let before_out = audio::render_defaults().map_err(|e| e.to_string())?;
    Return {
        session,
        output,
        restored: false,
    }
    .save()?;
    // Change both endpoints before removing HDMI. Do not change levels or mute.
    let result = route(false, speaker.clone())
        .and_then(|_| route(true, mic.clone()))
        .and_then(|_| {
            switch(Dell, saved, true)?;
            route(false, speaker)?;
            route(true, mic)
        });
    if let Err(mut err) = result {
        if crate::session::local_console() {
            if Screens::current().is_ok_and(|s| !s.same(&before)) && before.apply(false).is_err() {
                err.push_str(" · Проверьте экраны")
            }
            let input_ok = matches!(audio::set_defaults(true, &before_in), Ok(true));
            let output_ok = matches!(audio::set_defaults(false, &before_out), Ok(true));
            if !input_ok || !output_ok {
                err.push_str(" · Проверьте звук")
            } else if Screens::current().is_ok_and(|s| s.same(&before)) {
                if let Some(prior) = old {
                    prior.save()?;
                } else {
                    fs::remove_file(path()?).map_err(|e| e.to_string())?;
                }
            }
        }
        return Err(err);
    }
    Ok("Remote Play · Dell 1, звук и микрофон Steam".into())
}

pub fn restore() -> Result<()> {
    let Some(mut state) = Return::read()? else {
        return Ok(());
    };
    if state.restored {
        return Ok(());
    }
    let mic = audio::fifine_endpoint().map_err(|e| e.to_string())?;
    let mic_ok = mic.is_some_and(|d| route(true, d).is_ok());
    // HDMI sound can enumerate several seconds after the screen.
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if !crate::session::local_console() {
            return Err("Подключён RDP".into());
        }
        if audio::set_render_defaults(&state.output)? {
            break;
        }
        if Instant::now() >= until {
            return Err(
                "Прежний аудиовыход недоступен. Подключите его и нажмите «Все мониторы» ещё раз."
                    .into(),
            );
        }
        thread::sleep(Duration::from_millis(400));
    }
    if !mic_ok {
        return Err("Fifine недоступен. Подключите его и нажмите «Все мониторы» ещё раз.".into());
    }
    state.restored = true;
    state.save()
}

#[test]
#[ignore = "read only: check host, previous output and both Steam endpoints"]
fn live_play_routing() {
    let mut host = Monitor::default();
    assert!(host.scan());
    if let Some(saved) = Return::read().unwrap() {
        assert!(physical(&saved.output));
        println!(
            "return target={:?}",
            saved.output[1].as_ref().map(|v| &v.1.name)
        );
    } else {
        assert!(physical(&previous(&host.previous, None).unwrap()));
    }
    for input in [false, true] {
        let dev = steam_device(input).unwrap();
        let current = audio::defaults(input).unwrap();
        println!(
            "{} selected={}",
            dev.1.name,
            current.iter().all(|v| v.as_ref() == Some(&dev))
        );
    }
    let layout = Screens::current().unwrap();
    let full = layout.extended(None).unwrap();
    let dell = full.target(Dell).unwrap();
    dell.validate().unwrap();
    println!("Dell active={}", layout.same(&dell));
}
