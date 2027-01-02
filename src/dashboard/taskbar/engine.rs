use super::*;
use std::collections::{HashMap, VecDeque};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};

const STYLER_DLL: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/target/xaml-styler/ShellStylerTAP.dll"
));
const STYLER_VERSION: &str = env!("XAML_STYLER_VERSION");

unsafe extern "C" {
    fn xaml_styler_connect(pid: u32, dll_path: *const u16, pipe_name: *const u16) -> i32;
    fn xaml_styler_create_pipe(pipe_name: *const u16) -> HANDLE;
    fn xaml_styler_grant_package_rx(path: *const u16) -> i32;
    fn xaml_styler_find_pid(exe_name: *const u16) -> u32;
    fn xaml_styler_pipe_accept(pipe: HANDLE, timeout_ms: u32) -> i32;
    fn xaml_styler_pipe_read(pipe: HANDLE, buf: *mut u8, cap: u32, timeout_ms: u32) -> i32;
    fn xaml_styler_pipe_write(pipe: HANDLE, buf: *const u8, len: u32, timeout_ms: u32) -> i32;
}

pub(super) const MENUS: [(&str, &str, &str, &str); 10] = [
    ("start", "Пуск", "Win", "StartMenuExperienceHost.exe"),
    ("search", "Поиск", "Win + S", "SearchHost.exe"),
    (
        "notifications",
        "Уведомления",
        "Win + N",
        "ShellExperienceHost.exe",
    ),
    (
        "calendar",
        "Календарь",
        "Клик по дате и времени",
        "ShellExperienceHost.exe",
    ),
    (
        "quick_settings",
        "Быстрые настройки",
        "Win + A",
        "ShellHost.exe",
    ),
    (
        "tray_overflow",
        "Скрытые значки",
        "Стрелка вверх в трее",
        "explorer.exe",
    ),
    (
        "taskbar_menu",
        "Меню панели",
        "ПКМ по панели, ярлыкам, звуку, сети и часам",
        "explorer.exe",
    ),
    ("start_menu_ctx", "Меню «Пуска»", "Win + X", "explorer.exe"),
    ("input_switcher", "Раскладка", "Win + Space", "explorer.exe"),
    (
        "desktop_menu",
        "Меню рабочего стола",
        "ПКМ по рабочему столу",
        "explorer.exe",
    ),
];

struct HostDef {
    exe: &'static str,
    label: &'static str,
    groups: &'static [&'static str],
}

const HOSTS: [HostDef; 5] = [
    HostDef {
        exe: "explorer.exe",
        label: "Панель и меню",
        groups: &[
            "taskbar",
            "tray_overflow",
            "taskbar_menu",
            "start_menu_ctx",
            "input_switcher",
            "desktop_menu",
        ],
    },
    HostDef {
        exe: "StartMenuExperienceHost.exe",
        label: "Пуск",
        groups: &["start"],
    },
    HostDef {
        exe: "SearchHost.exe",
        label: "Поиск",
        groups: &["search"],
    },
    HostDef {
        exe: "ShellExperienceHost.exe",
        label: "Уведомления/Календарь",
        groups: &["notifications", "calendar", "quick_settings", "taskbar_menu"],
    },
    HostDef {
        exe: "ShellHost.exe",
        label: "Быстрые настройки",
        groups: &["quick_settings", "notifications", "calendar", "taskbar_menu"],
    },
];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

pub(super) fn abgr_to_argb(tint: u32) -> u32 {
    let [r, g, b, a] = tint.to_le_bytes();
    u32::from_be_bytes([a, r, g, b])
}

pub(super) fn style_command(group: &str, style: Style) -> String {
    let argb = abgr_to_argb(style.tint);
    format!(
        "STYLE {group} {} {argb:08X} {:.2} {}\n",
        style.mode,
        style.radius,
        u8::from(style.line)
    )
}

