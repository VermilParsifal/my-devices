use super::*;
use std::{fs, sync::mpsc, thread};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::{
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
    core::w,
};

mod engine;
mod state;

use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;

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
        value[*key] = json!({
            "accent": if i == 6 { "opaque" } else { "acrylic" },
            "color": "#00000000",
            "blur_radius": 9.0,
            "show_line": false,
            "show_peek": i != 0 && i != 5
        });
        if i != 0 {
            value[*key]["enabled"] = (i != 6).into()
        }
    }
    let mut menus = json!({});
    for (id, _, _, _) in engine::MENUS {
        menus[id] = json!({
            "enabled": false,
            "accent": "normal",
            "color": "#00000000",
            "blur_radius": 9.0
        });
    }
    value["shell_menus"] = menus;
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
            } else if mode == 4 && n & 255 == 0 {
                // The fourth style parameter is mode-specific. Old presets
                // have zero fade and keep their exact acrylic tint.
                v["acrylic_fade"].as_u64().unwrap_or(0).min(20) as f32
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
                engine::run_engine(rx);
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

const ALL: usize = STATES.len();

fn acrylic_transparency(alpha: u8, fade: u8) -> u8 {
    if alpha == 0 { return 80 + fade.min(20); }
    (((255 - u16::from(alpha)) * 80 + 127) / 255) as u8
}

fn acrylic_alpha(percent: u8) -> u8 {
    (((80 - u16::from(percent.min(80))) * 255 + 40) / 80) as u8
}

#[test]
fn acrylic_slider_preserves_percent_and_direction() {
    assert_eq!(acrylic_transparency(0, 0), 80);
    assert_eq!(acrylic_alpha(100), 0);
    assert_eq!(acrylic_alpha(0), 255);
    for percent in 0..=100u8 {
        let fade = percent.saturating_sub(80);
        assert_eq!(acrylic_transparency(acrylic_alpha(percent), fade), percent);
    }
    let mut config = defaults();
    apply_all(&mut config, &json!({"accent":"acrylic","color":"#00000000","acrylic_fade":15}));
    assert_eq!(engine::menu_style(&config, "input_switcher").radius, 15.);
    assert_eq!(Style::read(&config["desktop_appearance"]).radius, 15.);
    apply_all(&mut config, &json!({"accent":"acrylic","color":"#00000000"}));
    assert_eq!(engine::menu_style(&config, "input_switcher").radius, 0.);
}

fn clear_opaque_alpha_for_mode(v: &mut Value, mode_id: &str) {
    if matches!(mode_id, "clear" | "blur" | "acrylic") {
        let mut rgba = Style::read(v).tint.to_le_bytes();
        if rgba[3] == 255 {
            rgba[3] = 0;
            v["color"] = format!("#{:08X}", u32::from_be_bytes(rgba)).into();
        }
    }
}

fn set_menu_borders(config: &mut Value, visible: bool) {
    for (id, _, _, _) in engine::MENUS {
        ensure_menu_entry(config, id);
        config["shell_menus"][id]["show_border"] = visible.into();
    }
}

#[test]
fn independent_menu_borders_survive_shared_color_changes() {
    let mut config = defaults();
    set_menu_borders(&mut config, false);
    config["shell_menus"]["start"]["show_border"] = true.into();
    apply_all(&mut config, &json!({"accent":"acrylic","show_line":true}));
    assert!(engine::menu_style(&config, "start").line);
    assert!(!engine::menu_style(&config, "taskbar_menu").line);
    assert!(Style::read(&config["desktop_appearance"]).line);
    set_menu_borders(&mut config, true);
    assert!(engine::menu_style(&config, "taskbar_menu").line);
}

fn ensure_menu_entry(config: &mut Value, id: &str) {
    if !config["shell_menus"].is_object() {
        config["shell_menus"] = json!({});
    }
    if !config["shell_menus"][id].is_object() {
        config["shell_menus"][id] = json!({
            "enabled": false,
            "accent": "normal",
            "color": "#00000000",
            "blur_radius": 9.0
        });
    }
}

// Only style fields belong to the common editor. Preserve per-state filters and peek.
fn apply_all(config: &mut Value, style: &Value) {
    let fade = style["acrylic_fade"].as_u64().unwrap_or(0).min(20);
    for (i, (k, _)) in STATES.iter().enumerate() {
        config[*k]["acrylic_fade"] = fade.into();
        for field in ["accent", "color", "blur_radius", "show_line"] {
            if let Some(v) = style.get(field) {
                config[*k][field] = v.clone();
            }
        }
        if i > 0 {
            config[*k]["enabled"] = true.into();
        }
    }
    if !config["shell_menus"].is_object() {
        config["shell_menus"] = json!({});
    }
    for (id, _, _, _) in engine::MENUS {
        ensure_menu_entry(config, id);
        config["shell_menus"][id]["acrylic_fade"] = fade.into();
        for field in ["accent", "color", "blur_radius"] {
            if let Some(v) = style.get(field) {
                config["shell_menus"][id][field] = v.clone();
            }
        }
        config["shell_menus"][id]["enabled"] = true.into();
    }
}

pub(super) struct Editor {
    value: Value,
    tab: usize,
    selected_menu: Option<usize>,
    status: String,
    read_at: Instant,
    error: String,
    notice: String,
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
            selected_menu: None,
            status: String::new(),
            error: String::new(),
            notice: String::new(),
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
        let first_line = self.status.lines().next().unwrap_or("");
        let note = if !enabled {
            "Системное оформление"
        } else if first_line.is_empty() {
            "Ожидание панели задач"
        } else {
            first_line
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
            .checkbox(enabled, "Управлять оформлением панели задач и меню Windows")
            .changed();
        if changed {
            self.value["active"] = (*enabled).into()
        }
        if !self.status.is_empty() {
            let mut lines = self.status.lines();
            let _ = lines.next();
            let rest: Vec<_> = lines.collect();
            if !rest.is_empty() {
                ui.add_space(2.);
                ui.horizontal_wrapped(|ui| {
                    for line in rest {
                        ui.small(line);
                    }
                });
            }
        }
        ui.add_space(4.);
        ui.small("Панель задач");
        ui.horizontal_wrapped(|ui| {
            for (i, (_, name)) in STATES.iter().enumerate() {
                if ui
                    .selectable_label(self.selected_menu.is_none() && self.tab == i, *name)
                    .clicked()
                {
                    self.selected_menu = None;
                    self.tab = i
                }
            }
            if ui
                .selectable_label(
                    self.selected_menu.is_none() && self.tab == ALL,
                    "Все (панель + меню)",
                )
                .clicked()
            {
                self.selected_menu = None;
                self.tab = ALL;
            }
        });
        ui.add_space(4.);
        ui.small("Меню и всплывающие окна");
        ui.horizontal_wrapped(|ui| {
            for (i, (id, name, shortcut, _)) in engine::MENUS.iter().enumerate() {
                let active = self.value["shell_menus"][*id]["enabled"] == true
                    && self.value["shell_menus"][*id]["accent"] != "normal";
                let label = if *id == "desktop_menu" {
                    format!("{name} · WinUI 3 не поддерживается")
                } else if active {
                    format!("{name} •")
                } else {
                    (*name).to_owned()
                };
                if ui
                    .selectable_label(self.selected_menu == Some(i), label)
                    .on_hover_text(*shortcut)
                    .clicked()
                {
                    self.selected_menu = Some(i);
                }
            }
        });
        ui.separator();

        let is_menu = self.selected_menu.is_some();
        let all = !is_menu && self.tab == ALL;
        let menu_meta = self.selected_menu.map(|i| engine::MENUS[i]);
        let key = STATES.get(self.tab).unwrap_or(&STATES[0]).0;
        let mut draft = if let Some((id, _, _, _)) = menu_meta {
            let v = &self.value["shell_menus"][id];
            if v.is_object() {
                v.clone()
            } else {
                json!({"enabled": false, "accent": "normal", "color": "#00000000", "blur_radius": 9.0})
            }
        } else {
            self.value[key].clone()
        };
        let v = &mut draft;
        let mut on = if is_menu {
            v["enabled"] == true
        } else {
            all || self.tab == 0 || v["enabled"] == true
        };
        if all {
            ui.small("За основу взят рабочий стол. Изменение стиля включит его во всех семи состояниях панели и в поддерживаемых системных меню.");
        } else if let Some((id, name, shortcut, proc_name)) = menu_meta {
            ui.small(format!("{name} · {shortcut} · {proc_name}"));
            if id == "desktop_menu" {
                ui.small("Для современного меню рабочего стола Windows 11 на WinUI 3 настройка фона пока недоступна. Параметры ниже относятся к меню на Windows.UI.Xaml.");
            }
        }
        if let Some((id, _, _, _)) = menu_meta {
            if ui
                .checkbox(&mut on, "Применять оформление к этому элементу")
                .changed()
            {
                ensure_menu_entry(&mut self.value, id);
                self.value["shell_menus"][id]["enabled"] = on.into();
                v["enabled"] = on.into();
                changed = true;
            }
        } else if !all
            && self.tab != 0
            && ui.checkbox(&mut on, "Применять отдельный стиль").changed()
        {
            self.value[key]["enabled"] = on.into();
            v["enabled"] = on.into();
            changed = true
        }
        if all {
            let count = engine::MENUS.iter().filter(|(id, _, _, _)|
                self.value["shell_menus"][*id]["show_border"] != false).count();
            let mut visible = count > 0;
            if ui.add(egui::Checkbox::new(&mut visible, "Рамки меню")
                .indeterminate(count > 0 && count < engine::MENUS.len())).changed() {
                set_menu_borders(&mut self.value, visible);
                changed = true;
            }
        } else if let Some((id, _, _, _)) = menu_meta {
            let mut visible = v["show_border"] != false;
            if ui.add_enabled(on, egui::Checkbox::new(&mut visible, "Внешняя рамка")).changed() {
                ensure_menu_entry(&mut self.value, id);
                self.value["shell_menus"][id]["show_border"] = visible.into();
                v["show_border"] = visible.into();
                changed = true;
            }
        }
        let mut style_changed = false;
        ui.add_enabled_ui(on, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (id, label) in MODES {
                    if ui.selectable_label(v["accent"] == id, label).clicked() {
                        v["accent"] = id.into();
                        clear_opaque_alpha_for_mode(v, id);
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
                    let alpha = if style.mode == 4 {
                        let mut percent = acrylic_transparency(rgba[3], style.radius as u8);
                        let edited = ui.add(egui::Slider::new(&mut percent, 0..=100)
                            .suffix(" %").text("Прозрачность акрила"))
                            .on_hover_text("До 80 % уменьшается тонировка. От 80 до 100 % постепенно исчезает само размытие.")
                            .changed();
                        if edited {
                            rgba[3] = acrylic_alpha(percent);
                            v["acrylic_fade"] = percent.saturating_sub(80).into();
                        }
                        edited
                    } else {
                        style.mode != 1 && ui
                            .add(egui::Slider::new(&mut rgba[3], 0..=255).text("Непрозрачность"))
                            .changed()
                    };
                    if color || alpha {
                        rgba[..3].copy_from_slice(&rgb);
                        v["color"] = format!("#{:08X}", u32::from_be_bytes(rgba)).into();
                        style_changed = true
                    }
                    if matches!(style.mode, 2 | 3) && rgba[3] == 255 {
                        ui.colored_label(SUN, "Непрозрачность 255 перекрывает прозрачность и размытие");
                        if ui.small_button("Сделать прозрачным").clicked() {
                            rgba[3] = 0;
                            v["color"] = format!("#{:08X}", u32::from_be_bytes(rgba)).into();
                            style_changed = true;
                        }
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
                if !is_menu {
                    let mut line = style.line;
                    if ui.checkbox(&mut line, "Верхняя линия").changed() {
                        v["show_line"] = line.into();
                        style_changed = true
                    }
                }
            });
        });
        if style_changed {
            if let Some((id, _, _, _)) = menu_meta {
                ensure_menu_entry(&mut self.value, id);
                self.value["shell_menus"][id] = draft;
            } else if all {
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
                        if !v["shell_menus"].is_object() {
                            v["shell_menus"] = defaults()["shell_menus"].clone();
                        }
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
            if ui
                .button("Снимок XAML")
                .on_hover_text("Сохранить текущее дерево элементов подключённых окон в xaml-dump.txt")
                .clicked()
            {
                match folder().and_then(|d| {
                    fs::create_dir_all(&d).map_err(|e| e.to_string())?;
                    fs::write(d.join("dump.req"), b"1").map_err(|e| e.to_string())?;
                    Ok(d.join("xaml-dump.txt"))
                }) {
                    Ok(path) => self.notice = format!("Снимок запрошен: {}", path.display()),
                    Err(e) => self.error = e,
                }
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
        } else if !self.notice.is_empty() {
            ui.small(&self.notice);
        }
        ui.small("Windows 11 · Встроенный XAML-движок (ShellStylerTAP) · Управляет панелью задач и системными меню.");
    }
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

#[test]
fn legacy_config_without_shell_menus_loads_cleanly() {
    let mut c = defaults();
    c.as_object_mut().unwrap().remove("shell_menus");
    let v = parse(&c.to_string()).unwrap();
    for (id, _, _, _) in engine::MENUS {
        assert_eq!(engine::menu_style(&v, id).mode, 0);
    }
}

#[test]
fn shared_style_preserves_rules_and_updates_all_menus() {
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
    for (id, _, _, _) in engine::MENUS {
        assert_eq!(c["shell_menus"][id]["enabled"], true);
        assert_eq!(engine::menu_style(&c, id).mode, 3);
        assert_eq!(engine::menu_style(&c, id).radius, 17.0);
        assert_eq!(engine::menu_style(&c, id).tint, 0x78563412);
    }
}

#[test]
fn translucent_modes_clear_opaque_alpha_from_mode_click() {
    let mut v = json!({"accent": "opaque", "color": "#000000FF", "blur_radius": 9.0});
    clear_opaque_alpha_for_mode(&mut v, "acrylic");
    assert_eq!(v["color"], "#00000000");
    let mut keep = json!({"accent": "acrylic", "color": "#11223340", "blur_radius": 9.0});
    clear_opaque_alpha_for_mode(&mut keep, "blur");
    assert_eq!(keep["color"], "#11223340");
    let mut solid = json!({"accent": "opaque", "color": "#000000FF", "blur_radius": 9.0});
    clear_opaque_alpha_for_mode(&mut solid, "opaque");
    assert_eq!(solid["color"], "#000000FF");
}
