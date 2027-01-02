use super::*;
use std::{
    ffi::c_void,
    fs,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    ptr::null_mut,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::{
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
    core::w,
};
type Result<T> = std::result::Result<T, String>;
const HASH: &str = "ee4051d9e1805dc9b940caa77816423f9cba31a9f9b5ea51db840405d365d19c";
unsafe extern "C" {
    fn panel_connect(path: *const u16, service: *mut *mut c_void) -> i32;
    fn panel_appearance(
        service: *mut c_void,
        hwnd: HWND,
        mode: i32,
        color: u32,
        radius: f32,
        line: i32,
    ) -> i32;
    fn panel_disconnect(service: *mut c_void, restore: i32);
}
fn folder() -> Result<PathBuf> {
    preference_path()
        .map(|p| p.with_file_name("Taskbar"))
        .ok_or("Нет LOCALAPPDATA".into())
}
fn external() -> bool {
    unsafe {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError},
            System::Threading::OpenMutexW,
        };
        let mutex = OpenMutexW(0x00100000, 0, w!("344635E9-9AE4-4E60-B128-D53E25AB70A7"));
        if !mutex.is_null() {
            CloseHandle(mutex);
            return true;
        }
        GetLastError() == ERROR_ACCESS_DENIED
            || !FindWindowW(w!("TrayWindow"), w!("TranslucentTB")).is_null()
    }
}
struct Service {
    ptr: *mut c_void,
    _file: fs::File,
}
impl Service {
    fn connect() -> Result<Self> {
        if external() {
            return Err("Закрой TranslucentTB в трее".into());
        }
        let path = folder()?.join("ExplorerTAP.dll");
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .map_err(|_| "Не найден ExplorerTAP 2026.4")?;
        if file.metadata().map(|m| m.len()).ok() != Some(575920)
            || crate::mic_tray::sha256_hex(
                &fs::read(&path).map_err(|_| "Ошибка чтения ExplorerTAP")?,
            ) != HASH
        {
            return Err("Неизвестная версия ExplorerTAP".into());
        }
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut ptr = null_mut();
        let hr = unsafe { panel_connect(wide.as_ptr(), &mut ptr) };
        if hr < 0 || ptr.is_null() {
            return Err(format!("ExplorerTAP · {hr:08X}"));
        }
        Ok(Self { ptr, _file: file })
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        unsafe { panel_disconnect(self.ptr, i32::from(!external())) }
    }
}

#[test]
#[ignore = "manual taskbar appearance check, requires ExplorerTAP and no standalone client"]
fn live_taskbar_effect() {
    assert_eq!(std::env::var("TASKBAR_PREVIEW").as_deref(), Ok("1"));
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let service = Service::connect().unwrap();
        let bar = FindWindowW(w!("Shell_TrayWnd"), std::ptr::null());
        for (mode, tint) in [(1, 0xff885533), (4, 0)] {
            let hr = panel_appearance(service.ptr, bar, mode, tint, 9., 0);
            println!("style {mode}: {hr:08X}");
            assert!(hr >= 0);
            std::thread::sleep(Duration::from_secs(3));
        }
        drop(service);
        CoUninitialize();
    }
}