fn ensure_dll(dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = format!("ShellStylerTAP-{STYLER_VERSION}.dll");
    let target = dir.join(&name);
    let expected_hash = crate::mic_tray::sha256_hex(STYLER_DLL);
    let valid = fs::read(&target)
        .ok()
        .is_some_and(|b| b.len() == STYLER_DLL.len() && crate::mic_tray::sha256_hex(&b) == expected_hash);
    if !valid {
        let tmp = dir.join(format!("{name}.tmp"));
        fs::write(&tmp, STYLER_DLL).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    }
    let w = wide_path(&target);
    unsafe {
        xaml_styler_grant_package_rx(w.as_ptr());
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let fname = entry.file_name();
            let s = fname.to_string_lossy();
            if s.starts_with("ShellStylerTAP-") && s.ends_with(".dll") && s != name {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(target)
}

struct Pipe {
    handle: HANDLE,
    pending: String,
}

impl Pipe {
    fn create(name: &str) -> Result<Self> {
        let w = wide(name);
        let h = unsafe { xaml_styler_create_pipe(w.as_ptr()) };
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return Err(format!("pipe err {}", unsafe {
                windows_sys::Win32::Foundation::GetLastError()
            }));
        }
        Ok(Self {
            handle: h,
            pending: String::new(),
        })
    }

    fn accept(&self, timeout_ms: u32) -> bool {
        unsafe { xaml_styler_pipe_accept(self.handle, timeout_ms) != 0 }
    }

    fn write_str(&self, s: &str) -> bool {
        unsafe { xaml_styler_pipe_write(self.handle, s.as_ptr(), s.len() as u32, 1500) != 0 }
    }

    fn read_line(&mut self, timeout_ms: u32) -> Option<String> {
        let start = Instant::now();
        loop {
            if let Some(pos) = self.pending.find('\n') {
                let mut line = self.pending[..pos].to_owned();
                self.pending.drain(..=pos);
                while line.ends_with('\r') {
                    line.pop();
                }
                return Some(line);
            }
            let elapsed = start.elapsed().as_millis() as u32;
            if elapsed >= timeout_ms {
                return None;
            }
            let mut buf = [0u8; 2048];
            let n = unsafe {
                xaml_styler_pipe_read(
                    self.handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    timeout_ms - elapsed,
                )
            };
            if n <= 0 {
                return None;
            }
            self.pending
                .push_str(&String::from_utf8_lossy(&buf[..n as usize]));
        }
    }

    fn send_cmd(&mut self, cmd: &str) -> Option<String> {
        if !self.write_str(cmd) {
            return None;
        }
        self.read_line(1500)
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

struct HostState {
    def: &'static HostDef,
    pid: u32,
    pipe: Option<Pipe>,
    retry_at: Instant,
    ready_since: Option<Instant>,
    checked_at: Option<Instant>,
    resets: VecDeque<Instant>,
    sent: HashMap<String, Style>,
    note: String,
}

impl HostState {
    fn new(def: &'static HostDef) -> Self {
        Self {
            def,
            pid: 0,
            pipe: None,
            retry_at: Instant::now(),
            ready_since: None,
            checked_at: None,
            resets: VecDeque::new(),
            sent: HashMap::new(),
            note: "Ожидание".into(),
        }
    }

    fn drop_pipe(&mut self, detach: bool) {
        if let Some(mut p) = self.pipe.take()
            && detach
        {
            let _ = p.send_cmd("DETACH\n");
        }
        self.sent.clear();
    }

    fn restore(&mut self) {
        if let Some(p) = &mut self.pipe {
            if p.send_cmd("RESTORE\n").is_some() {
                self.sent.clear();
            } else {
                self.drop_pipe(false);
            }
        }
    }

    fn wanted_styles(&self, config: &Value, taskbar_style: Style) -> Vec<(&'static str, Style)> {
        let mut out = Vec::with_capacity(self.def.groups.len());
        for &g in self.def.groups {
            let st = if g == "taskbar" {
                taskbar_style
            } else {
                menu_style(config, g)
            };
            out.push((g, st));
        }
        out
    }

    fn sync(
        &mut self,
        dll: &Path,
        config: &Value,
        taskbar_style: Style,
        explorer_bar: HWND,
        explorer_ready: bool,
    ) {
        // Stable shells do not need a full system process snapshot on each
        // 350 ms style tick. Style changes still go out immediately.
        let pid = if self.pipe.is_some()
            && self.checked_at.is_some_and(|at| at.elapsed() < Duration::from_secs(5))
        {
            self.pid
        } else {
            if self.pipe.is_none() && Instant::now() < self.retry_at { return; }
            self.checked_at = Some(Instant::now());
            unsafe { xaml_styler_find_pid(wide(self.def.exe).as_ptr()) }
        };
        if pid == 0 {
            if self.pipe.is_some() {
                self.drop_pipe(false);
                self.resets.push_back(Instant::now());
            }
            self.pid = 0;
            self.ready_since = None;
            self.retry_at = Instant::now() + Duration::from_secs(3);
            self.note = "Не запущен".into();
            return;
        }
        if self.pid != 0 && self.pid != pid {
            if self.pipe.is_some() {
                self.resets.push_back(Instant::now());
            }
            self.drop_pipe(false);
            self.ready_since = None;
            self.retry_at = Instant::now();
        }
        self.pid = pid;

        if self.pipe.is_none() {
            if Instant::now() < self.retry_at {
                return;
            }
            if self.def.exe == "explorer.exe" {
                if explorer_bar.is_null() || !explorer_ready {
                    self.ready_since = None;
                    self.note = "Ожидание XAML".into();
                    return;
                }
                if self
                    .ready_since
                    .get_or_insert_with(Instant::now)
                    .elapsed()
                    < Duration::from_secs(2)
                {
                    self.note = "Подготовка панели…".into();
                    return;
                }
            }
            while self
                .resets
                .front()
                .is_some_and(|t| t.elapsed() > Duration::from_secs(60))
            {
                self.resets.pop_front();
            }
            if self.resets.len() >= 3 {
                self.note = "Защита процесса · пауза".into();
                self.retry_at = Instant::now() + Duration::from_secs(60);
                return;
            }
            let pipe_name = format!(r"\\.\pipe\my-devices-xaml-{pid}");
            let pipe = match Pipe::create(&pipe_name) {
                Ok(p) => p,
                Err(e) => {
                    self.note = e;
                    self.retry_at = Instant::now() + Duration::from_secs(10);
                    return;
                }
            };
            let dll_w = wide_path(dll);
            let pipe_w = wide(&pipe_name);
            let hr = unsafe { xaml_styler_connect(pid, dll_w.as_ptr(), pipe_w.as_ptr()) };
            if hr < 0 {
                let hr_u = hr as u32;
                self.note = match hr_u {
                    0x80070490 => "Ожидание открытия".into(),
                    0x800700AA | 0x80070102 if self.def.exe == "explorer.exe" => {
                        "Занято другим TAP (перезапусти Проводник)".into()
                    }
                    _ => format!("Ошибка {hr_u:08X}"),
                };
                let wait = if hr_u == 0x80070490 { 2 } else { 10 };
                self.retry_at = Instant::now() + Duration::from_secs(wait);
                return;
            }
            if !pipe.accept(4000) {
                self.note = "Таймаут канала".into();
                self.retry_at = Instant::now() + Duration::from_secs(5);
                return;
            }
            let mut pipe = pipe;
            let Some(hello) = pipe.read_line(2000) else {
                self.note = "Нет ответа HELLO".into();
                self.retry_at = Instant::now() + Duration::from_secs(5);
                return;
            };
            if !hello.starts_with("HELLO ") {
                self.note = "Неверный ответ".into();
                self.retry_at = Instant::now() + Duration::from_secs(5);
                return;
            }
            self.pipe = Some(pipe);
            self.sent.clear();
        }

        let wanted = self.wanted_styles(config, taskbar_style);
        let mut active_count = 0usize;
        let mut failed = false;
        if let Some(p) = &mut self.pipe {
            for (group, st) in wanted {
                if st.mode != 0 {
                    active_count += 1;
                }
                if self.sent.get(group) == Some(&st) {
                    continue;
                }
                let cmd = style_command(group, st);
                if p.send_cmd(&cmd).is_some() {
                    self.sent.insert(group.to_owned(), st);
                } else {
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            self.drop_pipe(false);
            self.note = "Переподключение…".into();
            self.retry_at = Instant::now() + Duration::from_secs(2);
            return;
        }
        self.note = if active_count > 0 {
            format!("Включено групп · {active_count}")
        } else {
            "Подключено".into()
        };
    }

    fn dump(&mut self) -> String {
        let Some(p) = &mut self.pipe else {
            return format!("=== {} ({}): disconnected ({}) ===\n", self.def.exe, self.def.label, self.note);
        };
        if !p.write_str("DUMP 350\n") {
            self.drop_pipe(false);
            return format!("=== {} ({}): write failed ===\n", self.def.exe, self.def.label);
        }
        let mut out = format!("=== {} (pid={}) ===\n", self.def.exe, self.pid);
        for _ in 0..450 {
            let Some(line) = p.read_line(1500) else {
                out.push_str("(read timeout)\n");
                break;
            };
            out.push_str(&line);
            out.push('\n');
            if line == "END_DUMP" {
                break;
            }
        }
        out
    }

    fn needs_connection(&self, config: &Value, taskbar_active: bool) -> bool {
        if self.pipe.is_some() {
            return true;
        }
        for &g in self.def.groups {
            if g == "taskbar" {
                if taskbar_active {
                    return true;
                }
            } else if menu_style(config, g).mode != 0 {
                return true;
            }
        }
        false
    }
}

pub(super) fn menu_style(config: &Value, id: &str) -> Style {
    let v = &config["shell_menus"][id];
    if v["enabled"] != true {
        return Style {
            mode: 0,
            tint: 0,
            radius: 0.,
            line: false,
        };
    }
    Style { line: v["show_border"] != false, ..Style::read(v) }
}

// Previously loaded styling libraries can outlive the application. Never
// stack a different build on top of a busy one in the same desktop session.
fn older_style_busy(dir: &Path) -> bool {
    let current = format!("ShellStylerTAP-{STYLER_VERSION}.dll");
    let Ok(files) = fs::read_dir(dir) else { return false };
    files.flatten().any(|file| {
        let name = file.file_name();
        let name = name.to_string_lossy();
        name.starts_with("ShellStylerTAP-") && name.ends_with(".dll") && name != current
            && fs::OpenOptions::new().write(true).open(file.path()).is_err()
    })
}

#[test]
fn busy_previous_style_blocks_only_appearance_until_released() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = std::env::temp_dir().join(format!("md-style-lock-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("ShellStylerTAP-test-previous.dll");
    let lock = fs::OpenOptions::new().create_new(true).write(true).share_mode(0).open(&file).unwrap();
    assert!(older_style_busy(&dir));
    drop(lock);
    assert!(!older_style_busy(&dir));
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}

pub(super) fn run_engine(rx: mpsc::Receiver<()>) {
    let Ok(dir) = folder() else { return };
    let config = dir.join("appearance.json");
    let status = dir.join("state.txt");
    let dump_req = dir.join("dump.req");
    let dump_out = dir.join("xaml-dump.txt");
    if older_style_busy(&dir) {
        let _ = fs::write(&status, "Оформление приостановлено · занята предыдущая версия\nПосле обновления выйдите из учётной записи Windows и войдите снова. Устройства продолжают работать.");
        return;
    }
    let dll = match ensure_dll(&dir) {
        Ok(p) => p,
        Err(e) => {
            let _ = fs::write(&status, format!("XAML-движок · {e}"));
            return;
        }
    };
    let mut hosts: Vec<HostState> = HOSTS.iter().map(HostState::new).collect();
    let mut last_status = String::new();
    let mut dump_warning = String::new();
    let mut stamp = None;
    let mut settings = Value::Null;
    let started = Instant::now();
    let mut first_bar = None;
    let mut shell_restarted = false;

    loop {
        let modified = fs::metadata(&config).and_then(|m| m.modified()).ok();
        if stamp != modified {
            stamp = modified;
            settings = load("appearance.json").unwrap_or_default();
        }
        let bar = unsafe { FindWindowW(w!("Shell_TrayWnd"), std::ptr::null()) };
        let active = settings["active"] == true;
        // Stop automatic retries after an early Explorer restart. Do not
        // repeat the failing startup sequence on a fresh desktop.
        if active && !bar.is_null() && crate::session::local_console() {
            let (original, since) = first_bar.get_or_insert((bar, Instant::now()));
            if *original != bar && since.elapsed() < Duration::from_secs(30) {
                shell_restarted = true;
            }
        }
        if !active {
            first_bar = None;
            shell_restarted = false;
        }
        let pause = if !active {
            Some("Системное оформление")
        } else if shell_restarted {
            Some("Оформление приостановлено · панель Windows перезапустилась")
        } else if external() {
            Some("Закрой TranslucentTB в трее")
        } else if bar.is_null() || !crate::session::local_console() {
            Some("Ожидание локального сеанса")
        } else {
            None
        };

        let status_text = if let Some(msg) = pause {
            for h in &mut hosts {
                if !h.sent.is_empty() { h.restore(); }
            }
            msg.to_owned()
        } else {
            let bridge = unsafe {
                FindWindowExW(
                    bar,
                    null_mut(),
                    w!("Windows.UI.Composition.DesktopWindowContentBridge"),
                    w!("DesktopWindowXamlSource"),
                )
            };
            let explorer_ready = !bridge.is_null();
            let bars = state::bars(&settings);
            let tb_style = bars
                .first()
                .map(|&(_, s)| s)
                .unwrap_or_else(|| Style::read(&settings[STATES[0].0]));
            let tb_active = (0..STATES.len()).any(|i| {
                (i == 0 || settings[STATES[i].0]["enabled"] == true)
                    && Style::read(&settings[STATES[i].0]).mode != 0
            });
            let mut connected = 0usize;
            let mut lines = Vec::with_capacity(hosts.len() + 1);
            // Give the device dashboard time to start. Avoid simultaneous
            // initial layout work in all five Windows surfaces.
            for (index, h) in hosts.iter_mut().enumerate() {
                if h.needs_connection(&settings, tb_active) {
                    if started.elapsed() < Duration::from_millis(1200 + index as u64 * 850) {
                        h.note = "Ожидание запуска".into();
                    } else {
                        h.sync(&dll, &settings, tb_style, bar, explorer_ready);
                    }
                } else {
                    h.note = "Системный".into();
                }
                if h.pipe.is_some() {
                    connected += 1;
                }
                lines.push(format!("{}: {}", h.def.label, h.note));
            }
            format!("XAML-движок · подключено {connected}/{}\n{}", hosts.len(), lines.join("\n"))
        };

        let status_text = if pause.is_none() && !dump_warning.is_empty() {
            format!("{status_text}\n{dump_warning}")
        } else { status_text };
        if last_status != status_text {
            let _ = fs::write(&status, &status_text);
            last_status = status_text;
        }

        if dump_req.exists() {
            let _ = fs::remove_file(&dump_req);
            let mut text = String::new();
            dump_warning.clear();
            for h in &mut hosts {
                let report = h.dump();
                if report.contains("(read timeout)") || report.contains("write failed") {
                    dump_warning.push_str(&format!("{} · нет ответа при последнем снимке XAML\n", h.def.label));
                }
                text.push_str(&report);
                text.push('\n');
            }
            let _ = fs::write(&dump_out, text);
        }

        let any_pipe = hosts.iter().any(|h| h.pipe.is_some());
        let delay = if any_pipe { 350 } else { 1000 };
        if !matches!(
            rx.recv_timeout(Duration::from_millis(delay)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }

    for h in &mut hosts {
        h.drop_pipe(true);
    }
    let _ = fs::remove_file(status);
}

#[test]
fn converts_abgr_to_argb_and_formats_command() {
    let st = Style::read(&json!({"accent": "acrylic", "color": "#12345678", "blur_radius": 9.0, "show_line": false}));
    assert_eq!(st.mode, 4);
    assert_eq!(abgr_to_argb(st.tint), 0x78123456);
    assert_eq!(style_command("start", st), "STYLE start 4 78123456 0.00 0\n");
    let blur = Style::read(&json!({"accent": "blur", "color": "#AA112233", "blur_radius": 24.0, "show_line": true}));
    assert_eq!(style_command("taskbar", blur), "STYLE taskbar 3 33AA1122 24.00 1\n");
}