mod state;
use serde_json::{Value, json};
use std::{sync::mpsc, thread};
const STATES: [(&str, &str); 7] = [
    ("desktop_appearance", "Рабочий стол"),
    ("visible_window_appearance", "Открыто окно"),
    ("maximized_window_appearance", "Окно развёрнуто"),
    ("start_opened_appearance", "Открыт «Пуск»"),
    ("search_opened_appearance", "Открыт поиск"),
    ("task_view_opened_appearance", "Представление задач"),
    ("battery_saver_appearance", "Энергосбережение"),
];
const MODES: [(&str, &str); 5] = [
    ("normal", "Системный"),
    ("opaque", "Сплошной"),
    ("clear", "Прозрачный"),
    ("blur", "Размытие"),
    ("acrylic", "Акрил"),
];
fn defaults() -> Value {
    let mut value = json!({});
    for (i, (key, _)) in STATES.iter().enumerate() {
        value[*key] = json!({"accent":if i==6{"opaque"}else{"acrylic"},"color":"#00000000","blur_radius":9.0,"show_line":false,"show_peek":i!=0&&i!=5});
        if i != 0 {
            value[*key]["enabled"] = (i != 6).into()
        }
    }
    value
}
#[derive(Clone, Copy, PartialEq, Debug)]
struct Style {
    mode: i32,
    tint: u32,
    radius: f32,
    line: bool,
}
impl Style {
    fn read(v: &Value) -> Self {
        let mode = MODES
            .iter()
            .position(|(id, _)| v["accent"] == *id)
            .unwrap_or(0) as i32;
        let hex = v["color"].as_str().unwrap_or("").trim_start_matches('#');
        let mut n = u32::from_str_radix(hex, 16).unwrap_or(0);
        if hex.len() == 6 {
            n = n << 8 | 255
        }
        Self {
            mode,
            tint: n.swap_bytes(),
            radius: if mode == 3 {
                v["blur_radius"].as_f64().unwrap_or(9.).clamp(0., 750.) as f32
            } else {
                0.
            },
            line: v["show_line"] == true,
        }
    }
}
fn parse(text: &str) -> Result<Value> {
    let text = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|s| !s.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    for (key, label) in STATES {
        if !MODES.iter().any(|(id, _)| v[key]["accent"] == *id) {
            return Err(format!("Проверь режим «{label}»"));
        }
    }
    Ok(v)
}
fn load(name: &str) -> Result<Value> {
    parse(&fs::read_to_string(folder()?.join(name)).map_err(|e| e.to_string())?)
}
fn save(v: &Value) -> Result<()> {
    let dir = folder()?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("appearance.tmp");
    fs::write(
        &tmp,
        serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?,
    )
    .and_then(|_| fs::rename(tmp, dir.join("appearance.json")))
    .map_err(|e| e.to_string())
}
pub(crate) struct Worker(mpsc::Sender<()>, Option<thread::JoinHandle<()>>);
impl Worker {
    pub(crate) fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || unsafe {
            use windows_sys::Win32::{
                Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError},
                System::Threading::CreateMutexW,
            };
            let lock = CreateMutexW(
                std::ptr::null(),
                0,
                w!("Local\\my-devices-taskbar-appearance"),
            );
            if lock.is_null() {
                return;
            }
            if GetLastError() != ERROR_ALREADY_EXISTS
                && CoInitializeEx(None, COINIT_MULTITHREADED).is_ok()
            {
                run(rx);
                CoUninitialize();
            }
            CloseHandle(lock);
        });
        Self(tx, Some(worker))
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.send(());
        if let Some(t) = self.1.take() {
            let _ = t.join();
        }
    }
}
fn run(rx: mpsc::Receiver<()>) {
    let Ok(dir) = folder() else { return };
    let config = dir.join("appearance.json");
    let status = dir.join("state.txt");
    let mut last = String::new();
    let mut show = |msg: &str| {
        if last != msg {
            let _ = fs::write(&status, msg);
            last = msg.into()
        }
    };
    let mut service = None;
    let mut stamp = None;
    let mut settings = Value::Null;
    let mut previous = Vec::new();
    let mut shell = null_mut();
    let mut retry = Instant::now();
    let mut ready_since: Option<Instant> = None;
    let mut warm = 0u8;
    let mut resets = std::collections::VecDeque::new();
    loop {
        let modified = fs::metadata(&config).and_then(|m| m.modified()).ok();
        if stamp != modified {
            stamp = modified;
            settings = load("appearance.json").unwrap_or_default();
            retry = Instant::now();
            previous.clear();
        }
        let bar = unsafe { FindWindowW(w!("Shell_TrayWnd"), std::ptr::null()) };
        let enabled = settings["active"] == true;
        let pause = if !enabled {
            Some("Системное оформление")
        } else if external() {
            Some("Закрой TranslucentTB в трее")
        } else if bar.is_null() || !crate::session::local_console() {
            Some("Ожидание локального сеанса")
        } else {
            None
        };
        if shell != bar || pause.is_some() {
            ready_since = None;
            if shell != bar && service.is_some() {
                resets.push_back(Instant::now());
            }
            service = None;
            previous.clear();
            shell = bar;
        }
        if let Some(message) = pause {
            show(message)
        } else {
            if service.is_none() && Instant::now() >= retry {
                // Explorer publishes Shell_TrayWnd before its XAML island is initialized.
                // Entering the synchronous service call too early can block it for 35 s.
                let bridge = unsafe {
                    FindWindowExW(
                        bar,
                        null_mut(),
                        w!("Windows.UI.Composition.DesktopWindowContentBridge"),
                        w!("DesktopWindowXamlSource"),
                    )
                };
                if bridge.is_null() {
                    ready_since = None;
                }
                if bridge.is_null()
                    || ready_since.get_or_insert_with(Instant::now).elapsed()
                        < Duration::from_secs(2)
                {
                    show("Ожидание готовности панели Windows…");
                    if !matches!(
                        rx.recv_timeout(Duration::from_millis(250)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                    continue;
                }
                while resets
                    .front()
                    .is_some_and(|t: &Instant| t.elapsed() > Duration::from_secs(60))
                {
                    resets.pop_front();
                }
                if resets.len() >= 3 {
                    show("Защита Проводника · оформление приостановлено");
                    retry = Instant::now() + Duration::from_secs(60);
                } else {
                    show("Подключение к панели задач…");
                    match Service::connect() {
                        Ok(s) => {
                            service = Some(s);
                            warm = 3;
                        }
                        Err(e) => {
                            show(&e);
                            let seconds = if e.ends_with("800401E3") { 2 } else { 15 };
                            retry = Instant::now() + Duration::from_secs(seconds)
                        }
                    }
                }
            }
            if let Some(s) = &service {
                let bars = state::bars(&settings);
                if warm > 0 || previous != bars {
                    let mut code = 0;
                    for &(h, style) in &bars {
                        code = unsafe {
                            panel_appearance(
                                s.ptr,
                                h,
                                style.mode,
                                style.tint,
                                style.radius,
                                i32::from(style.line),
                            )
                        };
                        if code < 0 {
                            break;
                        }
                    }
                    if code < 0 {
                        show(&format!("Панель задач · ошибка {code:08X}"));
                        service = None;
                        previous.clear();
                        retry = Instant::now() + Duration::from_secs(5);
                    } else {
                        show(&format!("Активно · панелей Windows — {}", bars.len()));
                        warm = warm.saturating_sub(1);
                        previous = bars;
                    }
                }
            }
        }
        let delay = if service.is_some() { 350 } else { 1000 };
        if !matches!(
            rx.recv_timeout(Duration::from_millis(delay)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    drop(service);
    let _ = fs::remove_file(status);
}

#[test]
fn imports_rgba_and_all_appearances() {
    let mut c = defaults();
    c["desktop_appearance"]["color"] = "#12345678".into();
    let v = parse(&format!("// exported\n{c}")).unwrap();
    assert_eq!(Style::read(&v["desktop_appearance"]).tint, 0x78563412);
    assert!(parse("{}").is_err());
    assert_eq!(Style::read(&v[STATES[1].0]), Style::read(&v[STATES[2].0]));
}

const ALL: usize = STATES.len();

// Only style fields belong to the common editor. Preserve per-state filters and peek.
fn apply_all(config: &mut Value, style: &Value) {
    for (i, (k, _)) in STATES.iter().enumerate() {
        for field in ["accent", "color", "blur_radius", "show_line"] {
            if let Some(v) = style.get(field) {
                config[*k][field] = v.clone();
            }
        }
        if i > 0 {
            config[*k]["enabled"] = true.into();
        }
    }
}
#[test]
fn shared_style_preserves_rules_and_exclusions() {
    let mut c = defaults();
    c[STATES[1].0]["rules"] = json!({"process_name":{"game.exe":{"accent":"clear"}}});
    let before = c.clone();
    let v = json!({"accent":"blur","color":"#12345678","blur_radius":17,"show_line":true});
    apply_all(&mut c, &v);
    for (i, (k, _)) in STATES.iter().enumerate() {
        assert_eq!(Style::read(&c[*k]), Style::read(&v));
        assert_eq!(c[*k]["rules"], before[*k]["rules"]);
        assert_eq!(c[*k]["show_peek"], before[*k]["show_peek"]);
        assert_eq!(c[*k]["enabled"] == true, i != 0);
    }
}
pub(super) struct Editor {
    value: Value,
    tab: usize,
    status: String,
    read_at: Instant,
    error: String,
    advanced: Option<String>,
}
impl Editor {
    pub fn new() -> Self {
        let value = load("appearance.json")
            .or_else(|_| load("original.json"))
            .unwrap_or_else(|_| defaults());
        Self {
            value,
            tab: 0,
            status: String::new(),
            error: String::new(),
            advanced: None,
            read_at: Instant::now() - Duration::from_secs(5),
        }
    }
    pub fn show(&mut self, ui: &mut Ui) {
        if self.read_at.elapsed() >= Duration::from_millis(700) {
            self.status = folder()
                .ok()
                .and_then(|dir| fs::read_to_string(dir.join("state.txt")).ok())
                .unwrap_or_default();
            self.read_at = Instant::now()
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let mut enabled = self.value["active"] == true;
        let note = if !enabled {
            "Системное оформление"
        } else if self.status.is_empty() {
            "Ожидание панели задач"
        } else {
            &self.status
        };
        let note = note.to_owned();
        panel().show(ui, |ui| self.controls(ui, &note, &mut enabled));
    }
    fn controls(&mut self, ui: &mut Ui, note: &str, enabled: &mut bool) {
        if !disclosure(
            ui,
            "taskbar-style",
            "Панель задач · Оформление Windows",
            note,
            "Настроить",
            |p, c| {
                for (dy, col) in [(-4., MUTED), (1., SUN)] {
                    p.rect_stroke(
                        Rect::from_center_size(c + vec2(0., dy), vec2(21., 10.)),
                        3,
                        Stroke::new(1.4, col),
                        StrokeKind::Inside,
                    );
                }
            },
        ) {
            return;
        }
        ui.separator();
        let mut changed = ui
            .checkbox(enabled, "Управлять оформлением панели задач Windows")
            .changed();
        if changed {
            self.value["active"] = (*enabled).into()
        }
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            for (i, (_, name)) in STATES.iter().enumerate() {
                if ui.selectable_label(self.tab == i, *name).clicked() {
                    self.tab = i
                }
            }
            if ui.selectable_label(self.tab == ALL, "Все").clicked() {
                self.tab = ALL;
            }
        });
        ui.separator();
        let all = self.tab == ALL;
        let key = STATES.get(self.tab).unwrap_or(&STATES[0]).0;
        let mut draft = self.value[key].clone();
        let v = &mut draft;
        let mut on = all || self.tab == 0 || v["enabled"] == true;
        if all {
            ui.small("За основу взят рабочий стол. Изменение стиля включит его во всех семи состояниях панели, включая энергосбережение.");
        }
        if !all && self.tab != 0 && ui.checkbox(&mut on, "Применять отдельный стиль").changed()
        {
            self.value[key]["enabled"] = on.into();
            v["enabled"] = on.into();
            changed = true
        }
        let mut style_changed = false;
        ui.add_enabled_ui(on, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (id, label) in MODES {
                    if ui.selectable_label(v["accent"] == id, label).clicked() {
                        v["accent"] = id.into();
                        style_changed = true
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                let style = Style::read(v);
                if style.mode != 0 {
                    let mut rgba = style.tint.to_le_bytes();
                    ui.label("Цвет");
                    let mut rgb = [rgba[0], rgba[1], rgba[2]];
                    let color = ui.color_edit_button_srgb(&mut rgb).changed();
                    let alpha = style.mode != 1
                        && ui
                            .add(egui::Slider::new(&mut rgba[3], 0..=255).text("Непрозрачность"))
                            .changed();
                    if color || alpha {
                        rgba[..3].copy_from_slice(&rgb);
                        v["color"] = format!("#{:08X}", u32::from_be_bytes(rgba)).into();
                        style_changed = true
                    }
                }
                if style.mode == 3 {
                    let mut radius = style.radius;
                    if ui
                        .add(egui::Slider::new(&mut radius, 0.0..=750.).text("Радиус"))
                        .changed()
                    {
                        v["blur_radius"] = radius.into();
                        style_changed = true
                    }
                }
                let mut line = style.line;
                if ui.checkbox(&mut line, "Верхняя линия").changed() {
                    v["show_line"] = line.into();
                    style_changed = true
                }
            });
        });
        if style_changed {
            if all {
                apply_all(&mut self.value, &draft)
            } else {
                self.value[key] = draft;
            }
            changed = true;
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.button("Вернуть исходные стили").clicked() {
                match load("original.json") {
                    Ok(mut v) => {
                        v["active"] = (*enabled).into();
                        self.value = v;
                        changed = true
                    }
                    Err(e) => self.error = e,
                }
            }
            if ui.button("Правила и исключения").clicked() {
                let mut rules = json!({});
                for (k, _) in &STATES[1..=2] {
                    rules[*k] = self.value[*k]["rules"].clone()
                }
                rules["ignored_windows"] = self.value["ignored_windows"].clone();
                self.advanced = serde_json::to_string_pretty(&rules).ok();
            }
            ui.hyperlink_to("Формат правил", "https://translucenttb.github.io/config");
        });
        if let Some(text) = &mut self.advanced {
            ui.label("Правила окон и исключения в формате TranslucentTB");
            ui.add(
                egui::TextEdit::multiline(text)
                    .code_editor()
                    .desired_rows(8)
                    .desired_width(f32::INFINITY),
            );
            let parsed = serde_json::from_str::<Value>(text);
            if ui.button("Сохранить правила").clicked() {
                match parsed {
                    Ok(r)
                        if r["ignored_windows"].is_object()
                            && STATES[1..=2].iter().all(|(k, _)| r[*k].is_object()) =>
                    {
                        for (k, _) in &STATES[1..=2] {
                            self.value[*k]["rules"] = r[*k].clone()
                        }
                        self.value["ignored_windows"] = r["ignored_windows"].clone();
                        self.advanced = None;
                        changed = true;
                    }
                    _ => self.error = "Проверь формат правил и исключений".into(),
                }
            } else if ui.button("Отмена").clicked() {
                self.advanced = None;
                self.error.clear()
            }
        }
        if changed {
            self.error = save(&self.value).err().unwrap_or_default()
        }
        if !self.error.is_empty() {
            ui.colored_label(SUN, &self.error);
        }
        ui.small("Windows 11 · ExplorerTAP 2026.4 · Настройки меняют фон панели, включая состояние при открытом «Пуске».");
    }
}
